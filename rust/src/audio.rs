//! ES8311 + I2S（透過 components/xz_audio 的 C shim，底層是 Espressif esp_codec_dev）。
//! codec 收放都跑 24 kHz 單聲道 16-bit（同 xmini-c3-v3 的 C++ 設定）。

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

/// 阻塞寫完 buf（喇叭）
pub fn write(buf: &[i16]) -> Result<()> {
    // SAFETY: buf 是有效切片，C 端只讀
    let err = unsafe { sys::xz_audio_write(buf.as_ptr(), buf.len() as i32) };
    if err != 0 {
        bail!("播放失敗：{err}");
    }
    Ok(())
}

/// 音量上限：ES8311 加 5 V 功放開到 95 以上容易削波破音
pub const MAX_VOLUME: i32 = 90;

pub fn set_volume(volume: i32) -> i32 {
    let v = volume.clamp(0, MAX_VOLUME);
    // SAFETY: init 之後呼叫
    unsafe { sys::xz_audio_set_volume(v) };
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
