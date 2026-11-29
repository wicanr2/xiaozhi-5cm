//! 給模型呼叫的本機工具。

use std::sync::{atomic::Ordering::Relaxed, mpsc::Receiver};

use anyhow::Result;
use esp_idf_svc::sys;
use log::{info, warn};

use crate::{audio, config, music, realtime::log_heap, realtime::RtSender, web, Shared};

pub fn definitions() -> serde_json::Value {
    serde_json::json!([
        {
            "type": "function",
            "name": "self_get_device_status",
            "description": "取得裝置即時狀態：喇叭音量、網路（Wi-Fi SSID 與訊號強度 RSSI）",
            "parameters": {"type": "object", "properties": {}}
        },
        {
            "type": "function",
            "name": "self_audio_speaker_set_volume",
            "description": "設定喇叭音量 0 到 90。建議 60 到 85，再高容易破音",
            "parameters": {"type": "object", "properties": {"volume": {"type": "integer", "minimum": 0, "maximum": 90}},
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
            "description": "用音樂盒播放兒歌旋律（只有曲調，沒有歌詞）。主人要你唱歌或想聽歌時呼叫，呼叫前先說一句「我來唱某某給你聽」。播完才會回傳結果，再簡短問主人喜不喜歡",
            "parameters": {"type": "object", "properties": {"song": {"type": "string", "enum": music::names()}},
                           "required": ["song"]}
        },
        {
            "type": "function",
            "name": "end_conversation",
            "description": "主人說再見、拜拜、晚安，或表示不聊了時呼叫，然後簡短道別",
            "parameters": {"type": "object", "properties": {}}
        }
    ])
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

/// 交給常駐查詢執行緒的工作
pub struct SearchJob {
    pub sender: RtSender,
    pub call_id: String,
    pub arguments: String,
}

/// 網路查詢要 5 到 10 秒，放在常駐執行緒，查完直接回填。
/// 不每次查詢都建立執行緒：Rust std 在 ESP-IDF 上每條執行緒結束後約有 200 bytes 不會釋放。
/// stack 實測最多用約 4.4 KB（含 TLS 握手），配 7 KB。
pub fn spawn_searcher(jobs: Receiver<SearchJob>) -> Result<()> {
    std::thread::Builder::new().name("search".into()).stack_size(7 * 1024).spawn(move || {
        for SearchJob { sender, call_id, arguments } in jobs {
            let query = serde_json::from_str::<serde_json::Value>(&arguments)
                .ok()
                .and_then(|a| a["query"].as_str().map(str::to_string))
                .unwrap_or_default();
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
            // SAFETY: 查詢目前 task 的 stack 剩餘最小值（bytes）
            info!("[stack] 查詢執行緒剩餘最少 {} bytes", unsafe { sys::uxTaskGetStackHighWaterMark(core::ptr::null_mut()) });
            let _ = reply(&sender, &call_id, &output);
        }
    })?;
    Ok(())
}
