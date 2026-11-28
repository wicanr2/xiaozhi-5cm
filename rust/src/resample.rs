//! 24 kHz → 16 kHz（給喚醒詞偵測與錄音模式）：補零升到 48 kHz、36 階 FIR 低通、每 3 點取 1。
//! 係數用 scipy firwin(36, 7000, fs=48000, kaiser 6.0) × 2 算出，轉 Q15。通帶到 4 kHz 平坦，7 kHz -6 dB。

const FIR: [i32; 36] = [
    -6, 24, 82, 93, -43, -299, -431, -131, 607, 1235, 914, -698, -2723, -3207, -349, 5930, 13364, 18407,
    18407, 13364, 5930, -349, -3207, -2723, -698, 914, 1235, 607, -131, -431, -299, -43, 93, 82, 24, -6,
];
/// 48 kHz 域上 FIR 長度 36，對應 24 kHz 輸入需要保留的歷史樣本數
const HIST: usize = FIR.len() / 2;

pub struct Resampler24to16 {
    buf: Vec<i16>,
    /// 下一個輸出在 48 kHz 域的位置（相對 buf 起點 × 2）
    pos: usize,
}

impl Resampler24to16 {
    pub fn new() -> Self {
        Self { buf: vec![0; HIST], pos: HIST * 2 }
    }

    pub fn process(&mut self, input: &[i16], out: &mut Vec<i16>) {
        out.clear();
        self.buf.extend_from_slice(input);
        let n48 = self.buf.len() * 2;
        while self.pos < n48 {
            // y = Σ h[j]·x48[pos - j]，x48 只有偶數位置有值（= x24[(pos - j)/2]）
            let mut acc: i64 = 0;
            let mut j = self.pos % 2; // 讓 pos - j 為偶數
            while j < FIR.len() && j <= self.pos {
                acc += FIR[j] as i64 * self.buf[(self.pos - j) / 2] as i64;
                j += 2;
            }
            out.push((acc >> 15).clamp(i16::MIN as i64, i16::MAX as i64) as i16);
            self.pos += 3;
        }
        // 只保留之後計算還會用到的歷史
        let keep_from = (self.pos / 2).saturating_sub(HIST);
        self.buf.drain(..keep_from);
        self.pos -= keep_from * 2;
    }
}
