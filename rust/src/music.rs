//! 音樂盒：公版兒歌的旋律，在裝置上即時合成（只有曲調，沒有歌詞）。
//!
//! 旋律用簡譜字串記錄，C 大調，`1` 是 C6（1047 Hz），因為音樂盒本來就在高音域，小喇叭的低頻也弱。記法：
//! - `1` 到 `7` 是音階，`0` 是休止；後面加 `,` 低八度、`'` 高八度
//! - 預設一拍；`-` 每個多加一拍，`_` 半拍，`=` 四分之一拍，`.` 附點（再乘 1.5）
//! - `|` 是小節線，略過
//!
//! C3 沒有浮點運算單元，合成全用整數：正弦查表、相位累加，基音加 2、3 倍頻當音色，
//! 每個音快速起音後指數衰減，最多 4 個音同時響。

use crate::audio;

pub struct Song {
    pub name: &'static str,
    bpm: u32,
    score: &'static str,
}

pub const SONGS: &[Song] = &[
    Song {
        name: "小星星",
        bpm: 100,
        score: "1 1 5 5 6 6 5- | 4 4 3 3 2 2 1- | 5 5 4 4 3 3 2- | 5 5 4 4 3 3 2- | 1 1 5 5 6 6 5- | 4 4 3 3 2 2 1-",
    },
    Song {
        name: "兩隻老虎",
        bpm: 120,
        score: "1 2 3 1 | 1 2 3 1 | 3 4 5- | 3 4 5- | 5_ 6_ 5_ 4_ 3 1 | 5_ 6_ 5_ 4_ 3 1 | 1 5, 1- | 1 5, 1-",
    },
    Song {
        name: "生日快樂",
        bpm: 100,
        score: "5,._ 5,= 6, 5, 1 7,- | 5,._ 5,= 6, 5, 2 1- | 5,._ 5,= 5 3 1 7, 6,- | 4._ 4= 3 1 2 1-",
    },
    Song {
        name: "小蜜蜂",
        bpm: 120,
        score: "5 3 3- | 4 2 2- | 1 2 3 4 | 5 5 5- | 5 3 3- | 4 2 2- | 1 3 5 5 | 3--- | \
                2 2 2 2 | 2 3 4- | 3 3 3 3 | 3 4 5- | 5 3 3- | 4 2 2- | 1 3 5 5 | 1---",
    },
    Song {
        name: "瑪莉有隻小綿羊",
        bpm: 120,
        score: "3 2 1 2 | 3 3 3- | 2 2 2- | 3 5 5- | 3 2 1 2 | 3 3 3 3 | 2 2 3 2 | 1---",
    },
];

pub fn find(name: &str) -> Option<&'static Song> {
    SONGS.iter().find(|s| s.name == name)
}

pub fn names() -> Vec<&'static str> {
    SONGS.iter().map(|s| s.name).collect()
}

const RATE: u32 = audio::CODEC_RATE as u32;
const BLOCK: usize = 480; // 20 ms
const VOICES: usize = 4;
/// 起音 3 ms
const ATTACK: u32 = RATE * 3 / 1000;
/// 每 2 ms 乘一次的衰減係數（Q15），時間常數約 0.4 秒
const DECAY_STEP: u32 = RATE * 2 / 1000;
const DECAY: i32 = 32604;
/// 每個音的起始振幅（Q15），約滿刻度的三成
const NOTE_AMP: i32 = 10000;
/// 最後一個音之後再留的餘音
const TAIL_MS: u32 = 1200;

/// 解析簡譜：回傳 (MIDI 音高，0 = 休止；長度，單位是四分之一拍)
fn parse(score: &str) -> impl Iterator<Item = (u8, u32)> + '_ {
    const STEP: [u8; 7] = [0, 2, 4, 5, 7, 9, 11];
    score.split_whitespace().filter(|t| *t != "|").filter_map(|t| {
        let mut chars = t.chars();
        let d = chars.next()?.to_digit(10)? as usize;
        let mut note = if d == 0 { 0i32 } else { 84 + STEP[d - 1] as i32 };
        let mut len = 4u32;
        for c in chars {
            match c {
                ',' if note > 0 => note -= 12,
                '\'' if note > 0 => note += 12,
                '-' => len += 4,
                '_' => len /= 2,
                '=' => len /= 4,
                '.' => len = len * 3 / 2,
                _ => {}
            }
        }
        Some((note as u8, len))
    })
}

/// MIDI 音高換成每個取樣的相位增量（2^32 為一週期）
fn phase_inc(note: u8) -> u32 {
    let f = 440.0f32 * 2f32.powf((note as f32 - 69.0) / 12.0);
    (f / RATE as f32 * 4_294_967_296.0) as u32
}

#[derive(Clone, Copy, Default)]
struct Voice {
    phase: u32,
    inc: u32,
    amp: i32,
    age: u32,
}

/// 播放一首歌，阻塞到播完。每寫完一個 20 ms 區塊呼叫一次 on_block（更新最後播放時間）
pub fn play(song: &Song, mut on_block: impl FnMut()) {
    let mut sine = [0i16; 256];
    for (i, s) in sine.iter_mut().enumerate() {
        *s = ((i as f32 / 256.0 * core::f32::consts::TAU).sin() * 32767.0) as i16;
    }
    let unit = RATE * 60 / (song.bpm * 4); // 四分之一拍的取樣數
    let mut voices = [Voice::default(); VOICES];
    let mut next_voice = 0;
    let mut buf = [0i16; BLOCK];
    let mut fill = 0usize;
    let mut since_decay = 0u32;

    let notes = parse(song.score).map(|(n, l)| (n, l * unit));
    let tail = core::iter::once((0u8, RATE * TAIL_MS / 1000));
    for (note, samples) in notes.chain(tail) {
        if note > 0 {
            voices[next_voice] = Voice { phase: 0, inc: phase_inc(note), amp: NOTE_AMP, age: 0 };
            next_voice = (next_voice + 1) % VOICES;
        }
        for _ in 0..samples {
            let mut acc = 0i32;
            for v in voices.iter_mut().filter(|v| v.amp > 0) {
                let p = v.phase;
                let s = (sine[(p >> 24) as usize] as i32 * 20
                    + sine[(p.wrapping_mul(2) >> 24) as usize] as i32 * 8
                    + sine[(p.wrapping_mul(3) >> 24) as usize] as i32 * 3)
                    >> 5;
                let amp = if v.age < ATTACK { v.amp * v.age as i32 / ATTACK as i32 } else { v.amp };
                acc += (s * amp) >> 15;
                v.phase = p.wrapping_add(v.inc);
                v.age += 1;
            }
            since_decay += 1;
            if since_decay == DECAY_STEP {
                since_decay = 0;
                for v in voices.iter_mut() {
                    v.amp = if v.amp < 30 { 0 } else { (v.amp * DECAY) >> 15 };
                }
            }
            buf[fill] = acc.clamp(-32767, 32767) as i16;
            fill += 1;
            if fill == BLOCK {
                let _ = audio::write(&buf);
                on_block();
                fill = 0;
            }
        }
    }
    if fill > 0 {
        let _ = audio::write(&buf[..fill]);
        on_block();
    }
}

/// 歌曲長度（秒），給模型與 log 參考
pub fn seconds(song: &Song) -> u32 {
    let units: u32 = parse(song.score).map(|(_, l)| l).sum();
    units * 60 / (song.bpm * 4) + TAIL_MS / 1000
}
