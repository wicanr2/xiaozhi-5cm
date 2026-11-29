//! gpt-audio（Chat Completions 串流）：清唱與招呼台詞。
//!
//! Realtime 模型多半拒唱，Chat Completions 的 gpt-audio 系列實測每次都會唱（docs/05「唱歌」）。
//! 串流時一個 SSE 事件可長達 39 KB（base64 語音），所以不按行讀：直接在位元組流裡找 `"data":"`，
//! 找到後交給 AudioStream 邊收邊解碼，送進播放佇列。

use std::{sync::mpsc::SyncSender, time::Duration};

use anyhow::{bail, Result};
use esp_idf_svc::{
    http::{
        client::{Configuration, EspHttpConnection},
        Method,
    },
    sys,
};

use crate::{
    config,
    realtime::{AudioChunk, AudioStream},
};

/// 語音資料的 JSON 鍵；SSE 的 `data: ` 前綴沒有引號，不會誤判
const DATA_KEY: &[u8] = br#""data":""#;
/// 最多收這麼多秒，避免模型唱太久
const MAX_SECONDS: usize = 75;

pub const SING_SYSTEM: &str = "你是桌上型語音小機器人「亮亮」，聲音活潑、像小女孩，台灣口音。\
主人點歌時，直接用清唱的方式唱出來：照旋律唱歌詞，拉長音、有高低起伏，不要用念的。\
開頭最多一句「來囉」，不要解釋。唱一段約 20 到 40 秒。\
不會唱或不能唱的歌，就用一句話說明，並推薦一首兒歌。";

pub const SAY_SYSTEM: &str = "你是語音播報器。把使用者給的句子用亮亮的聲音念出來：活潑、溫柔，像小女孩在打招呼，台灣口音。\
只念這一句，一字不改，前後不要加任何話。";

/// 招呼台詞要包起來，否則問句會被當成問題回答（實測）
pub fn say_prompt(line: &str) -> String {
    format!("請念出引號裡的台詞，不要回答它，也不要念引號：「{line}」")
}

/// 呼叫 gpt-audio 串流，語音送進 audio_tx。回傳收到的語音秒數。
pub fn stream(system: &str, user: &str, audio_tx: &SyncSender<AudioChunk>) -> Result<f32> {
    let mut conn = EspHttpConnection::new(&Configuration {
        crt_bundle_attach: Some(sys::esp_crt_bundle_attach),
        timeout: Some(Duration::from_secs(60)),
        buffer_size: Some(2048),
        buffer_size_tx: Some(1024),
        ..Default::default()
    })?;
    let body = serde_json::json!({
        "model": config::GPT_AUDIO_MODEL,
        "modalities": ["text", "audio"],
        "audio": {"voice": config::OPENAI_VOICE, "format": "pcm16"},
        "stream": true,
        "messages": [{"role": "system", "content": system}, {"role": "user", "content": user}],
    })
    .to_string();
    let auth = format!("Bearer {}", config::OPENAI_API_KEY);
    let len = body.len().to_string();
    conn.initiate_request(
        Method::Post,
        "https://api.openai.com/v1/chat/completions",
        &[("Authorization", &auth), ("Content-Type", "application/json"), ("Content-Length", &len)],
    )?;
    let mut sent = 0;
    while sent < body.len() {
        sent += conn.write(&body.as_bytes()[sent..])?;
    }
    conn.initiate_response()?;
    let status = conn.status();
    let mut buf = [0u8; 1024];
    if status != 200 {
        let n = conn.read(&mut buf).unwrap_or(0);
        bail!("gpt-audio HTTP {status}：{}", String::from_utf8_lossy(&buf[..n.min(300)]));
    }

    let mut audio = AudioStream::new(true);
    let mut matched = 0usize; // DATA_KEY 已比對到第幾個字元
    let mut in_audio = false;
    let mut b64_chars = 0usize;
    let max_chars = MAX_SECONDS * 48_000 / 3 * 4;
    loop {
        let n = conn.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if crate::tools::STREAM_CANCEL.load(std::sync::atomic::Ordering::Relaxed) {
            log::info!("主人插話，停止接收 gpt-audio");
            audio.finish(audio_tx);
            return Ok(b64_chars as f32 * 3.0 / 4.0 / 48_000.0);
        }
        let mut i = 0;
        while i < n {
            if in_audio {
                match audio.feed(&buf[i..n], audio_tx) {
                    Some(used) => {
                        b64_chars += used;
                        i += used;
                        audio.finish(audio_tx);
                        in_audio = false;
                    }
                    None => {
                        b64_chars += n - i;
                        i = n;
                    }
                }
                if b64_chars > max_chars {
                    log::warn!("gpt-audio 超過 {MAX_SECONDS} 秒，停止接收");
                    audio.finish(audio_tx);
                    return Ok(b64_chars as f32 * 3.0 / 4.0 / 48_000.0);
                }
            } else {
                let c = buf[i];
                i += 1;
                if c == DATA_KEY[matched] {
                    matched += 1;
                    if matched == DATA_KEY.len() {
                        matched = 0;
                        in_audio = true;
                    }
                } else {
                    // 這個樣式只有引號重複出現，失配時退回「已比對到一個引號」或從頭開始
                    matched = usize::from(c == b'"');
                }
            }
        }
    }
    if in_audio {
        audio.finish(audio_tx);
    }
    Ok(b64_chars as f32 * 3.0 / 4.0 / 48_000.0)
}
