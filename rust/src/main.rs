//! 小又 Rust 韌體。
//! R1：連 Wi-Fi、直連 OpenAI Realtime，送一段預錄問句（代替麥克風），
//! 收回語音與字幕，處理工具呼叫，並記錄各階段的 heap。

mod config {
    include!(concat!(env!("OUT_DIR"), "/config.rs"));
}
mod realtime;
mod wifi;

use std::time::{Duration, Instant};

use anyhow::Result;
use esp_idf_svc::{eventloop::EspSystemEventLoop, hal::peripherals::Peripherals, nvs::EspDefaultNvsPartition, sys};
use log::{error, info, warn};
use realtime::{log_heap, Event, Realtime};

/// 預錄問句：「你好，你叫什麼名字？你現在連的是哪一個 Wi-Fi？」（8 kHz μ-law）
static QUESTION: &[u8] = include_bytes!("../assets/question.ulaw");

fn main() {
    sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();
    info!("小又 Rust R1");
    if let Err(e) = run() {
        error!("R1 失敗：{e:?}");
    }
    loop {
        log_heap("閒置");
        std::thread::sleep(Duration::from_secs(10));
    }
}

fn tools() -> serde_json::Value {
    serde_json::json!([{
        "type": "function",
        "name": "self_get_device_status",
        "description": "取得裝置即時狀態：喇叭音量、螢幕、電量、網路（Wi-Fi SSID 與訊號）",
        "parameters": {"type": "object", "properties": {}}
    }])
}

fn run() -> Result<()> {
    log_heap("開機");
    let peripherals = Peripherals::take()?;
    let sysloop = EspSystemEventLoop::take()?;
    let nvs = EspDefaultNvsPartition::take()?;

    let networks: Vec<_> = config::WIFI
        .iter()
        .map(|(s, p)| wifi::Network { ssid: s.to_string(), password: p.to_string() })
        .collect();
    let wifi = wifi::connect(peripherals.modem, sysloop, nvs, &networks)?;
    let ssid = match wifi.wifi().get_configuration()? {
        esp_idf_svc::wifi::Configuration::Client(c) => c.ssid.to_string(),
        _ => String::new(),
    };
    log_heap("Wi-Fi 連線後");

    let t0 = Instant::now();
    let mut rt = Realtime::connect(config::OPENAI_API_KEY, config::OPENAI_MODEL)?;
    wait_for(&rt, |e| matches!(e, Event::Connected), Duration::from_secs(15))?;
    info!("OpenAI 連線完成 {} ms", t0.elapsed().as_millis());
    log_heap("TLS 連線後");

    rt.send_json(&realtime::session_update(config::INSTRUCTIONS, config::OPENAI_VOICE, tools()))?;
    wait_for(&rt, |e| matches!(e, Event::SessionUpdated), Duration::from_secs(10))?;

    // R1 還沒接喇叭：用一條執行緒模擬播放，以每秒 8000 bytes 的速度消化語音
    let audio_rx = rt.audio.take().expect("audio channel");
    let started = Instant::now();
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done_player = done.clone();
    let player = std::thread::Builder::new().stack_size(4096).spawn(move || {
        let mut total = 0usize;
        let mut first = None;
        loop {
            match audio_rx.recv_timeout(Duration::from_millis(300)) {
                Ok(chunk) => {
                    first.get_or_insert(started.elapsed().as_millis());
                    total += chunk.len();
                    std::thread::sleep(Duration::from_millis(chunk.len() as u64 / 8));
                }
                Err(_) if done_player.load(std::sync::atomic::Ordering::Relaxed) => break,
                Err(_) => {}
            }
        }
        (total, first)
    })?;

    // 以 20 ms 為單位送出問句，再送 1.5 秒靜音讓 server VAD 判定講完
    for chunk in QUESTION.chunks(160) {
        rt.send_audio(chunk)?;
        std::thread::sleep(Duration::from_millis(20));
    }
    let silence = [0xFFu8; 160];
    for _ in 0..75 {
        rt.send_audio(&silence)?;
        std::thread::sleep(Duration::from_millis(20));
    }
    log_heap("問句送完");

    let mut transcript = String::new();
    let mut speech_stopped_ms = None;
    let mut tool_pending = false;
    let deadline = Instant::now() + Duration::from_secs(40);
    while Instant::now() < deadline {
        let Ok(ev) = rt.events.recv_timeout(Duration::from_millis(500)) else { continue };
        match ev {
            Event::SpeechStopped => speech_stopped_ms = Some(started.elapsed().as_millis()),
            Event::UserTranscript(t) => info!(">> {t}"),
            Event::TranscriptDelta(d) => transcript.push_str(&d),
            Event::FunctionCall { name, call_id, .. } => {
                info!("工具呼叫 {name}");
                tool_pending = true;
                let status = serde_json::json!({"network": {"type": "wifi", "ssid": ssid, "signal": "strong"}});
                rt.send_json(&serde_json::json!({
                    "type": "conversation.item.create",
                    "item": {"type": "function_call_output", "call_id": call_id, "output": status.to_string()}
                }))?;
                rt.send_json(&serde_json::json!({"type": "response.create"}))?;
            }
            Event::ResponseDone { status } => {
                info!("response.done {status}");
                log_heap("回覆完成");
                // 被插話取消的回覆不算；有工具呼叫時，回填結果後還會有下一段回覆
                if status == "cancelled" {
                    transcript.clear();
                } else if tool_pending {
                    tool_pending = false;
                } else {
                    break;
                }
            }
            Event::Error { code, message } => warn!("OpenAI error {code}: {message}"),
            Event::Disconnected => {
                warn!("連線中斷");
                break;
            }
            _ => {}
        }
    }
    info!("<< {transcript}");
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    let (audio_bytes, first_audio) = player.join().unwrap_or((0, None));
    info!(
        "R1 結果：語音 {audio_bytes} bytes（{:.1} 秒），講完到第一段語音 {:?} ms",
        audio_bytes as f32 / 8000.0,
        first_audio.zip(speech_stopped_ms).map(|(a, b)| a.saturating_sub(b))
    );
    log_heap("R1 結束");
    drop(rt);
    log_heap("關閉連線後");
    std::mem::forget(wifi);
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
                anyhow::bail!("OpenAI error {code}: {message}");
            }
        }
    }
    anyhow::bail!("等待事件逾時")
}
