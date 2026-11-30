//! 一次對話：連 OpenAI Realtime、收發事件、說話與聆聽切換，直到閒置、道別或斷線。

use std::{
    sync::{atomic::Ordering::Relaxed, Arc},
    time::{Duration, Instant},
};

use anyhow::{bail, Result};
use log::{info, warn};

use crate::{
    audio, config,
    music, now_ms, player,
    realtime::{self, log_heap, Event, Realtime},
    tools,
    ui::{Screen, Ui},
    Shared,
};

/// 說話結束後多久才恢復上傳麥克風，避免收進喇叭尾音
const ECHO_GUARD_MS: u32 = 600;
/// 最後一段語音寫完後多久視為播完
const PLAYBACK_IDLE_MS: u32 = 500;
/// 聆聽中多久沒人說話就結束對話
const IDLE_END_MS: u32 = 15_000;
/// 說話狀態下超過這麼久沒有任何語音，就當作回覆遺失，強制回到聆聽
const SPEAKING_STALL_MS: u32 = 20_000;

#[derive(Debug)]
pub enum EndReason {
    Idle,
    Goodbye,
    Disconnected,
}

pub fn run(shared: &Arc<Shared>, ui: &Ui) -> Result<EndReason> {
    ui.show(Screen::Connecting);
    // 請麥克風執行緒先釋放喚醒詞的記憶體（它每 60 ms 檢查一次）
    shared.standby.store(false, Relaxed);
    std::thread::sleep(Duration::from_millis(150));
    // 網路執行緒若正在待機更新（例如讀雲端記憶），等它做完再連，避免兩條 TLS 同時握手
    let t0 = Instant::now();
    while tools::NET_BUSY.load(Relaxed) && t0.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(100));
    }
    if t0.elapsed() > Duration::from_millis(200) {
        info!("等網路執行緒 {} ms", t0.elapsed().as_millis());
    }
    let result = converse(shared, ui);
    // 連線已全部釋放，喚醒詞可以重新配置
    shared.standby.store(true, Relaxed);
    result
}

fn converse(shared: &Arc<Shared>, ui: &Ui) -> Result<EndReason> {
    let t0 = Instant::now();
    let mut rt = Realtime::connect(config::OPENAI_API_KEY, config::OPENAI_MODEL)?;
    wait_for(&rt, |e| matches!(e, Event::Connected), Duration::from_secs(15), "connect")?;
    let sender = rt.sender.clone();
    // 韌體指示加上 flash 快取裡的雲端個性與記憶（待機時更新，這裡不連網）
    let instructions = if crate::profile::enabled() { crate::profile::instructions() } else { config::INSTRUCTIONS.to_string() };
    sender.send_json(&realtime::session_update(&instructions, config::OPENAI_VOICE, tools::definitions()))?;
    drop(instructions);
    wait_for(&rt, |e| matches!(e, Event::SessionUpdated), Duration::from_secs(10), "session")?;
    info!("OpenAI 就緒 {} ms", t0.elapsed().as_millis());
    log_heap("對話開始");

    let _ = shared.player.send(player::Job::Stream(rt.audio.take().expect("audio channel")));
    shared.mic_resume_ms.store(now_ms().wrapping_add(300), Relaxed);
    *shared.session.lock().unwrap() = Some(sender.clone());
    ui.show(Screen::Listening);

    let mut sentence = String::new();
    let mut tool_pending = false;
    let mut response_done = false;
    let mut goodbye = false;
    let mut last_activity = now_ms();
    let mut speaking_since = 0u32;
    // music_box 工具：等「我用音樂盒放…」這句播完才開始播，播完才回填結果
    let mut song: Option<(String, &'static music::Song)> = None;
    let mut song_ready = false;
    let reason = loop {
        match rt.events.recv_timeout(Duration::from_millis(100)) {
            Ok(Event::SpeechStarted) => last_activity = now_ms(),
            Ok(Event::ResponseCreated) => {
                // 新的回覆：恢復播放（插話後靜音的狀態到這裡結束）
                audio::MUTE_OUTPUT.store(false, Relaxed);
                if !shared.speaking.swap(true, Relaxed) {
                    speaking_since = now_ms();
                    audio::enable_pa(true);
                }
                // 查詢結果回來後的回覆也要從「查詢中」切回「說話中」
                ui.show(Screen::Speaking);
                response_done = false;
            }
            Ok(Event::UserTranscript(t)) => info!(">> {t}"),
            Ok(Event::TranscriptDelta(d)) => {
                sentence.push_str(&d);
                if sentence.ends_with(['。', '！', '？', '!', '?']) {
                    info!("<< {sentence}");
                    sentence.clear();
                }
            }
            Ok(Event::FunctionCall { name, call_id, arguments }) => {
                info!("工具 {name} {arguments}");
                tool_pending = true;
                if name == "sing" {
                    // gpt-audio 清唱：語音接在「我來唱…」後面，在同一條播放佇列播出
                    ui.show(Screen::Singing);
                    let _ = shared.net.send(tools::NetJob::Sing {
                        sender: sender.clone(),
                        call_id,
                        arguments,
                        audio: rt.audio_tx.clone(),
                    });
                } else if name == "music_box" {
                    let pick = serde_json::from_str::<serde_json::Value>(&arguments)
                        .ok()
                        .and_then(|a| a["song"].as_str().and_then(music::find));
                    match pick {
                        Some(s) => song = Some((call_id, s)),
                        None => {
                            let out = serde_json::json!({"error": "沒有這首歌", "songs": music::names()}).to_string();
                            tools::reply(&sender, &call_id, &out)?;
                        }
                    }
                } else if name == "draw_animation" {
                    let args = serde_json::from_str::<serde_json::Value>(&arguments).unwrap_or_default();
                    let replay = args["replay"].as_bool() == Some(true);
                    match crate::anim::last().filter(|_| replay) {
                        // 重播上一段：不連網，立刻播放
                        Some(a) => {
                            let out = serde_json::json!({"ok": true, "replayed": a.title, "seconds": a.duration_ms().min(crate::ui::ANIM_MAX_MS) / 1000});
                            info!("重播動畫「{}」", a.title);
                            ui.play(a);
                            tools::reply(&sender, &call_id, &out.to_string())?;
                        }
                        None => {
                            let idea = args["idea"].as_str().map(str::to_string).unwrap_or_else(crate::anim::random_idea);
                            let _ = shared.net.send(tools::NetJob::Anim { idea, ui: ui.clone(), reply: Some((sender.clone(), call_id)) });
                        }
                    }
                } else if name == "memory" {
                    let _ = shared.net.send(tools::NetJob::Memory { sender: sender.clone(), call_id, arguments });
                } else if name == "quad_control" {
                    // 四足機器人收到就回應，不等動作做完，直接在這裡處理（見 quad.rs）
                    let out = crate::quad::call(crate::config::QUAD_HOST, crate::config::QUAD_TOKEN, &arguments);
                    tools::reply(&sender, &call_id, &out)?;
                } else if name == "web_search" {
                    ui.show(Screen::Searching);
                    let _ = shared.net.send(tools::NetJob::Search { sender: sender.clone(), call_id, arguments });
                } else {
                    goodbye |= name == "end_conversation";
                    tools::reply(&sender, &call_id, &tools::run_local(&name, &arguments, shared))?;
                }
            }
            Ok(Event::ResponseDone { status }) => {
                if !sentence.is_empty() {
                    info!("<< {sentence}");
                    sentence.clear();
                }
                if status != "completed" {
                    info!("回覆狀態 {status}");
                }
                song_ready |= song.is_some();
                // cancelled（例如被當成插話）也要收尾，否則說話狀態會一直卡著；
                // 若伺服器接著產生新回覆，ResponseCreated 會再進入說話狀態
                if tool_pending && status != "cancelled" {
                    tool_pending = false;
                } else {
                    response_done = true;
                }
            }
            Ok(Event::Error { code, message }) => warn!("OpenAI error {code}: {message}"),
            Ok(Event::Disconnected) => break EndReason::Disconnected,
            Ok(_) | Err(_) => {}
        }

        // 插話：取消目前的回覆、丟掉還沒播的聲音，立刻回到聆聽（麥克風執行緒已開始上傳）
        if shared.barge.swap(false, Relaxed) {
            info!("主人插話，停止說話");
            let _ = sender.send_text(r#"{"type":"response.cancel"}"#);
            tools::STREAM_CANCEL.store(true, Relaxed);
            if let Some((call_id, s)) = song.take() {
                tools::reply(&sender, &call_id, &serde_json::json!({"ok": false, "stopped": s.name, "reason": "主人插話"}).to_string())?;
            }
            song_ready = false;
            response_done = false;
            goodbye = false;
            shared.speaking.store(false, Relaxed);
            audio::enable_pa(false);
            shared.mic_resume_ms.store(now_ms(), Relaxed);
            last_activity = now_ms();
            ui.show(Screen::Listening);
        }
        // 唱歌：前一句說完、喇叭播完才開始，播完回填結果讓模型接話
        if song_ready && now_ms().wrapping_sub(shared.last_play_ms.load(Relaxed)) > PLAYBACK_IDLE_MS {
            song_ready = false;
            if let Some((call_id, s)) = song.take() {
                shared.speaking.store(true, Relaxed);
                audio::enable_pa(true);
                ui.show(Screen::Singing);
                info!("播放兒歌「{}」約 {} 秒", s.name, music::seconds(s));
                music::play(s, || shared.last_play_ms.store(now_ms(), Relaxed));
                tools::reply(&sender, &call_id, &serde_json::json!({"ok": true, "played": s.name}).to_string())?;
                // 等模型接話；收到 response.done 前不算回覆完成
                response_done = false;
                speaking_since = now_ms();
                ui.show(Screen::Speaking);
            }
        }
        // 回覆收完且喇叭播完：道別就結束，否則回到聆聽
        if shared.speaking.load(Relaxed)
            && song.is_none()
            && response_done
            && now_ms().wrapping_sub(shared.last_play_ms.load(Relaxed)) > PLAYBACK_IDLE_MS
        {
            response_done = false;
            shared.speaking.store(false, Relaxed);
            audio::enable_pa(false);
            log_heap("回覆完成");
            if goodbye {
                break EndReason::Goodbye;
            }
            shared.mic_resume_ms.store(now_ms().wrapping_add(ECHO_GUARD_MS), Relaxed);
            let _ = sender.send_text(r#"{"type":"input_audio_buffer.clear"}"#);
            last_activity = now_ms();
            ui.show(Screen::Listening);
        }
        // 保險：說話狀態卡住（收不到 response.done 也沒有語音）就強制恢復
        if shared.speaking.load(Relaxed)
            && !tool_pending
            && now_ms().wrapping_sub(speaking_since) > SPEAKING_STALL_MS
            && now_ms().wrapping_sub(shared.last_play_ms.load(Relaxed)) > SPEAKING_STALL_MS
        {
            warn!("說話狀態逾時，回到聆聽");
            response_done = true;
            shared.last_play_ms.store(now_ms().wrapping_sub(PLAYBACK_IDLE_MS + 1), Relaxed);
        }
        // 網路執行緒還在做（畫動畫、清唱、查詢），等它回填，不算閒置
        if tools::NET_BUSY.load(Relaxed) {
            last_activity = now_ms();
        }
        if !shared.speaking.load(Relaxed) && !tool_pending && song.is_none() && now_ms().wrapping_sub(last_activity) > IDLE_END_MS {
            break EndReason::Idle;
        }
    };

    *shared.session.lock().unwrap() = None;
    shared.speaking.store(false, Relaxed);
    shared.barge.store(false, Relaxed);
    audio::MUTE_OUTPUT.store(false, Relaxed);
    audio::enable_pa(false);
    // 先釋放所有送出端與連線（WebSocket、TLS、重組緩衝），再記錄 heap
    drop(sender);
    drop(rt);
    std::thread::sleep(Duration::from_millis(300));
    info!("對話結束：{reason:?}");
    // SAFETY: 查詢目前 task（main）的 stack 剩餘最小值（bytes）
    info!("[stack] 主執行緒剩餘最少 {} bytes", unsafe { esp_idf_svc::sys::uxTaskGetStackHighWaterMark(core::ptr::null_mut()) });
    log_heap("對話結束");
    Ok(reason)
}

/// 錯誤訊息用英數字：出錯畫面只有 ASCII 與 ui.rs 收錄的中文字。stage 標出卡在哪一步
fn wait_for(rt: &Realtime, pred: impl Fn(&Event) -> bool, timeout: Duration, stage: &str) -> Result<()> {
    let deadline = Instant::now() + timeout;
    let mut closed = false;
    while Instant::now() < deadline {
        if let Ok(ev) = rt.events.recv_timeout(Duration::from_millis(200)) {
            if pred(&ev) {
                return Ok(());
            }
            match ev {
                Event::Error { code, message } => bail!("OpenAI {code}: {message}"),
                // TLS 握手失敗或伺服器斷線時 esp_websocket_client 會送 Disconnected，之後自己重試
                Event::Disconnected => closed = true,
                _ => {}
            }
        }
    }
    if closed {
        bail!("{stage} timeout, ws closed")
    }
    bail!("{stage} timeout")
}
