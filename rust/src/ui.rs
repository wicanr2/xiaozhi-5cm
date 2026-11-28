//! 畫面：待機時是全家福相框，對話時顯示狀態。

use embedded_graphics::{
    mono_font::{ascii::FONT_6X10, MonoTextStyle},
    pixelcolor::BinaryColor,
    prelude::*,
    text::Text,
};
use log::warn;

use crate::display::Display;

/// 太陽圖示 32x32 與全家福 64x64（build.sh 產生；全家福沒有時是空的）
static SUN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sun.raw"));
static FAMILY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/family.raw"));

pub enum Screen<'a> {
    /// 左邊全家福，右邊名字與一行狀態
    Frame(&'a str),
    /// 太陽圖示加一行狀態
    Sun(&'a str),
}

pub fn draw(d: &mut Option<Display>, screen: Screen) {
    let Some(d) = d.as_mut() else { return };
    let style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
    d.clear();
    match screen {
        Screen::Frame(status) if FAMILY.len() >= 64 * 64 / 8 => {
            d.draw_raw(0, 0, 64, 64, FAMILY);
            let _ = Text::new("LiangLiang", Point::new(67, 24), style).draw(d);
            let _ = Text::new(status, Point::new(67, 44), style).draw(d);
        }
        Screen::Frame(status) | Screen::Sun(status) => {
            d.draw_raw(48, 6, 32, 32, SUN);
            let x = 64 - (status.len() as i32 * 6) / 2;
            let _ = Text::new(status, Point::new(x.max(0), 58), style).draw(d);
        }
    }
    if let Err(e) = d.flush() {
        warn!("螢幕更新失敗：{e}");
    }
}
