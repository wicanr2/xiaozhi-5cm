//! LLM 動畫：把主題交給 gpt-5.5（Responses API、JSON schema），由它編排每一格的基本圖形，ESP32 照著畫在 128x64 OLED。
//!
//! 每個圖形是一行字串，欄位用空白分隔，最後的 f 是 1 實心、0 空心：
//! `L x1 y1 x2 y2`（線）、`R x y w h f`（矩形）、`C cx cy r f`（圓）、`E cx cy rx ry f`（橢圓）、
//! `T x1 y1 x2 y2 x3 y3 f`（三角形）、`P x y`（點）、`S x y 英數字`（文字，6x10）。
//! 一行字串比每個圖形一個 JSON 物件省一半 token。
//!
//! 一段 8 到 12 格的小故事，gpt-5.5 要寫 14 到 19 秒（筆電實測），所以用串流：模型每寫完一格，
//! 畫面執行緒就先畫出來（照模型寫的速度一格一格出現），寫完後再用正常速度完整播 1 到 2 次。

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{bail, Result};
use esp_idf_svc::{
    http::{
        client::{Configuration, EspHttpConnection},
        Method,
    },
    sys,
};
use serde::Deserialize;

use crate::config;

const MAX_FRAMES: usize = 16;
const MAX_PRIMS: usize = 32;
/// 模型輸出的動畫 JSON 上限（12 格約 2.2 到 2.8 KB）
const TEXT_CAP: usize = 12 * 1024;
/// SSE 單行上限；response.completed 等整包事件比這長，直接略過
const LINE_CAP: usize = 4096;
const TEXT_DELTA: &[u8] = br#""type":"response.output_text.delta""#;

const INSTR: &str = "你是 128x64 單色 OLED 的動畫師。依主題畫一段簡單可愛的循環動畫。座標原點在左上角，x 0..127、y 0..63。\n\
每個圖形是一個字串，欄位用空白分隔，最後的 f 是 1 實心、0 空心：\n\
L x1 y1 x2 y2（線）｜R x y w h f（矩形）｜C cx cy r f（圓）｜E cx cy rx ry f（橢圓）｜T x1 y1 x2 y2 x3 y3 f（三角形）｜P x y（點）｜S x y 英數字（文字，每字 6x10）\n\
規則：畫成一個有開始、經過、結尾的小故事，8 到 12 格，每格 4 到 20 個圖形；每一格都畫完整畫面；\
相鄰兩格動作連貫、變化明顯（位置、大小、形狀改變）；主體佔畫面一半以上；\
圖形不能旋轉，物體只做移動、放大縮小或局部變化（眨眼、揮手、火焰長短），不要畫成傾斜的樣子；\
先寫 title、ms、loops，再寫 frames；ms 是每格毫秒 250 到 600；loops 1 到 2；title 用繁體中文。";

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

/// 邊收邊畫：網路執行緒一格一格加進來，畫面執行緒同時播放；done 表示收完
pub struct Live {
    pub anim: Anim,
    pub done: bool,
}

pub type LiveRef = Arc<Mutex<Live>>;

/// 已經完整的動畫（重播、指令介面 anim.play）
pub fn finished(anim: Anim) -> LiveRef {
    Arc::new(Mutex::new(Live { anim, done: true }))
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
            frame_ms: raw.ms.clamp(80, 800) as u32,
            loops: raw.loops.clamp(1, 4) as u32,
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

fn contains(h: &[u8], n: &[u8]) -> bool {
    h.windows(n.len()).any(|w| w == n)
}

/// 從持續變長的 JSON 文字裡，找出已經寫完的格（`"frames":[` 之後一個個 `[...]`）
#[derive(Default)]
struct FrameScanner {
    cursor: Option<usize>,
}

impl FrameScanner {
    fn scan<'a>(&mut self, text: &'a str) -> Vec<&'a str> {
        let mut out = Vec::new();
        let b = text.as_bytes();
        if self.cursor.is_none() {
            let Some(i) = text.find("\"frames\"") else { return out };
            let Some(j) = text[i..].find('[') else { return out };
            self.cursor = Some(i + j + 1);
        }
        let mut k = self.cursor.unwrap();
        loop {
            while k < b.len() && (b[k] == b',' || b[k].is_ascii_whitespace()) {
                k += 1;
            }
            if k >= b.len() || b[k] != b'[' {
                break;
            }
            // 找對應的 ]，字串裡的 ] 與跳脫字元不算
            let (mut in_str, mut esc, mut end) = (false, false, None);
            for (m, &c) in b.iter().enumerate().skip(k + 1) {
                if in_str {
                    match (esc, c) {
                        (true, _) => esc = false,
                        (false, b'\\') => esc = true,
                        (false, b'"') => in_str = false,
                        _ => {}
                    }
                } else if c == b'"' {
                    in_str = true;
                } else if c == b']' {
                    end = Some(m);
                    break;
                }
            }
            let Some(e) = end else { break };
            out.push(&text[k..=e]);
            k = e + 1;
        }
        self.cursor = Some(k);
        out
    }
}

/// 從還沒寫完的 JSON 取出數字欄位（例如 `"ms":350`）
fn num_field(text: &str, key: &str) -> Option<i64> {
    let i = text.find(key)? + key.len();
    let rest = text[i..].trim_start_matches([' ', ':']);
    let n: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    n.parse().ok()
}

fn str_field(text: &str, key: &str) -> Option<String> {
    let i = text.find(key)? + key.len();
    let rest = text[i..].trim_start_matches([' ', ':']).strip_prefix('"')?;
    Some(rest[..rest.find('"')?].chars().take(20).collect())
}

pub struct Summary {
    pub title: String,
    pub frames: usize,
    pub prims: usize,
    pub seconds: u32,
}

/// 請模型依主題編排動畫，串流接收，每收完一格就交給畫面執行緒播放（阻塞到收完，約 15 到 30 秒）
pub fn generate(idea: &str, ui: &crate::ui::Ui) -> Result<Summary> {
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
        "stream": true,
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
    let mut buf = [0u8; 1024];
    if status != 200 {
        let n = conn.read(&mut buf).unwrap_or(0);
        bail!("動畫 HTTP {status}：{}", String::from_utf8_lossy(&buf[..n.min(300)]));
    }

    let live: LiveRef = Arc::new(Mutex::new(Live {
        anim: Anim { title: String::new(), frame_ms: 350, loops: 1, frames: Vec::new(), texts: Vec::new() },
        done: false,
    }));
    let mut started = false;
    let t0 = std::time::Instant::now();
    let mut text = String::new();
    let mut scanner = FrameScanner::default();
    let mut line: Vec<u8> = Vec::with_capacity(512);
    let mut skipping = false;
    let mut failed: Option<String> = None;
    let result = (|| -> Result<()> {
        loop {
            let n = conn.read(&mut buf)?;
            if n == 0 {
                return Ok(());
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
                                if text.len() + d.len() > TEXT_CAP {
                                    bail!("動畫超過 {TEXT_CAP} bytes");
                                }
                                text.push_str(d);
                            }
                        }
                        let frames = scanner.scan(&text);
                        if !frames.is_empty() {
                            let mut l = live.lock().unwrap();
                            if l.anim.frames.is_empty() {
                                if let Some(ms) = num_field(&text, "\"ms\"") {
                                    l.anim.frame_ms = ms.clamp(80, 800) as u32;
                                }
                                if let Some(t) = str_field(&text, "\"title\"") {
                                    l.anim.title = t;
                                }
                            }
                            for f in frames {
                                if l.anim.frames.len() >= MAX_FRAMES {
                                    break;
                                }
                                let Ok(strs) = serde_json::from_str::<Vec<String>>(f) else { continue };
                                let Live { anim, .. } = &mut *l;
                                let prims = strs.iter().take(MAX_PRIMS).filter_map(|s| parse_prim(s, &mut anim.texts)).collect();
                                anim.frames.push(prims);
                            }
                        }
                        if !started && !live.lock().unwrap().anim.frames.is_empty() {
                            started = true;
                            log::info!("動畫第一格 {} ms（從送出請求起算）", t0.elapsed().as_millis());
                            ui.play_live(live.clone());
                        }
                    } else if contains(data, br#""type":"error""#) || contains(data, br#""type":"response.failed""#) {
                        failed = Some(String::from_utf8_lossy(&data[..data.len().min(300)]).into_owned());
                    }
                }
                skipping = false;
                line.clear();
            }
        }
    })();
    drop(conn);
    // 收完：用完整 JSON 重新解析一次（loops 等欄位與邊收邊解析的結果對齊），存起來給重播
    let full = parse_json(&text);
    let mut l = live.lock().unwrap();
    if let Ok(a) = full {
        l.anim = a;
        if let Ok(mut last) = LAST.lock() {
            last.clear();
            last.push_str(&text);
        }
    }
    l.done = true;
    let summary = Summary {
        title: l.anim.title.clone(),
        frames: l.anim.frames.len(),
        prims: l.anim.frames.iter().map(Vec::len).sum(),
        seconds: l.anim.duration_ms().min(crate::ui::ANIM_MAX_MS) / 1000,
    };
    drop(l);
    result?;
    if summary.frames == 0 {
        bail!("回應沒有任何一格{}", failed.map(|f| format!("：{f}")).unwrap_or_default());
    }
    if !started {
        ui.play_live(live);
    }
    Ok(summary)
}

/// 上一段動畫的 JSON（1 到 3 KB），主人說沒看到時直接重播，不用再等模型
static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// 重播上一段；開機後還沒畫過就回傳 None
pub fn last() -> Option<Anim> {
    let s = LAST.lock().ok()?;
    if s.is_empty() {
        return None;
    }
    parse_json(&s).ok()
}

/// 解析模型輸出的動畫 JSON（指令介面 anim.play 也用這個，可以重播存下來的動畫）
pub fn parse_json(text: &str) -> Result<Anim> {
    Anim::parse(serde_json::from_str(text)?)
}
