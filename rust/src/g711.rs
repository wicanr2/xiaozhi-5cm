//! G.711 μ-law 編解碼，以及 codec 的 24 kHz 與 OpenAI 的 8 kHz 之間的 3 倍重採樣。

/// ITU-T G.711 μ-law 編碼
pub fn linear_to_ulaw(pcm: i16) -> u8 {
    const BIAS: i32 = 0x84;
    const CLIP: i32 = 32635;
    let sign = ((pcm as i32) >> 8) & 0x80;
    let mut sample = if sign != 0 { -(pcm as i32) } else { pcm as i32 };
    sample = sample.min(CLIP) + BIAS;
    let mut exponent = 7;
    let mut mask = 0x4000;
    while sample & mask == 0 && exponent > 0 {
        exponent -= 1;
        mask >>= 1;
    }
    let mantissa = (sample >> (exponent + 3)) & 0x0F;
    !((sign | (exponent << 4) | mantissa) as u8)
}

/// ITU-T G.711 μ-law 解碼
pub fn ulaw_to_linear(ulaw: u8) -> i16 {
    let u = !ulaw;
    let sign = u & 0x80;
    let exponent = ((u >> 4) & 0x07) as i32;
    let mantissa = (u & 0x0F) as i32;
    let sample = (((mantissa << 3) + 0x84) << exponent) - 0x84;
    (if sign != 0 { -sample } else { sample }) as i16
}

/// 24 kHz → 8 kHz：每 3 點做 [1 2 2 1]/6 低通（含前一段的最後一點）後取一點，再轉 μ-law。
pub struct Downsampler {
    prev: i32,
}

impl Downsampler {
    pub const fn new() -> Self {
        Self { prev: 0 }
    }

    pub fn process(&mut self, pcm24: &[i16], out: &mut Vec<u8>) {
        out.clear();
        for c in pcm24.chunks_exact(3) {
            let (a, b, d) = (c[0] as i32, c[1] as i32, c[2] as i32);
            let v = (self.prev + 2 * a + 2 * b + d) / 6;
            out.push(linear_to_ulaw(v as i16));
            self.prev = d;
        }
    }
}

/// 8 kHz μ-law → 24 kHz PCM：解碼後線性內插補兩點。
pub struct Upsampler {
    prev: i32,
}

impl Upsampler {
    pub const fn new() -> Self {
        Self { prev: 0 }
    }

    pub fn process(&mut self, ulaw: &[u8], out: &mut Vec<i16>) {
        out.clear();
        for &u in ulaw {
            let s = ulaw_to_linear(u) as i32;
            let d = s - self.prev;
            out.push((self.prev + d / 3) as i16);
            out.push((self.prev + 2 * d / 3) as i16);
            out.push(s as i16);
            self.prev = s;
        }
    }
}
