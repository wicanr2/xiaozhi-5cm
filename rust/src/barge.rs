//! 插話偵測：亮亮說話時，主人開口就停下來聽。
//!
//! 板子沒有回音消除，而且喇叭離麥克風只有幾公分：音量 110 時回音傳到麥克風約 87 到 89 dB
//! （滿刻度約 90），幾乎塞滿，人聲疊不上去（實測，docs/05「打斷說話」）。所以只在喇叭安靜的空檔聽：
//! 最近 180 ms 都沒送聲音進喇叭（句子與句子之間），麥克風比底噪高 QUIET_TRIG_DB、連續 RUN 格，
//! 就算插話。主人持續說話一兩秒，通常會碰到一個句間空檔。

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use log::info;

/// 比底噪高幾 dB 算有人說話
const QUIET_TRIG_DB: f32 = 15.0;
/// 至少這麼大聲（dB；int16 滿刻度均方約 90）
const ABS_MIN_DB: f32 = 47.0;
/// 連續幾格安靜格（每格 60 ms）都有聲才算
/// 3 格（180 ms）：2 格時曾被房間裡短促的聲音觸發，敲擊聲每下只有 20 到 40 ms
const RUN: u8 = 3;
/// 喇叭能量低於這個值（約 -50 dBFS）當作沒在出聲
const REF_QUIET_DB: f32 = 40.0;
/// 印出量測值（調門檻用）
const LOG_QUIET: bool = true;

/// 對話中的麥克風底噪（dB）跨對話保留，初值取實測的 32 到 35 dB
static NOISE_BITS: AtomicU32 = AtomicU32::new(0x420C_0000); // 35.0

fn db(ms: f32) -> f32 {
    10.0 * (ms + 1.0).log10()
}

pub struct Detector {
    hist: [f32; 3],
    pos: usize,
    run: u8,
    noise: f32,
}

impl Detector {
    pub fn new() -> Self {
        Self { hist: [0.0; 3], pos: 0, run: 0, noise: f32::from_bits(NOISE_BITS.load(Relaxed)) }
    }

    /// 每次進入說話狀態時呼叫：喇叭剛開始出聲，先當作最近都有聲音
    pub fn start(&mut self) {
        self.hist = [90.0; 3];
        self.run = 0;
    }

    /// mic：這 60 ms 的麥克風樣本；ref_ms：這段時間送進喇叭的最大均方值。回傳 true 表示插話
    pub fn feed(&mut self, mic: &[i16], ref_ms: f32) -> bool {
        let sum: i64 = mic.iter().map(|&x| x as i64 * x as i64).sum();
        let m_db = db(sum as f32 / mic.len().max(1) as f32);
        self.hist[self.pos] = db(ref_ms);
        self.pos = (self.pos + 1) % self.hist.len();
        // 回音尾巴與 DMA 延遲：最近 180 ms 喇叭都沒出聲才算空檔（實測 180 ms 後麥克風只剩 38 到 39 dB，底噪 31 到 33）
        let r_db = self.hist.iter().copied().fold(0.0f32, f32::max);
        if r_db >= REF_QUIET_DB {
            self.run = 0;
            return false;
        }
        // 底噪：下降立即跟上，上升每格 0.1 dB
        self.noise = if m_db < self.noise { m_db } else { self.noise + 0.1 };
        NOISE_BITS.store(self.noise.to_bits(), Relaxed);
        let hit = m_db > self.noise + QUIET_TRIG_DB && m_db > ABS_MIN_DB;
        self.run = if hit { self.run + 1 } else { 0 };
        if LOG_QUIET && m_db > self.noise + 6.0 {
            info!("[barge] 空檔 mic {m_db:.0} dB，底噪 {:.0}", self.noise);
        }
        if self.run >= RUN {
            self.run = 0;
            info!("插話：句間空檔 mic {m_db:.0} dB，底噪 {:.0} dB", self.noise);
            return true;
        }
        false
    }
}
