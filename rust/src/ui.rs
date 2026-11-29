//! 畫面：待機時是全家福相框，對話時左邊全家福、右邊小動畫與中文狀態。
//!
//! 畫面由獨立執行緒繪製：其他執行緒用 `Ui::show` 切換畫面，聆聽與說話時每 ANIM_MS 換一張動畫。
//! 中文字形與動畫由 tools/scripts/make_oled_ui.py 在建置時產生，只收錄本檔字串裡出現的字。

use std::{
    sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender},
    time::Duration,
};

use anyhow::Result;
use log::warn;

use crate::display::Display;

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
        }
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

#[derive(Clone)]
pub struct Ui {
    tx: Sender<Screen>,
}

impl Ui {
    /// 沒有螢幕時也回傳 Ui，show 直接略過
    pub fn spawn(display: Option<Display>) -> Result<Self> {
        let (tx, rx) = channel();
        if let Some(d) = display {
            std::thread::Builder::new().name("ui".into()).stack_size(3072).spawn(move || run(d, rx))?;
        }
        Ok(Self { tx })
    }

    pub fn show(&self, screen: Screen) {
        let _ = self.tx.send(screen);
    }
}

fn run(mut d: Display, rx: Receiver<Screen>) {
    let mut screen = Screen::Hello;
    let mut frame = 0usize;
    let mut dirty = true;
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
        let wait = if screen.anim().is_some() { Duration::from_millis(ANIM_MS) } else { Duration::from_secs(3600) };
        match rx.recv_timeout(wait) {
            Ok(s) if s != screen => {
                screen = s;
                frame = 0;
                dirty = true;
            }
            Ok(_) => {}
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

/// 在 x0 起、寬 w 的範圍內置中畫一行字，scale 倍放大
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
