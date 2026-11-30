//! 常駐播放執行緒：喚醒提示音與對話語音都由它寫進 I2S。
//!
//! 不在每次對話時建立播放執行緒：Rust std 在 ESP-IDF 上每建立再結束一條執行緒，
//! 約有 180 到 220 bytes 不會釋放（見 docs/05「記憶體洩漏」），長時間使用會累積。
//! 播放執行緒不呼叫 WebSocket send，避免跟回呼持有的鎖互等。

use std::sync::{atomic::Ordering::Relaxed, mpsc::Receiver, Arc};

use anyhow::Result;
use log::warn;

use crate::{
    audio, g711, now_ms,
    realtime::{AudioChunk, AudioRx},
    Shared,
};

pub enum Job {
    /// 本機提示音（24 kHz 16-bit little-endian PCM）
    Clip(&'static [u8]),
    /// 一次對話的下行語音，連線關閉時 channel 跟著關閉
    Stream(AudioRx),
}

pub fn spawn(jobs: Receiver<Job>, shared: Arc<Shared>) -> Result<()> {
    std::thread::Builder::new().name("player".into()).stack_size(3072).spawn(move || {
        let mut up = g711::Upsampler::new();
        let mut pcm = Vec::with_capacity(480 * 3);
        for job in jobs {
            match job {
                Job::Clip(clip) => audio::play_clip(clip),
                Job::Stream(rx) => {
                    while let Some(chunk) = rx.recv() {
                        let res = match &chunk {
                            AudioChunk::Pcm24(samples) => audio::write(samples),
                            AudioChunk::Ulaw(ulaw) => {
                                up.process(ulaw, &mut pcm);
                                audio::write(&pcm)
                            }
                        };
                        if let Err(e) = res {
                            warn!("{e}");
                        }
                        shared.last_play_ms.store(now_ms(), Relaxed);
                    }
                    // SAFETY: 查詢目前 task 的 stack 剩餘最小值（bytes）
                    log::info!("[stack] 播放執行緒剩餘最少 {} bytes", unsafe {
                        esp_idf_svc::sys::uxTaskGetStackHighWaterMark(core::ptr::null_mut())
                    });
                }
            }
        }
    })?;
    Ok(())
}
