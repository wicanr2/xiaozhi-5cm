//! 給模型呼叫的本機工具。

use std::sync::{
    atomic::Ordering::Relaxed,
    mpsc::{Receiver, Sender, SyncSender},
};

use anyhow::Result;
use esp_idf_svc::sys;
use log::{info, warn};

use crate::{
    audio, config, music,
    realtime::{log_heap, AudioChunk, RtSender},
    profile, voice, web, Shared,
};

pub fn definitions() -> serde_json::Value {
    let mut defs = serde_json::json!([
        {
            "type": "function",
            "name": "self_get_device_status",
            "description": "取得裝置即時狀態：喇叭音量、網路（Wi-Fi SSID 與訊號強度 RSSI）",
            "parameters": {"type": "object", "properties": {}}
        },
        {
            "type": "function",
            "name": "self_audio_speaker_set_volume",
            "description": "設定喇叭音量 0 到 120。100 以上是數位加強，越大越容易失真；平常 100 到 110",
            "parameters": {"type": "object", "properties": {"volume": {"type": "integer", "minimum": 0, "maximum": 120}},
                           "required": ["volume"]}
        },
        {
            "type": "function",
            "name": "web_search",
            "description": "上網查詢即時或最新的資訊，例如新聞、天氣、選舉結果、比賽比分、股價匯率、營業時間、近期事件。呼叫前先跟主人說「我查一下」",
            "parameters": {"type": "object", "properties": {"query": {"type": "string", "description": "要查的問題，用完整的中文句子"}},
                           "required": ["query"]}
        },
        {
            "type": "function",
            "name": "sing",
            "description": "用歌聲清唱。主人要你唱歌時呼叫，song 填歌名或主題（例如：小星星、一首關於月亮的兒歌）。呼叫前先說一句「我來唱某某給你聽」。唱完才回傳結果，再簡短問主人喜不喜歡。失敗時可改用 music_box",
            "parameters": {"type": "object", "properties": {"song": {"type": "string", "description": "歌名或主題"}},
                           "required": ["song"]}
        },
        {
            "type": "function",
            "name": "music_box",
            "description": "用音樂盒播放兒歌旋律（只有曲調，沒有歌詞）。主人說要聽音樂盒，或 sing 失敗時呼叫。呼叫前先說一句「我用音樂盒放某某給你聽」。播完才回傳結果",
            "parameters": {"type": "object", "properties": {"song": {"type": "string", "enum": music::names()}},
                           "required": ["song"]}
        },
        {
            "type": "function",
            "name": "draw_animation",
            "description": "在螢幕上畫一段小動畫。主人要你畫畫、變魔術、表演給他看，或聊到適合畫出來的東西時呼叫，idea 填要畫的主題（例如：跳舞的貓、下雨天）。畫面會一格一格畫出來，畫完約要 20 到 30 秒，呼叫前先說一句「我來畫某某給你看，你看螢幕喔」。回傳時已經畫完、正在完整播放，再用一句話說你畫了什麼。主人說沒看到、想再看一次時，replay 設 true，會立刻重播上一段，不用等",
            "parameters": {"type": "object", "properties": {
                "idea": {"type": "string", "description": "要畫的主題"},
                "replay": {"type": "boolean", "description": "true＝重播上一段動畫"}
            }, "required": ["idea"]}
        },
        {
            "type": "function",
            "name": "end_conversation",
            "description": "主人說再見、拜拜、晚安，或表示不聊了時呼叫，然後簡短道別",
            "parameters": {"type": "object", "properties": {}}
        }
    ]);
    if !config::QUAD_TOKEN.is_empty() {
        defs.as_array_mut().unwrap().push(crate::quad::definition());
    }
    if crate::profile::enabled() {
        defs.as_array_mut().unwrap().push(serde_json::json!({
            "type": "function",
            "name": "memory",
            "description": "寫入長期記憶（存在雲端，下次對話開始生效）。target：user＝家人檔案（喜好、生日、習慣），memory＝亮亮的筆記（家裡的事、約定、近況）。operations 一次可放多個：add 新增（content）；patch 只改一段（old_text 那段換成 content）；remove 刪除（old_text 找到那一筆）。超過上限會回錯誤與目前條目，請在同一批先 remove 或 patch 舊的，再 add 新的",
            "parameters": {"type": "object", "properties": {
                "target": {"type": "string", "enum": ["user", "memory"]},
                "operations": {"type": "array", "items": {"type": "object", "properties": {
                    "action": {"type": "string", "enum": ["add", "patch", "remove"]},
                    "content": {"type": "string"},
                    "old_text": {"type": "string"}
                }, "required": ["action"]}}
            }, "required": ["target", "operations"]}
        }));
    }
    defs
}

pub fn wifi_rssi() -> i32 {
    let mut info: sys::wifi_ap_record_t = Default::default();
    // SAFETY: Wi-Fi 已連線，info 是有效的輸出緩衝
    if unsafe { sys::esp_wifi_sta_get_ap_info(&mut info) } == 0 {
        info.rssi as i32
    } else {
        0
    }
}

/// 立即完成的工具，回傳要回填給模型的 JSON 字串
pub fn run_local(name: &str, arguments: &str, shared: &Shared) -> String {
    match name {
        "self_get_device_status" => serde_json::json!({
            "network": {"type": "wifi", "ssid": shared.ssid.trim(), "rssi": wifi_rssi()},
            "audio_speaker": {"volume": shared.volume.load(Relaxed)}
        })
        .to_string(),
        "self_audio_speaker_set_volume" => {
            let v = serde_json::from_str::<serde_json::Value>(arguments)
                .ok()
                .and_then(|a| a["volume"].as_i64())
                .unwrap_or(70) as i32;
            let v = audio::set_volume(v);
            shared.volume.store(v, Relaxed);
            serde_json::json!({"ok": true, "volume": v, "max": audio::MAX_VOLUME}).to_string()
        }
        "end_conversation" => r#"{"ok":true}"#.into(),
        _ => r#"{"error":"unknown tool"}"#.into(),
    }
}

/// 回填工具結果並請模型繼續回答
pub fn reply(sender: &RtSender, call_id: &str, output: &str) -> Result<()> {
    sender.send_json(&serde_json::json!({
        "type": "conversation.item.create",
        "item": {"type": "function_call_output", "call_id": call_id, "output": output}
    }))?;
    sender.send_text(r#"{"type":"response.create"}"#)
}

/// 網路執行緒正在做事（有 TLS 連線）。對話連線前先等它做完，避免兩條 TLS 同時握手
pub static NET_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 交給常駐網路執行緒的工作
/// 插話時設為 true：正在串流的 gpt-audio（清唱、招呼）停止接收
pub static STREAM_CANCEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub enum NetJob {
    /// 網路查詢，查完回填工具結果
    Search { sender: RtSender, call_id: String, arguments: String },
    /// gpt-audio 清唱，語音接在對話語音佇列後面，唱完回填工具結果
    Sing { sender: RtSender, call_id: String, arguments: String, audio: SyncSender<AudioChunk> },
    /// 待機招呼：gpt-audio 念一句台詞；done 回報有沒有收到語音
    Say { line: String, audio: SyncSender<AudioChunk>, done: Sender<bool> },
    /// 待機時從雲端讀個性與記憶，存進 flash 快取
    RefreshProfile,
    /// memory 工具：轉給雲端，結果回填
    Memory { sender: RtSender, call_id: String, arguments: String },
    /// 請模型編排動畫並在螢幕播放；reply 有值時（對話中的 draw_animation）回填工具結果
    Anim { idea: String, ui: crate::ui::Ui, reply: Option<(RtSender, String)> },
}

/// 網路查詢與 gpt-audio 都要 TLS 連線、要幾秒到幾十秒，放在常駐執行緒，做完直接回填。
/// 不每次都建立執行緒：Rust std 在 ESP-IDF 上每條執行緒結束後約有 200 bytes 不會釋放。
pub fn spawn_net_worker(jobs: Receiver<NetJob>) -> Result<()> {
    std::thread::Builder::new().name("net".into()).stack_size(7 * 1024).spawn(move || {
        for job in jobs {
            NET_BUSY.store(true, Relaxed);
            match job {
                NetJob::Search { sender, call_id, arguments } => {
                    let query = arg_str(&arguments, "query");
                    log_heap("查詢前");
                    let t0 = std::time::Instant::now();
                    let output = match web::web_search(config::OPENAI_API_KEY, config::SEARCH_MODEL, &query) {
                        Ok(text) => {
                            info!("查詢完成 {} ms：{text}", t0.elapsed().as_millis());
                            serde_json::json!({"result": text}).to_string()
                        }
                        Err(e) => {
                            warn!("查詢失敗：{e:?}");
                            serde_json::json!({"error": "查詢失敗，請跟主人說現在查不到"}).to_string()
                        }
                    };
                    log_heap("查詢後");
                    let _ = reply(&sender, &call_id, &output);
                }
                NetJob::Sing { sender, call_id, arguments, audio } => {
                    STREAM_CANCEL.store(false, Relaxed);
                    let song = arg_str(&arguments, "song");
                    log_heap("清唱前");
                    let t0 = std::time::Instant::now();
                    let output = match voice::stream(voice::SING_SYSTEM, &format!("請唱：{song}"), &audio) {
                        Ok(_) if STREAM_CANCEL.load(Relaxed) => {
                            serde_json::json!({"ok": false, "stopped": song, "reason": "主人插話，先聽主人說"}).to_string()
                        }
                        Ok(sec) if sec > 1.0 => {
                            info!("清唱「{song}」{sec:.1} 秒，{} ms", t0.elapsed().as_millis());
                            serde_json::json!({"ok": true, "sang": song, "seconds": sec as u32}).to_string()
                        }
                        Ok(_) => serde_json::json!({"error": "沒有唱出來，可以改用 music_box 播音樂盒"}).to_string(),
                        Err(e) => {
                            warn!("清唱失敗：{e:?}");
                            serde_json::json!({"error": "清唱失敗，可以改用 music_box 播音樂盒"}).to_string()
                        }
                    };
                    drop(audio);
                    log_heap("清唱後");
                    let _ = reply(&sender, &call_id, &output);
                }
                NetJob::Say { line, audio, done } => {
                    STREAM_CANCEL.store(false, Relaxed);
                    let ok = match voice::stream(voice::SAY_SYSTEM, &voice::say_prompt(&line), &audio) {
                        Ok(sec) => {
                            info!("招呼「{line}」{sec:.1} 秒");
                            sec > 0.5
                        }
                        Err(e) => {
                            warn!("招呼失敗：{e:?}");
                            false
                        }
                    };
                    drop(audio);
                    let _ = done.send(ok);
                }
                NetJob::RefreshProfile => {
                    let t0 = std::time::Instant::now();
                    if let Err(e) = profile::refresh() {
                        warn!("雲端記憶讀取失敗：{e:?}");
                    }
                    log_heap(&format!("雲端記憶讀取 {} ms 後", t0.elapsed().as_millis()));
                }
                NetJob::Memory { sender, call_id, arguments } => {
                    let out = profile::memory_op(&arguments);
                    info!("記憶寫入結果：{}", out.chars().take(160).collect::<String>());
                    let _ = reply(&sender, &call_id, &out);
                }
                NetJob::Anim { idea, ui, reply: to } => {
                    log_heap("動畫前");
                    let t0 = std::time::Instant::now();
                    let out = match crate::anim::generate(&idea, &ui) {
                        Ok(a) => {
                            info!("動畫「{}」（{idea}）{} 格 {} 個圖形，{} ms", a.title, a.frames, a.prims, t0.elapsed().as_millis());
                            serde_json::json!({"ok": true, "title": a.title, "frames": a.frames, "seconds": a.seconds}).to_string()
                        }
                        Err(e) => {
                            warn!("動畫失敗：{e:?}");
                            serde_json::json!({"error": "畫不出來，請跟主人說下次再畫"}).to_string()
                        }
                    };
                    log_heap("動畫後");
                    if let Some((sender, call_id)) = to {
                        let _ = reply(&sender, &call_id, &out);
                    }
                }
            }
            NET_BUSY.store(false, Relaxed);
            // SAFETY: 查詢目前 task 的 stack 剩餘最小值（bytes）
            info!("[stack] 網路執行緒剩餘最少 {} bytes", unsafe { sys::uxTaskGetStackHighWaterMark(core::ptr::null_mut()) });
        }
    })?;
    Ok(())
}

fn arg_str(arguments: &str, key: &str) -> String {
    serde_json::from_str::<serde_json::Value>(arguments)
        .ok()
        .and_then(|a| a[key].as_str().map(str::to_string))
        .unwrap_or_default()
}
