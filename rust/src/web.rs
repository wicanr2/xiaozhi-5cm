//! 網路查詢：呼叫 OpenAI Responses API 的 web_search 工具，回傳適合語音播報的繁體中文摘要。
//! 與 Realtime 的 WebSocket 是兩條獨立的 TLS 連線，查完就關。

use std::time::Duration;

use anyhow::{bail, Result};
use esp_idf_svc::{
    http::{
        client::{Configuration, EspHttpConnection},
        Method,
    },
    sys,
};

const MAX_RESPONSE: usize = 32 * 1024;

pub fn web_search(api_key: &str, model: &str, query: &str) -> Result<String> {
    let mut conn = EspHttpConnection::new(&Configuration {
        crt_bundle_attach: Some(sys::esp_crt_bundle_attach),
        timeout: Some(Duration::from_secs(45)),
        buffer_size: Some(2048),
        buffer_size_tx: Some(1024),
        ..Default::default()
    })?;
    let body = serde_json::json!({
        "model": model,
        "tools": [{"type": "web_search"}],
        "instructions": "你是語音助理的查詢工具。用繁體中文、台灣用語，三句以內摘要重點，附上資料的日期。不要網址、不要條列、不要 Markdown，適合直接念出來。",
        "input": query,
    })
    .to_string();
    let auth = format!("Bearer {api_key}");
    let len = body.len().to_string();
    conn.initiate_request(
        Method::Post,
        "https://api.openai.com/v1/responses",
        &[("Authorization", &auth), ("Content-Type", "application/json"), ("Content-Length", &len)],
    )?;
    let mut sent = 0;
    while sent < body.len() {
        sent += conn.write(&body.as_bytes()[sent..])?;
    }
    conn.initiate_response()?;
    let status = conn.status();

    let mut raw = Vec::with_capacity(4096);
    let mut buf = [0u8; 1024];
    loop {
        let n = conn.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if raw.len() + n > MAX_RESPONSE {
            bail!("回應超過 {MAX_RESPONSE} bytes");
        }
        raw.extend_from_slice(&buf[..n]);
    }
    if status != 200 {
        bail!("HTTP {status}：{}", String::from_utf8_lossy(&raw[..raw.len().min(200)]));
    }

    // 取 output[] 裡 type=message 的 content[] 中 type=output_text 的 text
    let v: serde_json::Value = serde_json::from_slice(&raw)?;
    let mut text = String::new();
    for item in v["output"].as_array().into_iter().flatten() {
        if item["type"] == "message" {
            for c in item["content"].as_array().into_iter().flatten() {
                if c["type"] == "output_text" {
                    if let Some(t) = c["text"].as_str() {
                        text.push_str(t);
                    }
                }
            }
        }
    }
    if text.is_empty() {
        bail!("回應沒有 output_text");
    }
    Ok(text)
}
