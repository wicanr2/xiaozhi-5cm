//! 雲端個性與記憶：Google Apps Script 網頁服務，資料存在家人自己的 Google 試算表（docs/07-cloud-memory.md）。
//!
//! - 讀取：連上 Realtime 後由網路執行緒抓取，組成只帶 instructions 的 session.update 補送
//!   （實測部分更新會保留工具與聲線）。不在喚醒時抓，避免拖慢回應，也避免兩條 TLS 同時握手。
//! - 寫入：模型呼叫 memory 工具，參數原樣轉給 Apps Script，回應原樣回給模型。
//!   規則仿照 Hermes Agent：add、patch、remove，超過上限整批拒絕，由模型自己整理舊條目。
//!
//! 上限（字）由 Apps Script 決定：個性 600、家人檔案 600、亮亮的筆記 900。中文一字 3 bytes，
//! 加上韌體內建指示，session.update 約 9 KB，ESP32 對話中還負擔得起。

use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use esp_idf_svc::{
    http::{
        client::{Configuration, EspHttpConnection},
        Method,
    },
    sys,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::config;

/// Apps Script 回應上限；正常約 3 到 8 KB
const BODY_CAP: usize = 16 * 1024;
/// 回給模型的工具結果上限
const REPLY_CAP: usize = 6 * 1024;

const GUIDE: &str = "\n\n# 記憶的用法\n\
- 上面是家人檔案與你的筆記，存在雲端，每次對話開始時載入。\n\
- 主人說出喜好、生日、家人的名字、約定、重要的事時，主動呼叫 memory 記下；主人說「記住…」一定要記。\
小事、閒聊、查得到的資訊、只跟這次對話有關的事不要記。\n\
- 喜好、生日、習慣寫進 user；家裡的事、約定、近況寫進 memory。每筆簡短，一筆只寫一件事，寫清楚是誰。\n\
- 用量超過 80%，或 memory 回報超過上限時，在同一批 operations 先 remove 過時或重複的、或 patch 縮短，再 add 新的。\n\
- 這次對話寫入的內容下次對話才會出現在上面；這次以工具回傳的為準。";

#[derive(Deserialize, Default)]
struct Store {
    #[serde(default)]
    entries: Vec<String>,
    #[serde(default)]
    used: u32,
    #[serde(default)]
    limit: u32,
}

#[derive(Deserialize)]
struct Profile {
    ok: bool,
    #[serde(default)]
    error: String,
    #[serde(default)]
    soul: String,
    #[serde(default)]
    memory: Store,
    #[serde(default)]
    user: Store,
}

pub fn enabled() -> bool {
    !config::PROFILE_URL.is_empty()
}

/// 抓雲端個性與記憶，組成 session.update（只帶 instructions）的 JSON 字串
pub fn session_update() -> Result<String> {
    let raw = post(&json!({"secret": config::PROFILE_SECRET, "action": "get"}).to_string())?;
    let p: Profile = serde_json::from_slice(&raw).map_err(|e| anyhow!("雲端回應不是預期的 JSON：{e}"))?;
    drop(raw);
    if !p.ok {
        bail!("雲端拒絕：{}", p.error);
    }
    let extra = p.soul.len() + p.memory.entries.iter().chain(&p.user.entries).map(|s| s.len() + 8).sum::<usize>();
    let mut out = String::with_capacity(config::INSTRUCTIONS.len() + extra + GUIDE.len() + 512);
    out.push_str(r#"{"type":"session.update","session":{"type":"realtime","instructions":""#);
    esc(&mut out, config::INSTRUCTIONS);
    if !p.soul.trim().is_empty() {
        esc(&mut out, "\n\n# 亮亮的個性（家人在雲端設定，說話方式以這裡為準）\n");
        esc(&mut out, p.soul.trim());
    }
    section(&mut out, "家人檔案（user）", &p.user);
    section(&mut out, "亮亮的筆記（memory）", &p.memory);
    esc(&mut out, GUIDE);
    out.push_str("\"}}");
    log::info!(
        "雲端記憶：個性 {} 字，家人檔案 {} 筆 {}/{}，筆記 {} 筆 {}/{}，session.update {} bytes",
        p.soul.chars().count(),
        p.user.entries.len(),
        p.user.used,
        p.user.limit,
        p.memory.entries.len(),
        p.memory.used,
        p.memory.limit,
        out.len()
    );
    Ok(out)
}

fn section(out: &mut String, title: &str, s: &Store) {
    let pct = if s.limit > 0 { s.used * 100 / s.limit } else { 0 };
    esc(out, &format!("\n\n# {title} [{pct}% — {}/{} 字]\n", s.used, s.limit));
    if s.entries.is_empty() {
        esc(out, "（目前沒有）");
    }
    for (i, e) in s.entries.iter().enumerate() {
        if i > 0 {
            esc(out, "\n");
        }
        esc(out, "§ ");
        esc(out, e);
    }
}

/// JSON 字串跳脫，直接寫進輸出，不另外配置整段字串
fn esc(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
}

/// memory 工具：把模型的參數（target、operations）轉給 Apps Script，回傳給模型的結果
pub fn memory_op(arguments: &str) -> String {
    let mut v: Value = serde_json::from_str(arguments).unwrap_or_else(|_| json!({}));
    v["secret"] = json!(config::PROFILE_SECRET);
    v["action"] = json!("memory");
    match post(&v.to_string()) {
        Ok(raw) => {
            let mut s = String::from_utf8_lossy(&raw).into_owned();
            if s.len() > REPLY_CAP {
                let mut cut = REPLY_CAP;
                while !s.is_char_boundary(cut) {
                    cut -= 1;
                }
                s.truncate(cut);
            }
            s
        }
        Err(e) => json!({"ok": false, "error": format!("雲端記憶連不上：{e}")}).to_string(),
    }
}

/// POST JSON；Apps Script 會回 302，轉址後要用 GET 取結果
fn post(body: &str) -> Result<Vec<u8>> {
    let mut url = config::PROFILE_URL.to_string();
    let mut first = true;
    for _ in 0..4 {
        let mut conn = EspHttpConnection::new(&Configuration {
            crt_bundle_attach: Some(sys::esp_crt_bundle_attach),
            timeout: Some(Duration::from_secs(20)),
            buffer_size: Some(2048),
            buffer_size_tx: Some(1024),
            ..Default::default()
        })?;
        if first {
            let len = body.len().to_string();
            conn.initiate_request(Method::Post, &url, &[("Content-Type", "application/json"), ("Content-Length", &len)])?;
            let mut sent = 0;
            while sent < body.len() {
                sent += conn.write(&body.as_bytes()[sent..])?;
            }
        } else {
            conn.initiate_request(Method::Get, &url, &[])?;
        }
        conn.initiate_response()?;
        let status = conn.status();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            url = conn.header("Location").ok_or_else(|| anyhow!("轉址沒有 Location"))?.to_string();
            first = false;
            continue;
        }
        let mut out = Vec::new();
        let mut buf = [0u8; 1024];
        loop {
            let n = conn.read(&mut buf)?;
            if n == 0 {
                break;
            }
            if out.len() + n > BODY_CAP {
                bail!("雲端回應超過 {BODY_CAP} bytes");
            }
            out.extend_from_slice(&buf[..n]);
        }
        if status != 200 {
            bail!("雲端 HTTP {status}：{}", String::from_utf8_lossy(&out[..out.len().min(200)]));
        }
        return Ok(out);
    }
    bail!("轉址太多次")
}
