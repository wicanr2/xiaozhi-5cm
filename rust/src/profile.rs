//! 雲端個性與記憶：Google Apps Script 網頁服務，資料存在家人自己的 Google 試算表（docs/07-cloud-memory.md）。
//!
//! - 讀取：ESP32 讀一次要 8 秒以上（script.google.com 與轉址後的 googleusercontent.com 兩條 TLS，
//!   加上 Apps Script 執行），所以不在對話中讀。待機時由網路執行緒讀取，原始 JSON 存進 flash 的
//!   assets 分區（內容有變才寫）；對話開始時從 flash 取出，直接放進第一次的 session.update。
//!   更新時機：開機後、對話中寫過記憶的那次對話結束後、待機每 60 分鐘、指令介面 profile.refresh。
//! - 寫入：模型呼叫 memory 工具，參數原樣轉給 Apps Script，回應原樣回給模型。
//!   規則仿照 Hermes Agent：add、patch、remove，超過上限整批拒絕，由模型自己整理舊條目。
//!
//! 上限（字）由 Apps Script 決定：個性 600、家人檔案 600、亮亮的筆記 900。中文一字 3 bytes，
//! 加上韌體內建指示，session.update 約 9 KB，ESP32 對話開始時負擔得起。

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

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use crate::config;

/// 對話中寫過記憶：對話結束後要重新讀一次，下次對話才看得到
pub static DIRTY: AtomicBool = AtomicBool::new(false);

/// Apps Script 回應上限；正常約 3 到 8 KB
const BODY_CAP: usize = 16 * 1024;
/// 回給模型的工具結果上限
const REPLY_CAP: usize = 6 * 1024;

const GUIDE: &str = "\n\n# 記憶的用法\n\
- 上面是家人檔案與你的筆記，存在雲端，每次對話開始時載入。\n\
- 主人說出喜好、生日、家人的名字、約定、重要的事時，主動呼叫 memory 記下；主人說「記住…」一定要記。\
小事、閒聊、查得到的資訊、只跟這次對話有關的事不要記。\n\
- 喜好、生日、習慣寫進 user；家裡的事、約定、近況寫進 memory。每筆簡短，一筆只寫一件事，寫清楚是誰。\n\
- 寫之前先看上面有沒有記過：已經有的不要再 add；內容變了就用 patch 改那一筆。\n\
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

/// 雲端記憶開關（指令介面 profile on/off，存在 NVS；預設開）
pub static MODE_ON: AtomicBool = AtomicBool::new(true);

/// 有設定網址而且開關是開的
pub fn enabled() -> bool {
    configured() && MODE_ON.load(Relaxed)
}

pub fn configured() -> bool {
    !config::PROFILE_URL.is_empty()
}

/// 待機時呼叫：從雲端讀個性與記憶，存進 flash 快取
pub fn refresh() -> Result<()> {
    let raw = post(&json!({"secret": config::PROFILE_SECRET, "action": "get"}).to_string())?;
    let p: Profile = serde_json::from_slice(&raw).map_err(|e| anyhow!("雲端回應不是預期的 JSON：{e}"))?;
    if !p.ok {
        bail!("雲端拒絕：{}", p.error);
    }
    let changed = cache_write(&raw)?;
    log::info!(
        "雲端記憶{}：個性 {} 字，家人檔案 {} 筆 {}/{}，筆記 {} 筆 {}/{}",
        if changed { "已更新" } else { "沒有變" },
        p.soul.chars().count(),
        p.user.entries.len(),
        p.user.used,
        p.user.limit,
        p.memory.entries.len(),
        p.memory.used,
        p.memory.limit
    );
    Ok(())
}

/// 對話開始時呼叫：韌體指示加上 flash 快取裡的個性與記憶；沒有快取就只有韌體指示
pub fn instructions() -> String {
    let base = config::INSTRUCTIONS;
    let Some(raw) = cache_read() else { return base.to_string() };
    let Ok(p) = serde_json::from_slice::<Profile>(&raw) else { return base.to_string() };
    drop(raw);
    let mut out = String::with_capacity(base.len() + 4096);
    out.push_str(base);
    if !p.soul.trim().is_empty() {
        out.push_str("\n\n# 亮亮的個性（家人在雲端設定，說話方式以這裡為準）\n");
        out.push_str(p.soul.trim());
    }
    section(&mut out, "家人檔案（user）", &p.user);
    section(&mut out, "亮亮的筆記（memory）", &p.memory);
    out.push_str(GUIDE);
    out
}

fn section(out: &mut String, title: &str, s: &Store) {
    let pct = if s.limit > 0 { s.used * 100 / s.limit } else { 0 };
    out.push_str(&format!("\n\n# {title} [{pct}% — {}/{} 字]\n", s.used, s.limit));
    if s.entries.is_empty() {
        out.push_str("（目前沒有）");
    }
    for (i, e) in s.entries.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str("§ ");
        out.push_str(e);
    }
}

/// flash 快取：assets 分區開頭 4 bytes 長度（little-endian），接著是 Apps Script 回傳的原始 JSON
fn partition() -> Option<*const sys::esp_partition_t> {
    // SAFETY: 查詢分區表，回傳的指標在程式執行期間有效
    let p = unsafe {
        sys::esp_partition_find_first(
            sys::esp_partition_type_t_ESP_PARTITION_TYPE_DATA,
            sys::esp_partition_subtype_t_ESP_PARTITION_SUBTYPE_DATA_SPIFFS,
            c"assets".as_ptr(),
        )
    };
    (!p.is_null()).then_some(p)
}

fn cache_read() -> Option<Vec<u8>> {
    let part = partition()?;
    let mut len = [0u8; 4];
    // SAFETY: part 有效，len 是 4 bytes 的緩衝
    if unsafe { sys::esp_partition_read(part, 0, len.as_mut_ptr().cast(), 4) } != 0 {
        return None;
    }
    let len = u32::from_le_bytes(len) as usize;
    if len == 0 || len > BODY_CAP {
        return None; // 0xFFFFFFFF：剛燒錄完、還沒寫過
    }
    let mut buf = vec![0u8; len];
    // SAFETY: buf 有 len bytes
    (unsafe { sys::esp_partition_read(part, 4, buf.as_mut_ptr().cast(), len) } == 0).then_some(buf)
}

/// 內容有變才寫（避免磨損 flash），回傳有沒有寫
fn cache_write(data: &[u8]) -> Result<bool> {
    if cache_read().as_deref() == Some(data) {
        return Ok(false);
    }
    let part = partition().ok_or_else(|| anyhow!("找不到 assets 分區"))?;
    let erase = (4 + data.len()).div_ceil(4096) * 4096;
    // SAFETY: part 有效；範圍在分區內（BODY_CAP 遠小於 1 MB）；data 在呼叫期間有效
    unsafe {
        esp_idf_svc::sys::esp!(sys::esp_partition_erase_range(part, 0, erase))?;
        let len = (data.len() as u32).to_le_bytes();
        esp_idf_svc::sys::esp!(sys::esp_partition_write(part, 0, len.as_ptr().cast(), 4))?;
        esp_idf_svc::sys::esp!(sys::esp_partition_write(part, 4, data.as_ptr().cast(), data.len()))?;
    }
    Ok(true)
}

/// memory 工具：把模型的參數（target、operations）轉給 Apps Script，回傳給模型的結果
pub fn memory_op(arguments: &str) -> String {
    let mut v: Value = serde_json::from_str(arguments).unwrap_or_else(|_| json!({}));
    v["secret"] = json!(config::PROFILE_SECRET);
    v["action"] = json!("memory");
    match post(&v.to_string()) {
        Ok(raw) => {
            let mut s = String::from_utf8_lossy(&raw).into_owned();
            if s.contains(r#""ok":true"#) {
                DIRTY.store(true, Relaxed);
            }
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
