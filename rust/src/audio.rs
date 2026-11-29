//! ES8311 + I2S（透過 components/xz_audio 的 C shim，底層是 Espressif esp_codec_dev）。
//! codec 收放都跑 24 kHz 單聲道 16-bit（同 xmini-c3-v3 的 C++ 設定）。

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering::Relaxed};

use anyhow::{bail, Result};
use esp_idf_svc::sys;

pub const CODEC_RATE: i32 = 24000;
/// 60 ms 的 24 kHz 樣本數
pub const FRAME_SAMPLES: usize = 1440;

pub fn init(volume: i32, input_gain_db: f32) -> Result<()> {
    // SAFETY: 只在開機時呼叫一次，C shim 內部持有所有 handle
    let err = unsafe { sys::xz_audio_init(CODEC_RATE, volume, input_gain_db) };
    if err != 0 {
        bail!("ES8311 初始化失敗：{err}");
    }
    Ok(())
}

/// 阻塞讀滿 buf（麥克風）
pub fn read(buf: &mut [i16]) -> Result<()> {
    // SAFETY: buf 是有效的可寫切片，長度以樣本數傳入
    let err = unsafe { sys::xz_audio_read(buf.as_mut_ptr(), buf.len() as i32) };
    if err != 0 {
        bail!("麥克風讀取失敗：{err}");
    }
    Ok(())
}

/// 插話後到下一段回覆開始前，丟掉所有要播的聲音（舊回覆剩下的語音、清唱、音樂盒）
pub static MUTE_OUTPUT: AtomicBool = AtomicBool::new(false);
/// 上次讀取後送進喇叭的最大均方值（f32 位元；正數的位元大小順序與數值相同，可用 fetch_max）
static REF_MS: AtomicU32 = AtomicU32::new(0);

/// 插話偵測用：讀出並歸零
pub fn take_ref_energy() -> f32 {
    f32::from_bits(REF_MS.swap(0, Relaxed))
}

fn note_energy(buf: &[i16], gain_q8: i32) {
    if buf.is_empty() {
        return;
    }
    let sum: i64 = buf.iter().map(|&x| x as i64 * x as i64).sum();
    let g = gain_q8 as f32 / 256.0;
    let ms = sum as f32 / buf.len() as f32 * g * g;
    REF_MS.fetch_max(ms.to_bits(), Relaxed);
}

/// 音量 100 以上的數位加強倍數（Q8，256 = 1 倍）
static BOOST_Q8: AtomicI32 = AtomicI32::new(256);
/// 軟限幅從這裡開始壓縮（約 -4.3 dBFS），之後漸近滿刻度，不會硬削波
const KNEE: i32 = 20_000;

fn soft_clip(y: i32) -> i16 {
    let a = y.abs();
    let out = if a <= KNEE {
        a
    } else {
        let (e, r) = (a - KNEE, 32_767 - KNEE);
        KNEE + e * r / (e + r)
    };
    (out.min(32_767) * y.signum()) as i16
}

fn write_raw(buf: &[i16]) -> Result<()> {
    // SAFETY: buf 是有效切片，C 端只讀
    let err = unsafe { sys::xz_audio_write(buf.as_ptr(), buf.len() as i32) };
    if err != 0 {
        bail!("播放失敗：{err}");
    }
    Ok(())
}

/// 阻塞寫完 buf（喇叭）。音量超過 100 時先數位放大再軟限幅
pub fn write(buf: &[i16]) -> Result<()> {
    if MUTE_OUTPUT.load(Relaxed) {
        return Ok(());
    }
    let g = BOOST_Q8.load(Relaxed);
    note_energy(buf, g);
    if g == 256 {
        return write_raw(buf);
    }
    let mut tmp = [0i16; 240];
    for chunk in buf.chunks(tmp.len()) {
        for (o, &x) in tmp.iter_mut().zip(chunk) {
            *o = soft_clip((x as i32 * g) >> 8);
        }
        write_raw(&tmp[..chunk.len()])?;
    }
    Ok(())
}

/// 音量 0 到 120：0 到 100 由 codec（esp_codec_dev，超過 100 會被截掉）調整；
/// 100 以上改成數位放大，每 10 加 3 dB（110 約 +3 dB、120 約 +6 dB），加上軟限幅避免硬削波
pub const MAX_VOLUME: i32 = 120;

pub fn set_volume(volume: i32) -> i32 {
    let v = volume.clamp(0, MAX_VOLUME);
    // SAFETY: init 之後呼叫
    unsafe { sys::xz_audio_set_volume(v.min(100)) };
    let db = (v - 100).max(0) as f32 * 0.3;
    BOOST_Q8.store((256.0 * 10f32.powf(db / 20.0)) as i32, Relaxed);
    v
}

/// 功放開關：只在說話時打開，安靜時關掉以消除底噪
pub fn enable_pa(on: bool) {
    // SAFETY: init 之後呼叫
    unsafe { sys::xz_audio_enable_pa(on) };
}

/// 播放本機提示音（24 kHz 16-bit little-endian raw PCM），每次轉 60 ms，不一次配置整段
pub fn play_clip(pcm_le: &[u8]) {
    enable_pa(true);
    let mut buf = Vec::with_capacity(FRAME_SAMPLES);
    for part in pcm_le.chunks(FRAME_SAMPLES * 2) {
        buf.clear();
        buf.extend(part.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
        if write(&buf).is_err() {
            break;
        }
    }
    enable_pa(false);
}
