//! 喚醒詞「你好亮亮」：components/xz_kws（TFLite Micro audio frontend + TFLite Micro）。
//! 模型由 tools/kws/train 訓練，放 assets/private/kws/model/，build.sh 複製進 OUT_DIR；沒有模型就停用。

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

pub struct Kws {
    threshold: u8,
    hits: usize,
    warmup: u32,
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
        Ok(Some(Self { threshold, hits: 0, warmup: WARMUP_FEEDS }))
    }

    /// 餵 16 kHz PCM，偵測到喚醒詞回傳 Some(最後一次機率)
    pub fn feed(&mut self, pcm16k: &[i16]) -> Option<u8> {
        // SAFETY: pcm16k 為有效切片
        let p = unsafe { sys::xz_kws_feed(pcm16k.as_ptr(), pcm16k.len() as i32) };
        if self.warmup > 0 {
            self.warmup -= 1;
            return None;
        }
        if p < 0 {
            return None;
        }
        let p = p as u8;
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
        self.warmup = WARMUP_FEEDS;
        // SAFETY: 同上
        let err = unsafe { sys::xz_kws_resume() };
        if err != 0 {
            log::warn!("喚醒詞恢復失敗：{err}");
        }
    }
}
