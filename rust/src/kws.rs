//! 喚醒詞「你好亮亮」：components/xz_kws（TFLite Micro audio frontend + TFLite Micro）。
//! 模型由 tools/kws/train 訓練，放 rust/assets/kws/，build.sh 複製進 OUT_DIR；沒有模型就停用。

use anyhow::{bail, Result};
use esp_idf_svc::sys;
use log::info;

static MODEL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/kws.tflite"));
const WINDOW_FRAMES: i32 = 120;
const STRIDE_FRAMES: i32 = 10;
/// 實測用 23,480 bytes（nihao_liangliang.tflite），留一點餘裕
const ARENA_BYTES: usize = 28 * 1024;
/// 連續幾次推論超過門檻才喚醒
const CONSECUTIVE: usize = 3;
/// 初始化或恢復後，前幾次餵資料（每次 60 ms）不判定：frontend 的降噪與 PCAN 從零狀態開始，
/// 約需數秒收斂，期間特徵與訓練時不同，實測開機後 2 秒內會誤觸發
const WARMUP_FEEDS: u32 = 50;

/// 「像不像說話」檢查：最近 1.3 秒內要有一段連續 150 ms 以上、比底噪高 4 dB 的有聲段，喚醒才算數。
/// 鍵盤敲擊每一下只有 20 到 40 ms，說「你好亮亮」每個字都有 150 ms 以上的連續有聲段。
/// 第二版模型本身已不受敲擊聲影響，這裡是保險。條件放寬是為了遠距離說話：
/// 原本 10 dB／200 ms 在訊噪比 6 dB 時，模型已認出的 62 段只剩 3 段能喚醒；
/// 4 dB／150 ms 時 62/62，對第一版模型的大聲打字仍從每小時 456 次降到 12 次（tools/kws/train/noise_probe.py，docs/06）。
const GATE_HOP: usize = 160; // 10 ms
const GATE_WIN: usize = 130; // 1.3 秒
const GATE_RUN_MIN: u16 = 15; // 150 ms
/// 比底噪高 4 dB（功率 2.51 倍）算有聲
const GATE_RATIO: f32 = 2.512;
/// 底噪下降立即跟上，上升每幀最多 0.02 dB（每秒 2 dB）
const GATE_FLOOR_UP: f32 = 1.004_616;
/// 絕對下限 -60 dBFS（int16 單位的均方值）
const GATE_ABS_MIN: f32 = 1073.7;

struct SpeechGate {
    floor: f32,
    run: u16,
    ring: [u16; GATE_WIN],
    pos: usize,
    started: bool,
}

impl SpeechGate {
    const fn new() -> Self {
        Self { floor: 0.0, run: 0, ring: [0; GATE_WIN], pos: 0, started: false }
    }

    fn push(&mut self, pcm16k: &[i16]) {
        for fr in pcm16k.chunks_exact(GATE_HOP) {
            let sum: i64 = fr.iter().map(|&x| x as i64 * x as i64).sum();
            let ms = sum as f32 / GATE_HOP as f32;
            if !self.started {
                self.floor = ms;
                self.started = true;
            }
            self.floor = if ms < self.floor { ms } else { self.floor * GATE_FLOOR_UP }.max(1.0);
            let voiced = ms > self.floor * GATE_RATIO && ms > GATE_ABS_MIN;
            self.run = if voiced { self.run.saturating_add(1) } else { 0 };
            self.ring[self.pos] = self.run;
            self.pos = (self.pos + 1) % GATE_WIN;
        }
    }

    fn ok(&self) -> bool {
        self.ring.iter().copied().max().unwrap_or(0) >= GATE_RUN_MIN
    }
}

pub struct Kws {
    threshold: u8,
    hits: usize,
    warmup: u32,
    gate: SpeechGate,
    /// 模型分數過門檻、但被「像不像說話」檢查擋下的次數（log 用）
    gated: u32,
}

impl Kws {
    pub fn new(threshold: u8) -> Result<Option<Self>> {
        if MODEL.is_empty() {
            info!("沒有喚醒詞模型，停用喚醒詞");
            return Ok(None);
        }
        // SAFETY: MODEL 為 'static，C 端只讀並保存指標
        let err = unsafe { sys::xz_kws_init(MODEL.as_ptr(), MODEL.len(), ARENA_BYTES, WINDOW_FRAMES, STRIDE_FRAMES) };
        if err != 0 {
            bail!("喚醒詞初始化失敗：{err}");
        }
        info!("喚醒詞就緒，模型 {} bytes，arena 用 {} bytes，門檻 {threshold}", MODEL.len(), unsafe { sys::xz_kws_arena_used() });
        Ok(Some(Self { threshold, hits: 0, warmup: WARMUP_FEEDS, gate: SpeechGate::new(), gated: 0 }))
    }

    /// 餵 16 kHz PCM，偵測到喚醒詞回傳 Some(最後一次機率)
    pub fn feed(&mut self, pcm16k: &[i16]) -> Option<u8> {
        // SAFETY: pcm16k 為有效切片
        let p = unsafe { sys::xz_kws_feed(pcm16k.as_ptr(), pcm16k.len() as i32) };
        self.gate.push(pcm16k);
        if self.warmup > 0 {
            self.warmup -= 1;
            return None;
        }
        if p < 0 {
            return None;
        }
        let p = p as u8;
        if p >= self.threshold && !self.gate.ok() {
            // 分數夠高但沒有連續的有聲段：多半是敲擊聲，不算
            self.hits = 0;
            self.gated += 1;
            if self.gated % 20 == 1 {
                info!("喚醒詞分數 {p} 過門檻，但沒有連續 150 ms 的有聲段，略過（累計 {} 次）", self.gated);
            }
            return None;
        }
        if p >= self.threshold {
            self.hits += 1;
            if self.hits >= CONSECUTIVE {
                self.hits = 0;
                return Some(p);
            }
        } else {
            self.hits = 0;
        }
        None
    }

    /// 對話開始：釋放 tensor arena 給對話用
    pub fn suspend(&mut self) {
        // SAFETY: 與 feed 在同一條執行緒呼叫
        unsafe { sys::xz_kws_suspend() };
    }

    /// 回到待機：重新配置 arena
    pub fn resume(&mut self) {
        self.hits = 0;
        self.gate = SpeechGate::new();
        self.warmup = WARMUP_FEEDS;
        // SAFETY: 同上
        let err = unsafe { sys::xz_kws_resume() };
        if err != 0 {
            log::warn!("喚醒詞恢復失敗：{err}");
        }
    }
}
