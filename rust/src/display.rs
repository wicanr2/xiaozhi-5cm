//! SSD1306 128x64 單色 OLED（I2C 位址 0x3C，與 ES8311 共用匯流排）。
//! 初始化序列照 ESP-IDF 的 esp_lcd_panel_ssd1306.c，再加上 xmini-c3-v3 的 X、Y 鏡像（A1、C8）。

use anyhow::{bail, Result};
use embedded_graphics::{pixelcolor::BinaryColor, prelude::*};
use esp_idf_svc::sys;

pub const WIDTH: usize = 128;
pub const HEIGHT: usize = 64;

/// 最後一次送上螢幕的畫面（頁面排列，同 Display::fb），給指令介面 screen.dump 截圖
pub static SNAPSHOT: std::sync::Mutex<[u8; WIDTH * HEIGHT / 8]> = std::sync::Mutex::new([0; WIDTH * HEIGHT / 8]);

pub struct Display {
    dev: sys::i2c_master_dev_handle_t,
    /// 頁面排列：第 page 頁、第 x 欄是一個 byte，bit n 對應 y = page*8+n，1 = 點亮
    /// 放在 heap：Display 會整個移進畫面執行緒，避免在 stack 上複製 1 KB
    fb: Box<[u8; WIDTH * HEIGHT / 8]>,
}

// SAFETY: i2c_master 驅動在匯流排層級加鎖，handle 可跨執行緒使用
unsafe impl Send for Display {}

impl Display {
    pub fn new(contrast: u8) -> Result<Self> {
        // SAFETY: 匯流排由 xz_audio_init 建立，之後一直存在
        let bus = unsafe { sys::xz_audio_i2c_bus() } as sys::i2c_master_bus_handle_t;
        if bus.is_null() {
            bail!("I2C 匯流排尚未初始化（先呼叫 audio::init）");
        }
        let cfg = sys::i2c_device_config_t {
            dev_addr_length: sys::i2c_addr_bit_len_t_I2C_ADDR_BIT_LEN_7,
            device_address: 0x3C,
            scl_speed_hz: 400_000,
            ..Default::default()
        };
        let mut dev: sys::i2c_master_dev_handle_t = core::ptr::null_mut();
        // SAFETY: cfg 與 dev 都是有效指標
        let err = unsafe { sys::i2c_master_bus_add_device(bus, &cfg, &mut dev) };
        if err != 0 {
            bail!("SSD1306 加入 I2C 失敗：{err}");
        }
        let mut d = Self { dev, fb: Box::new([0; WIDTH * HEIGHT / 8]) };
        d.command(&[0xA8, (HEIGHT - 1) as u8])?; // multiplex
        d.command(&[0xDA, 0x12])?; // COM pins（64 行）
        d.command(&[0xAE])?; // 關顯示
        d.command(&[0x20, 0x00])?; // 水平定址
        d.command(&[0x8D, 0x14])?; // 開 charge pump
        d.command(&[0xA1])?; // X 鏡像
        d.command(&[0xC8])?; // Y 鏡像
        d.command(&[0x81, contrast])?;
        d.flush()?;
        d.command(&[0xAF])?; // 開顯示
        Ok(d)
    }

    fn command(&mut self, bytes: &[u8]) -> Result<()> {
        let mut buf = [0u8; 8];
        buf[0] = 0x00; // 控制位元組：指令
        buf[1..=bytes.len()].copy_from_slice(bytes);
        self.write(&buf[..=bytes.len()])
    }

    fn write(&mut self, data: &[u8]) -> Result<()> {
        // SAFETY: data 在呼叫期間有效
        let err = unsafe { sys::i2c_master_transmit(self.dev, data.as_ptr(), data.len(), 100) };
        if err != 0 {
            bail!("SSD1306 I2C 寫入失敗：{err}");
        }
        Ok(())
    }

    pub fn clear(&mut self) {
        self.fb.fill(0);
    }

    /// 送出整張畫面（1 KB），同時留一份給指令介面截圖
    pub fn flush(&mut self) -> Result<()> {
        if let Ok(mut snap) = SNAPSHOT.lock() {
            snap.copy_from_slice(&self.fb[..]);
        }
        self.command(&[0x21, 0, (WIDTH - 1) as u8])?;
        self.command(&[0x22, 0, (HEIGHT / 8 - 1) as u8])?;
        let mut buf = [0u8; 1 + 128];
        buf[0] = 0x40; // 控制位元組：資料
        for page in 0..HEIGHT / 8 {
            buf[1..].copy_from_slice(&self.fb[page * WIDTH..(page + 1) * WIDTH]);
            self.write(&buf)?;
        }
        Ok(())
    }

    fn set(&mut self, x: usize, y: usize, on: bool) {
        if x >= WIDTH || y >= HEIGHT {
            return;
        }
        let i = (y / 8) * WIDTH + x;
        if on {
            self.fb[i] |= 1 << (y % 8);
        } else {
            self.fb[i] &= !(1 << (y % 8));
        }
    }

    /// 畫逐列打包的 1-bit 點陣（MSB 在左，1 = 點亮），由 tools/scripts/make_oled_image.py --raw 產生
    pub fn draw_raw(&mut self, x0: usize, y0: usize, w: usize, h: usize, raw: &[u8]) {
        let stride = w.div_ceil(8);
        if raw.len() < stride * h {
            return;
        }
        for y in 0..h {
            for x in 0..w {
                let on = raw[y * stride + x / 8] & (0x80 >> (x % 8)) != 0;
                self.set(x0 + x, y0 + y, on);
            }
        }
    }
}

impl Display {
    /// 只點亮 1 的點（不清掉背景），scale 倍放大。raw 逐列打包、每列 stride bytes、MSB 在左
    pub fn blit(&mut self, x0: i32, y0: i32, w: usize, h: usize, stride: usize, raw: &[u8], scale: i32) {
        if raw.len() < stride * h {
            return;
        }
        for y in 0..h {
            for x in 0..w {
                if raw[y * stride + x / 8] & (0x80 >> (x % 8)) == 0 {
                    continue;
                }
                for dy in 0..scale {
                    for dx in 0..scale {
                        let (px, py) = (x0 + x as i32 * scale + dx, y0 + y as i32 * scale + dy);
                        if px >= 0 && py >= 0 {
                            self.set(px as usize, py as usize, true);
                        }
                    }
                }
            }
        }
    }
}

impl OriginDimensions for Display {
    fn size(&self) -> Size {
        Size::new(WIDTH as u32, HEIGHT as u32)
    }
}

impl DrawTarget for Display {
    type Color = BinaryColor;
    type Error = core::convert::Infallible;

    fn draw_iter<I: IntoIterator<Item = Pixel<Self::Color>>>(&mut self, pixels: I) -> Result<(), Self::Error> {
        for Pixel(p, c) in pixels {
            if p.x >= 0 && p.y >= 0 {
                self.set(p.x as usize, p.y as usize, c.is_on());
            }
        }
        Ok(())
    }
}
