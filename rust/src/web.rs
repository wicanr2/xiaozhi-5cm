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

/// SSE 單行上限；更長的行（response.completed 等整包事件）直接略過，不放進記憶體
const LINE_CAP: usize = 4096;
/// 摘要文字上限
const TEXT_CAP: usize = 4096;
const TEXT_DELTA: &[u8] = br#""type":"response.output_text.delta""#;

fn contains(h: &[u8], n: &[u8]) -> bool {
    h.windows(n.len()).any(|w| w == n)
}

/// 查詢用串流（SSE）回傳，只收 output_text 的文字片段。
/// 不限制時模型可能搜 4 到 5 次，花 20 到 30 秒、回應 30 到 40 KB；
/// reasoning low 加 max_tool_calls 2 實測 4 到 8 秒。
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
        "reasoning": {"effort": "low"},
        "max_tool_calls": 2,
        "stream": true,
        "instructions": "你是語音助理的查詢工具。用繁體中文、台灣用語，只講最重要的一兩件事，兩句以內、總共不超過 80 個字，附上資料的日期。不要網址、不要條列、不要 Markdown，適合直接念出來。",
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

    let mut buf = [0u8; 1024];
    if status != 200 {
        let n = conn.read(&mut buf).unwrap_or(0);
        bail!("HTTP {status}：{}", String::from_utf8_lossy(&buf[..n.min(300)]));
    }

    let mut text = String::new();
    let mut line: Vec<u8> = Vec::with_capacity(1024);
    let mut skipping = false;
    let mut failed: Option<String> = None;
    loop {
        let n = conn.read(&mut buf)?;
        if n == 0 {
            break;
        }
        for &c in &buf[..n] {
            if c != b'\n' {
                if !skipping {
                    if line.len() < LINE_CAP {
                        line.push(c);
                    } else {
                        skipping = true;
                        line.clear();
                    }
                }
                continue;
            }
            if !skipping && line.starts_with(b"data: ") {
                let data = &line[6..];
                if contains(data, TEXT_DELTA) {
                    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(data) {
                        if let Some(d) = v["delta"].as_str() {
                            if text.len() + d.len() <= TEXT_CAP {
                                text.push_str(d);
                            }
                        }
                    }
                } else if contains(data, br#""type":"response.failed""#) || contains(data, br#""type":"error""#) {
                    failed = Some(String::from_utf8_lossy(&data[..data.len().min(300)]).into_owned());
                }
            }
            skipping = false;
            line.clear();
        }
    }
    if text.is_empty() {
        bail!("回應沒有 output_text{}", failed.map(|f| format!("：{f}")).unwrap_or_default());
    }
    Ok(strip_links(&text))
}

/// 去掉 markdown 連結：`([來源](網址))` 整段刪除，`[文字](網址)` 只留文字。
/// 模型有時仍會附上引用來源，念出來是一串網址。
fn strip_links(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('[') {
        let Some(j) = rest[i..].find("](").map(|j| i + j) else { break };
        let Some(k) = rest[j..].find(')').map(|k| j + k) else { break };
        let text = &rest[i + 1..j];
        let before = &rest[..i];
        if before.ends_with('(') && rest[k + 1..].starts_with(')') {
            // ([來源](網址))：連同外層括號與前面的空白一起刪
            out.push_str(before[..before.len() - 1].trim_end());
            rest = &rest[k + 2..];
        } else {
            out.push_str(before);
            out.push_str(text);
            rest = &rest[k + 1..];
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}
