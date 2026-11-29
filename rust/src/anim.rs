//! LLM 動畫：把主題交給 gpt-5.5（Responses API、JSON schema），由它編排每一格的基本圖形，ESP32 照著畫在 128x64 OLED。
//!
//! 每個圖形是一行字串，欄位用空白分隔，最後的 f 是 1 實心、0 空心：
//! `L x1 y1 x2 y2`（線）、`R x y w h f`（矩形）、`C cx cy r f`（圓）、`E cx cy rx ry f`（橢圓）、
//! `T x1 y1 x2 y2 x3 y3 f`（三角形）、`P x y`（點）、`S x y 英數字`（文字，6x10）。
//! 一行字串比每個圖形一個 JSON 物件省一半 token：實測 gpt-5.5 產生一段約 8 到 10 秒、1.1 到 1.4 KB。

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

use crate::config;

const MAX_FRAMES: usize = 8;
const MAX_PRIMS: usize = 32;
const BODY_CAP: usize = 24 * 1024;

const INSTR: &str = "你是 128x64 單色 OLED 的動畫師。依主題畫一段簡單可愛的循環動畫。座標原點在左上角，x 0..127、y 0..63。\n\
每個圖形是一個字串，欄位用空白分隔，最後的 f 是 1 實心、0 空心：\n\
L x1 y1 x2 y2（線）｜R x y w h f（矩形）｜C cx cy r f（圓）｜E cx cy rx ry f（橢圓）｜T x1 y1 x2 y2 x3 y3 f（三角形）｜P x y（點）｜S x y 英數字（文字，每字 6x10）\n\
規則：3 到 6 格，每格 4 到 20 個圖形；每一格都畫完整畫面；動作明顯（位置、大小、形狀改變）；主體放中間、佔畫面一半以上；\
ms 是每格毫秒 120 到 400；loops 2 到 5；title 用繁體中文。";

/// 待機隨機動畫：裝置隨機挑一個主題，模型自由發揮
const TOPICS: &[&str] = &[
    "跳舞的貓", "下雨的天空", "跳動的愛心", "飛上天的火箭", "游泳的魚", "眨眼的星星", "開過去的小火車",
    "長大的花", "吹泡泡", "揮手的機器人", "跳跳的兔子", "飄動的雲和太陽", "爬行的蝸牛", "飛翔的小鳥",
    "旋轉的風車", "下雪的夜晚", "冒煙的蛋糕蠟燭", "開過去的汽車", "盪鞦韆", "跳繩的小朋友", "月亮和星星",
    "彈跳的球", "噴水的鯨魚", "飛舞的蝴蝶", "放風箏", "打鼓", "冒泡的熱湯", "搖尾巴的小狗",
];

pub fn random_idea() -> String {
    // SAFETY: 純查詢
    let r = unsafe { sys::esp_random() } as usize;
    format!("{}，自由發揮，加一點小驚喜", TOPICS[r % TOPICS.len()])
}

#[derive(Clone, Copy)]
pub enum Prim {
    Line([i16; 4]),
    Rect([i16; 4], bool),
    Circle([i16; 3], bool),
    Ellipse([i16; 4], bool),
    Tri([i16; 6], bool),
    Pixel([i16; 2]),
    /// 文字放在 Anim::texts，這裡是索引與座標
    Text(u16, [i16; 2]),
}

pub struct Anim {
    pub title: String,
    pub frame_ms: u32,
    pub loops: u32,
    pub frames: Vec<Vec<Prim>>,
    pub texts: Vec<String>,
}

#[derive(Deserialize)]
struct Raw {
    title: String,
    ms: i64,
    loops: i64,
    frames: Vec<Vec<String>>,
}

impl Anim {
    fn parse(raw: Raw) -> Result<Self> {
        let mut texts = Vec::new();
        let mut frames = Vec::new();
        for f in raw.frames.iter().take(MAX_FRAMES) {
            let mut prims = Vec::new();
            for s in f.iter().take(MAX_PRIMS) {
                if let Some(p) = parse_prim(s, &mut texts) {
                    prims.push(p);
                }
            }
            frames.push(prims);
        }
        if frames.is_empty() {
            bail!("動畫沒有任何一格");
        }
        Ok(Self {
            title: raw.title.chars().take(20).collect(),
            frame_ms: raw.ms.clamp(80, 600) as u32,
            loops: raw.loops.clamp(1, 6) as u32,
            frames,
            texts,
        })
    }

    /// 播完一次的總時間（毫秒）
    pub fn duration_ms(&self) -> u32 {
        self.frame_ms * self.frames.len() as u32 * self.loops
    }
}

fn parse_prim(s: &str, texts: &mut Vec<String>) -> Option<Prim> {
    let mut it = s.split_whitespace();
    let op = it.next()?.to_ascii_uppercase();
    if op == "S" {
        let x = it.next()?.parse().ok()?;
        let y = it.next()?.parse().ok()?;
        let t: String = it.collect::<Vec<_>>().join(" ").chars().filter(|c| c.is_ascii_graphic() || *c == ' ').take(21).collect();
        texts.push(t);
        return Some(Prim::Text((texts.len() - 1) as u16, [x, y]));
    }
    let n: Vec<i16> = it.filter_map(|v| v.parse::<i32>().ok()).map(|v| v.clamp(-256, 512) as i16).collect();
    let f = |i: usize| n.get(i).copied().unwrap_or(0) != 0;
    Some(match op.as_str() {
        "L" if n.len() >= 4 => Prim::Line([n[0], n[1], n[2], n[3]]),
        "R" if n.len() >= 4 => Prim::Rect([n[0], n[1], n[2], n[3]], f(4)),
        "C" if n.len() >= 3 => Prim::Circle([n[0], n[1], n[2]], f(3)),
        "E" if n.len() >= 4 => Prim::Ellipse([n[0], n[1], n[2], n[3]], f(4)),
        "T" if n.len() >= 6 => Prim::Tri([n[0], n[1], n[2], n[3], n[4], n[5]], f(6)),
        "P" if n.len() >= 2 => Prim::Pixel([n[0], n[1]]),
        _ => return None,
    })
}

#[derive(Deserialize)]
struct Resp {
    #[serde(default)]
    output: Vec<OutItem>,
}

#[derive(Deserialize)]
struct OutItem {
    #[serde(default)]
    content: Vec<Content>,
}

#[derive(Deserialize)]
struct Content {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    text: String,
}

/// 請模型依主題編排動畫（阻塞，約 8 到 10 秒）
pub fn generate(idea: &str) -> Result<Anim> {
    let schema = serde_json::json!({
        "type": "object", "additionalProperties": false, "required": ["title", "ms", "loops", "frames"],
        "properties": {
            "title": {"type": "string"}, "ms": {"type": "integer"}, "loops": {"type": "integer"},
            "frames": {"type": "array", "items": {"type": "array", "items": {"type": "string"}}}
        }
    });
    let mut body = serde_json::json!({
        "model": config::ANIM_MODEL,
        "instructions": INSTR,
        "input": format!("主題：{idea}"),
        "text": {"format": {"type": "json_schema", "name": "oled_animation", "strict": true, "schema": schema}},
    });
    if config::ANIM_MODEL.starts_with("gpt-5.5") {
        body["reasoning"] = serde_json::json!({"effort": "none"});
    }
    let body = body.to_string();
    let mut conn = EspHttpConnection::new(&Configuration {
        crt_bundle_attach: Some(sys::esp_crt_bundle_attach),
        timeout: Some(Duration::from_secs(45)),
        buffer_size: Some(2048),
        buffer_size_tx: Some(1024),
        ..Default::default()
    })?;
    let auth = format!("Bearer {}", config::OPENAI_API_KEY);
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
    drop(body);
    conn.initiate_response()?;
    let status = conn.status();
    let mut out = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        let n = conn.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if out.len() + n > BODY_CAP {
            bail!("動畫回應超過 {BODY_CAP} bytes");
        }
        out.extend_from_slice(&buf[..n]);
    }
    drop(conn);
    if status != 200 {
        bail!("動畫 HTTP {status}：{}", String::from_utf8_lossy(&out[..out.len().min(200)]));
    }
    let resp: Resp = serde_json::from_slice(&out)?;
    drop(out);
    let text = resp
        .output
        .iter()
        .flat_map(|o| o.content.iter())
        .find(|c| c.kind == "output_text")
        .map(|c| c.text.as_str())
        .ok_or_else(|| anyhow!("回應沒有 output_text"))?;
    Anim::parse(serde_json::from_str(text)?)
}
