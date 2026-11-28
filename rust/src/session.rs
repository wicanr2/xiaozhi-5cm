//! 一次對話：連 OpenAI Realtime、收發事件、說話與聆聽切換，直到閒置、道別或斷線。

use std::{
    sync::{atomic::Ordering::Relaxed, mpsc::Receiver, Arc},
    time::{Duration, Instant},
};

use anyhow::{bail, Result};
use log::{info, warn};

use crate::{
    audio, config,
    display::Display,
    g711, now_ms,
    realtime::{self, log_heap, AudioChunk, Event, Realtime},
    tools,
    ui::{self, Screen},
    Shared,
};

/// 說話結束後多久才恢復上傳麥克風，避免收進喇叭尾音
const ECHO_GUARD_MS: u32 = 600;
/// 最後一段語音寫完後多久視為播完
const PLAYBACK_IDLE_MS: u32 = 500;
/// 聆聽中多久沒人說話就結束對話
const IDLE_END_MS: u32 = 15_000;

#[derive(Debug)]
pub enum EndReason {
    Idle,
    Goodbye,
    Disconnected,
}

pub fn run(shared: &Arc<Shared>, screen: &mut Option<Display>) -> Result<EndReason> {
    ui::draw(screen, Screen::Sun("connecting"));
    let t0 = Instant::now();
    let mut rt = Realtime::connect(config::OPENAI_API_KEY, config::OPENAI_MODEL)?;
    wait_for(&rt, |e| matches!(e, Event::Connected), Duration::from_secs(15))?;
    let sender = rt.sender.clone();
    sender.send_json(&realtime::session_update(config::INSTRUCTIONS, config::OPENAI_VOICE, tools::definitions()))?;
    wait_for(&rt, |e| matches!(e, Event::SessionUpdated), Duration::from_secs(10))?;
    info!("OpenAI 就緒 {} ms", t0.elapsed().as_millis());
    log_heap("對話開始");

    spawn_player(rt.audio.take().expect("audio channel"), shared.clone())?;
    shared.mic_resume_ms.store(now_ms().wrapping_add(300), Relaxed);
    *shared.session.lock().unwrap() = Some(sender.clone());
    ui::draw(screen, Screen::Frame("listening"));

    let mut sentence = String::new();
    let mut tool_pending = false;
    let mut response_done = false;
    let mut goodbye = false;
    let mut last_activity = now_ms();
    let reason = loop {
        match rt.events.recv_timeout(Duration::from_millis(100)) {
            Ok(Event::SpeechStarted) => last_activity = now_ms(),
            Ok(Event::ResponseCreated) => {
                if !shared.speaking.swap(true, Relaxed) {
                    audio::enable_pa(true);
                    ui::draw(screen, Screen::Sun("speaking"));
                }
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
                if name == "web_search" {
                    tools::spawn_web_search(sender.clone(), call_id, arguments)?;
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
                if status != "cancelled" {
                    if tool_pending {
                        tool_pending = false;
                    } else {
                        response_done = true;
                    }
                }
            }
            Ok(Event::Error { code, message }) => warn!("OpenAI error {code}: {message}"),
            Ok(Event::Disconnected) => break EndReason::Disconnected,
            Ok(_) | Err(_) => {}
        }

        // 回覆收完且喇叭播完：道別就結束，否則回到聆聽
        if shared.speaking.load(Relaxed)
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
            ui::draw(screen, Screen::Frame("listening"));
        }
        if !shared.speaking.load(Relaxed) && !tool_pending && now_ms().wrapping_sub(last_activity) > IDLE_END_MS {
            break EndReason::Idle;
        }
    };

    *shared.session.lock().unwrap() = None;
    shared.speaking.store(false, Relaxed);
    audio::enable_pa(false);
    // 先釋放所有送出端與連線（WebSocket、TLS、28 KB 重組緩衝），再記錄 heap
    drop(sender);
    drop(rt);
    std::thread::sleep(Duration::from_millis(300));
    info!("對話結束：{reason:?}");
    log_heap("對話結束");
    Ok(reason)
}

fn spawn_player(audio_rx: Receiver<AudioChunk>, shared: Arc<Shared>) -> Result<()> {
    std::thread::Builder::new().name("player".into()).stack_size(4096).spawn(move || {
        let mut up = g711::Upsampler::new();
        let mut pcm = Vec::with_capacity(480 * 3);
        // 連線關閉時 WebSocket 回呼被釋放，channel 跟著關閉，迴圈結束
        while let Ok(chunk) = audio_rx.recv() {
            let res = match &chunk {
                AudioChunk::Pcm24(samples) => audio::write(samples),
                AudioChunk::Ulaw(ulaw) => {
                    up.process(ulaw, &mut pcm);
                    audio::write(&pcm)
                }
            };
            if let Err(e) = res {
                warn!("{e}");
            }
            shared.last_play_ms.store(now_ms(), Relaxed);
        }
    })?;
    Ok(())
}

fn wait_for(rt: &Realtime, pred: impl Fn(&Event) -> bool, timeout: Duration) -> Result<()> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(ev) = rt.events.recv_timeout(Duration::from_millis(200)) {
            if pred(&ev) {
                return Ok(());
            }
            if let Event::Error { code, message } = ev {
                bail!("OpenAI error {code}: {message}");
            }
        }
    }
    bail!("等待事件逾時")
}
