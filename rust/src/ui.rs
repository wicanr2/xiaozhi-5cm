//! 畫面：待機時是全家福相框，對話時左邊全家福、右邊小動畫與中文狀態。
//! 開機連上 Wi-Fi、按下後連線中、出錯時改用整個畫面顯示 AP、訊號、IP 與 MAC（出錯時多一行原因）。
//!
//! 畫面由獨立執行緒繪製：其他執行緒用 `Ui::show` 切換畫面，聆聽與說話時每 ANIM_MS 換一張動畫。
//! 中文字形與動畫由 tools/scripts/make_oled_ui.py 在建置時產生，只收錄本檔字串裡出現的字。
//! `Ui::play` 播放 LLM 編排的全螢幕動畫（anim.rs），播放中收到的畫面切換等播完才顯示。

use std::{
    sync::{
        mpsc::{channel, Receiver, RecvTimeoutError, Sender},
        Mutex,
    },
    time::Duration,
};

use anyhow::Result;
use log::warn;

use embedded_graphics::{
    mono_font::{ascii::FONT_6X10, MonoTextStyle},
    pixelcolor::BinaryColor,
    prelude::*,
    primitives::{Circle, Ellipse, Line, PrimitiveStyle, Rectangle, Triangle},
    text::{Baseline, Text},
};

use crate::{
    anim::{Anim, LiveRef, Prim},
    display::Display,
};

/// 畫面執行緒 stack：播動畫時（embedded-graphics 畫圓、三角形、文字）實測最少剩約 1 KB／3 KB，加到 3.5 KB
/// 收完後完整播放最多這麼久，避免蓋住狀態畫面太久
pub const ANIM_MAX_MS: u32 = 30_000;
/// 邊收邊畫最多等這麼久（模型寫一段約 15 到 30 秒）
const LIVE_MAX_MS: u32 = 60_000;

enum Msg {
    Show(Screen),
    Play(LiveRef),
}

/// 太陽圖示 32x32 與全家福 64x64（build.sh 產生；全家福沒有時是空的）
static SUN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sun.raw"));
static FAMILY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/family.raw"));
/// 12px 字形表：每字 30 bytes（碼位 u32 LE、寬度、保留、12 列 × 2 bytes），依碼位排序
static GLYPHS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/glyphs.raw"));
/// 聆聽（耳朵）、說話（嘴巴）與唱歌（音符）動畫，各 ANIM_FRAMES 張 ANIM_W x ANIM_H
static EAR: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ear.raw"));
static TALK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/talk.raw"));
static NOTE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/note.raw"));

const GLYPH_BYTES: usize = 30;
const GLYPH_H: i32 = 12;
const ANIM_W: usize = 48;
const ANIM_H: usize = 34;
const ANIM_FRAMES: usize = 4;
const ANIM_MS: u64 = 220;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Hello,
    Wifi,
    Standby,
    Connecting,
    Listening,
    Speaking,
    Searching,
    Singing,
    Error,
    /// 開機連上 Wi-Fi 後顯示網路資訊
    NetInfo,
}

impl Screen {
    fn text(self) -> &'static str {
        match self {
            Screen::Hello => "你好",
            Screen::Wifi => "連接 Wi-Fi",
            Screen::Standby => "待機中",
            Screen::Connecting => "連線中",
            Screen::Listening => "聆聽中",
            Screen::Speaking => "說話中",
            Screen::Searching => "查詢中",
            Screen::Singing => "唱歌中",
            Screen::Error => "出錯了",
            Screen::NetInfo => "Wi-Fi 已連上",
        }
    }

    /// 這些畫面至少停這麼久，期間的切換延後顯示（連線中例外），讓人看得完網路資訊與錯誤原因
    fn hold_ms(self) -> Option<u32> {
        match self {
            Screen::NetInfo => Some(5_000),
            Screen::Error => Some(10_000),
            _ => None,
        }
    }

    fn full_info(self) -> bool {
        matches!(self, Screen::NetInfo | Screen::Connecting | Screen::Error)
    }

    /// 指令介面 screen.show 用的名稱
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "hello" => Screen::Hello,
            "wifi" => Screen::Wifi,
            "standby" => Screen::Standby,
            "connecting" => Screen::Connecting,
            "listening" => Screen::Listening,
            "speaking" => Screen::Speaking,
            "searching" => Screen::Searching,
            "singing" => Screen::Singing,
            "error" => Screen::Error,
            "netinfo" => Screen::NetInfo,
            _ => return None,
        })
    }

    fn anim(self) -> Option<&'static [u8]> {
        match self {
            Screen::Listening => Some(EAR),
            Screen::Speaking | Screen::Searching => Some(TALK),
            Screen::Singing => Some(NOTE),
            _ => None,
        }
    }
}

const NAME: &str = "亮亮";

/// 連上的 AP、IP、MAC（開機連上 Wi-Fi 後設定一次）與最近一次對話失敗的原因
static NET: Mutex<Option<(String, String, String)>> = Mutex::new(None);
static ERROR: Mutex<String> = Mutex::new(String::new());

pub fn set_net(ssid: &str, ip: &str, mac: [u8; 6]) {
    let mac = mac.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":");
    *NET.lock().unwrap() = Some((ssid.trim().to_string(), ip.to_string(), mac));
}

/// 出錯畫面的原因：只留可列印的 ASCII（中文字形表只收錄 ui.rs 的字），一行最多 21 字
pub fn set_error(reason: &str) {
    let s: String = reason.chars().filter(|c| c.is_ascii_graphic() || *c == ' ').collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    *ERROR.lock().unwrap() = if s.is_empty() { "see serial log".into() } else { s.chars().take(INFO_COLS).collect() };
}

/// 12px 字形的半形字寬 6 px，一行 21 字
const INFO_COLS: usize = 21;

#[derive(Clone)]
pub struct Ui {
    tx: Sender<Msg>,
}

impl Ui {
    /// 沒有螢幕時也回傳 Ui，show 直接略過
    pub fn spawn(display: Option<Display>) -> Result<Self> {
        let (tx, rx) = channel();
        if let Some(d) = display {
            std::thread::Builder::new().name("ui".into()).stack_size(3584).spawn(move || run(d, rx))?;
        }
        Ok(Self { tx })
    }

    pub fn show(&self, screen: Screen) {
        let _ = self.tx.send(Msg::Show(screen));
    }

    /// 播放全螢幕動畫，播完回到最新的狀態畫面
    pub fn play(&self, anim: Anim) {
        let _ = self.tx.send(Msg::Play(crate::anim::finished(anim)));
    }

    /// 播放還在接收的動畫（anim::generate 收到第一格時呼叫）
    pub fn play_live(&self, live: LiveRef) {
        let _ = self.tx.send(Msg::Play(live));
    }
}

fn run(mut d: Display, rx: Receiver<Msg>) {
    let mut screen = Screen::Hello;
    let mut frame = 0usize;
    let mut dirty = true;
    // 停留中的畫面（hold_ms）到期時間，與期間收到、延後顯示的畫面
    let mut hold_until: Option<u32> = None;
    let mut pending: Option<Screen> = None;
    loop {
        if dirty {
            draw(&mut d, screen, frame);
            dirty = false;
            if screen == Screen::Standby {
                // SAFETY: 查詢目前 task 的 stack 剩餘最小值（bytes）
                log::info!("[stack] 畫面執行緒剩餘最少 {} bytes", unsafe {
                    esp_idf_svc::sys::uxTaskGetStackHighWaterMark(core::ptr::null_mut())
                });
            }
        }
        let wait = if let Some(t) = hold_until {
            Duration::from_millis((t.wrapping_sub(crate::now_ms()) as i32).max(0) as u64)
        } else if screen.anim().is_some() {
            Duration::from_millis(ANIM_MS)
        } else {
            Duration::from_secs(3600)
        };
        match rx.recv_timeout(wait) {
            Ok(Msg::Show(s)) if hold_until.is_some() && s != Screen::Connecting => pending = Some(s),
            Ok(Msg::Show(s)) if s != screen => {
                screen = s;
                frame = 0;
                dirty = true;
                hold_until = s.hold_ms().map(|ms| crate::now_ms().wrapping_add(ms));
                pending = None;
            }
            Ok(Msg::Show(_)) => {}
            Ok(Msg::Play(a)) => {
                hold_until = None;
                if let Some(s) = play(&mut d, a, &rx).or(pending.take()) {
                    screen = s;
                }
                frame = 0;
                dirty = true;
            }
            Err(RecvTimeoutError::Timeout) if hold_until.is_some() => {
                // 到期（或時鐘回繞）：換成停留期間最後收到的畫面
                if (hold_until.unwrap().wrapping_sub(crate::now_ms()) as i32) <= 0 {
                    hold_until = None;
                    if let Some(s) = pending.take() {
                        screen = s;
                        frame = 0;
                        dirty = true;
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                frame = (frame + 1) % ANIM_FRAMES;
                dirty = true;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn draw(d: &mut Display, screen: Screen, frame: usize) {
    d.clear();
    if screen.full_info() && draw_info(d, screen) {
        if let Err(e) = d.flush() {
            warn!("螢幕更新失敗：{e}");
        }
        return;
    }
    let family = FAMILY.len() >= 64 * 64 / 8;
    // 有全家福：左邊 64x64 照片，右邊 64 寬的面板；沒有就整個畫面置中
    let (x0, w) = if family { (64, 64) } else { (0, 128) };
    if family {
        d.draw_raw(0, 0, 64, 64, FAMILY);
    }
    if let Some(anim) = screen.anim() {
        let size = ANIM_W.div_ceil(8) * ANIM_H;
        let f = &anim[(frame * size).min(anim.len())..];
        d.draw_raw(x0 as usize + (w as usize - ANIM_W) / 2, 6, ANIM_W, ANIM_H, f);
        text_center(d, screen.text(), x0, w, 46, 1);
    } else if screen == Screen::Standby && family {
        text_center(d, NAME, x0, w, 10, 2);
        text_center(d, screen.text(), x0, w, 44, 1);
    } else {
        d.draw_raw(x0 as usize + (w as usize - 32) / 2, 6, 32, 32, SUN);
        text_center(d, screen.text(), x0, w, 46, 1);
    }
    if let Err(e) = d.flush() {
        warn!("螢幕更新失敗：{e}");
    }
}

enum Wait {
    Timeout,
    NewAnim(LiveRef),
    Closed,
}

/// 等 ms 毫秒；期間的畫面切換記在 latest，收到新動畫就提早回傳
fn wait(rx: &Receiver<Msg>, ms: u32, latest: &mut Option<Screen>) -> Wait {
    let deadline = crate::now_ms().wrapping_add(ms);
    loop {
        let left = deadline.wrapping_sub(crate::now_ms()) as i32;
        if left <= 0 {
            return Wait::Timeout;
        }
        match rx.recv_timeout(Duration::from_millis(left as u64)) {
            Ok(Msg::Show(s)) => *latest = Some(s),
            Ok(Msg::Play(n)) => return Wait::NewAnim(n),
            Err(RecvTimeoutError::Timeout) => return Wait::Timeout,
            Err(RecvTimeoutError::Disconnected) => return Wait::Closed,
        }
    }
}

/// 畫第 i 格，回傳每格毫秒；還沒有這一格回傳 None
fn draw_frame_at(d: &mut Display, live: &LiveRef, i: usize) -> Option<u32> {
    let l = live.lock().ok()?;
    let f = l.anim.frames.get(i)?;
    draw_anim_frame(d, &l.anim, f);
    Some(l.anim.frame_ms)
}

/// 播放動畫，播完回傳期間收到的最後一個狀態畫面。
/// 還在收（done=false）：一格一格照收到的速度畫，等不到下一格就停在目前這格；
/// 收完：用正常速度從頭播 loops 次（最多 ANIM_MAX_MS）。播放中收到新動畫就改播新的
fn play(d: &mut Display, first: LiveRef, rx: &Receiver<Msg>) -> Option<Screen> {
    let mut latest = None;
    let mut cur = first;
    'anim: loop {
        let t0 = crate::now_ms();
        let mut i = 0usize;
        let mut logged = false;
        // 邊收邊畫
        while !cur.lock().map(|l| l.done).unwrap_or(true) || i < cur.lock().map(|l| l.anim.frames.len()).unwrap_or(0) {
            if cur.lock().map(|l| l.done).unwrap_or(true) && i == 0 {
                break; // 一開始就收完了（重播）：直接正常播放
            }
            if crate::now_ms().wrapping_sub(t0) > LIVE_MAX_MS {
                break;
            }
            let ms = match draw_frame_at(d, &cur, i) {
                Some(ms) => {
                    i += 1;
                    ms
                }
                None => 100,
            };
            match wait(rx, ms, &mut latest) {
                Wait::Timeout => {}
                Wait::NewAnim(n) => {
                    cur = n;
                    continue 'anim;
                }
                Wait::Closed => return latest,
            }
        }
        // 完整播放
        let (n, total) = match cur.lock() {
            Ok(l) => (l.anim.frames.len(), l.anim.duration_ms().min(ANIM_MAX_MS)),
            Err(_) => return latest,
        };
        if n == 0 {
            return latest;
        }
        let t1 = crate::now_ms();
        let mut k = 0usize;
        while crate::now_ms().wrapping_sub(t1) < total {
            let Some(ms) = draw_frame_at(d, &cur, k % n) else { return latest };
            if !logged {
                logged = true;
                // SAFETY: 查詢目前 task 的 stack 剩餘最小值（bytes）
                log::info!("動畫 {n} 格，邊收邊畫 {i} 格，完整播放 {total} ms，[stack] 畫面執行緒剩餘最少 {} bytes", unsafe {
                    esp_idf_svc::sys::uxTaskGetStackHighWaterMark(core::ptr::null_mut())
                });
            }
            k += 1;
            match wait(rx, ms, &mut latest) {
                Wait::Timeout => {}
                Wait::NewAnim(nw) => {
                    cur = nw;
                    continue 'anim;
                }
                Wait::Closed => return latest,
            }
        }
        return latest;
    }
}

fn draw_anim_frame(d: &mut Display, a: &Anim, prims: &[Prim]) {
    d.clear();
    let on = BinaryColor::On;
    let stroke = PrimitiveStyle::with_stroke(on, 1);
    let fill = PrimitiveStyle::with_fill(on);
    let st = |f: bool| if f { fill } else { stroke };
    let pt = |x: i16, y: i16| Point::new(x as i32, y as i32);
    let sz = |w: i16, h: i16| Size::new(w.max(0) as u32, h.max(0) as u32);
    for p in prims {
        let _ = match *p {
            Prim::Line([x1, y1, x2, y2]) => Line::new(pt(x1, y1), pt(x2, y2)).into_styled(stroke).draw(d),
            Prim::Rect([x, y, w, h], f) => Rectangle::new(pt(x, y), sz(w, h)).into_styled(st(f)).draw(d),
            Prim::Circle([cx, cy, r], f) => {
                let r = r.clamp(0, 128);
                Circle::new(pt(cx - r, cy - r), (2 * r + 1) as u32).into_styled(st(f)).draw(d)
            }
            Prim::Ellipse([cx, cy, rx, ry], f) => {
                let (rx, ry) = (rx.clamp(0, 128), ry.clamp(0, 128));
                Ellipse::new(pt(cx - rx, cy - ry), sz(2 * rx + 1, 2 * ry + 1)).into_styled(st(f)).draw(d)
            }
            Prim::Tri([x1, y1, x2, y2, x3, y3], f) => {
                Triangle::new(pt(x1, y1), pt(x2, y2), pt(x3, y3)).into_styled(st(f)).draw(d)
            }
            Prim::Pixel([x, y]) => Pixel(pt(x, y), on).draw(d),
            Prim::Text(i, [x, y]) => {
                let s = a.texts.get(i as usize).map(String::as_str).unwrap_or("");
                Text::with_baseline(s, pt(x, y), MonoTextStyle::new(&FONT_6X10, on), Baseline::Top).draw(d).map(|_| ())
            }
        };
    }
    if let Err(e) = d.flush() {
        warn!("螢幕更新失敗：{e}");
    }
}

/// 整個畫面：第一行狀態與訊號，接著（出錯時的原因）、AP、IP、MAC。還沒連上 Wi-Fi 就回傳 false
fn draw_info(d: &mut Display, screen: Screen) -> bool {
    let Some((ssid, ip, mac)) = NET.lock().unwrap().clone() else { return false };
    text_center(d, screen.text(), 0, 0, 0, 1);
    let rssi = format!("{}dBm", crate::tools::wifi_rssi());
    let rw: i32 = rssi.chars().filter_map(glyph).map(|(w, _)| w as i32).sum();
    text_center(d, &rssi, 128 - rw, 0, 0, 1);
    let mut lines = Vec::with_capacity(4);
    if screen == Screen::Error {
        lines.push(ERROR.lock().unwrap().clone());
    }
    lines.push(format!("AP {ssid}"));
    lines.push(format!("IP {ip}"));
    lines.push(format!("MAC {mac}"));
    // 四行時每行 13 px（52 + 12 = 64），三行時拉開一點
    let step = if lines.len() > 3 { 13 } else { 16 };
    for (i, l) in lines.iter().enumerate() {
        let l: String = l.chars().take(INFO_COLS).collect();
        text_center(d, &l, 0, 0, 13 + 4 * (lines.len() <= 3) as i32 + step * i as i32, 1);
    }
    true
}

/// 在 x0 起、寬 w 的範圍內置中畫一行字，scale 倍放大（w = 0 時從 x0 靠左）
fn text_center(d: &mut Display, s: &str, x0: i32, w: i32, y: i32, scale: i32) {
    let width: i32 = s.chars().filter_map(glyph).map(|(gw, _)| gw as i32 * scale).sum();
    let mut x = x0 + (w - width).max(0) / 2;
    for c in s.chars() {
        let Some((gw, bits)) = glyph(c) else { continue };
        d.blit(x, y, gw as usize, GLYPH_H as usize, 2, bits, scale);
        x += gw as i32 * scale;
    }
}

/// 查字形：回傳寬度與 12 列點陣；字形表沒收錄就略過
fn glyph(c: char) -> Option<(u8, &'static [u8])> {
    let n = GLYPHS.len() / GLYPH_BYTES;
    let cp = |i: usize| u32::from_le_bytes(GLYPHS[i * GLYPH_BYTES..i * GLYPH_BYTES + 4].try_into().unwrap());
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        match cp(mid).cmp(&(c as u32)) {
            core::cmp::Ordering::Less => lo = mid + 1,
            core::cmp::Ordering::Greater => hi = mid,
            core::cmp::Ordering::Equal => {
                let g = &GLYPHS[mid * GLYPH_BYTES..(mid + 1) * GLYPH_BYTES];
                return Some((g[4], &g[6..]));
            }
        }
    }
    None
}
