//! 亮亮 Rust 韌體：ESP32-C3 直連 OpenAI Realtime。
//!
//! 開機播歡迎聲 → 連 Wi-Fi → 待機（全家福相框）。
//! 觸發對話：喚醒詞「你好亮亮」、BOOT 鍵，或待機太久時主動說「有人在嗎～我是亮亮」。
//! 對話中 15 秒沒人說話或主人道別，就回到待機。
//!
//! 執行緒：
//! - 麥克風（常駐）：每 60 ms 讀 24 kHz。待機時轉 16 kHz 做喚醒詞偵測；對話聆聽中降到 8 kHz μ-law 上傳；
//!   筆電連上錄音埠時另外串流 16 kHz PCM。
//! - 按鍵（常駐）：BOOT 鍵去彈跳後送出觸發。
//! - 播放（每次對話一條）：寫 I2S，不呼叫 WebSocket send，避免跟回呼持有的鎖互等。
//! - 控制（主執行緒）：待機、觸發與對話流程。

mod audio;
mod config {
    include!(concat!(env!("OUT_DIR"), "/config.rs"));
}
mod display;
mod g711;
mod kws;
mod realtime;
mod record;
mod resample;
mod session;
mod tools;
mod ui;
mod web;
mod wifi;

use std::{
    sync::{
        atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering::Relaxed},
        mpsc::{channel, Sender},
        Arc, Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::Result;
use esp_idf_svc::{
    eventloop::EspSystemEventLoop,
    hal::{
        gpio::{PinDriver, Pull},
        peripherals::Peripherals,
    },
    nvs::EspDefaultNvsPartition,
    sntp::EspSntp,
    sys,
};
use log::{error, info, warn};
use realtime::{log_heap, RtSender};
use ui::Screen;

static CLIP_WELCOME: &[u8] = include_bytes!("../assets/clips/welcome.pcm");
static CLIP_ANYONE: &[u8] = include_bytes!("../assets/clips/anyone.pcm");
static CLIP_WAKE: &[u8] = include_bytes!("../assets/clips/wake.pcm");

pub struct Shared {
    pub speaking: AtomicBool,
    /// 最後一次寫完語音的時間（開機後毫秒）
    pub last_play_ms: AtomicU32,
    /// 在這個時間之前不上傳麥克風
    pub mic_resume_ms: AtomicU32,
    pub volume: AtomicI32,
    pub ssid: String,
    /// 對話中的送出端；待機時是 None，麥克風就不上傳
    pub session: Mutex<Option<RtSender>>,
    /// 待機中（喚醒詞可用）。對話連線前清掉，讓喚醒詞先釋放記憶體；連線完全關閉後才設回
    pub standby: AtomicBool,
}

/// 開機後毫秒（32 位元，約 49 天回繞；只用來比較短時間差）
pub fn now_ms() -> u32 {
    // SAFETY: 純查詢
    (unsafe { sys::esp_timer_get_time() } / 1000) as u32
}

fn reached(t: u32) -> bool {
    (now_ms().wrapping_sub(t) as i32) >= 0
}

/// 台灣時間（UTC+8，無日光節約）的小時；SNTP 還沒校時回傳 None
fn local_hour() -> Option<u32> {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    (secs > 1_700_000_000).then(|| ((secs + 8 * 3600) / 3600 % 24) as u32)
}

fn in_active_hours() -> bool {
    let (start, end) = config::ACTIVE_HOURS;
    local_hour().is_some_and(|h| h >= start && h < end)
}

enum Trigger {
    Button,
    WakeWord,
}

fn main() {
    sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();
    info!("亮亮 Rust 韌體");
    if let Err(e) = run() {
        error!("啟動失敗：{e:?}");
    }
    loop {
        log_heap("停止");
        std::thread::sleep(Duration::from_secs(10));
    }
}

fn run() -> Result<()> {
    log_heap("開機");
    let peripherals = Peripherals::take()?;
    let sysloop = EspSystemEventLoop::take()?;
    let nvs = EspDefaultNvsPartition::take()?;

    audio::init(70, 30.0)?;
    let mut screen = match display::Display::new(0xCF) {
        Ok(d) => Some(d),
        Err(e) => {
            warn!("螢幕初始化失敗：{e}");
            None
        }
    };
    ui::draw(&mut screen, Screen::Sun("hello"));
    audio::play_clip(CLIP_WELCOME);

    let networks: Vec<_> = config::WIFI
        .iter()
        .map(|(s, p)| wifi::Network { ssid: s.to_string(), password: p.to_string() })
        .collect();
    ui::draw(&mut screen, Screen::Sun("Wi-Fi"));
    let wifi = wifi::connect(peripherals.modem, sysloop, nvs, &networks)?;
    let ssid = match wifi.wifi().get_configuration()? {
        esp_idf_svc::wifi::Configuration::Client(c) => c.ssid.to_string(),
        _ => String::new(),
    };
    let _sntp = EspSntp::new_default()?;
    log_heap("Wi-Fi 連線後");

    let shared = Arc::new(Shared {
        speaking: AtomicBool::new(false),
        last_play_ms: AtomicU32::new(0),
        mic_resume_ms: AtomicU32::new(0),
        volume: AtomicI32::new(70),
        ssid,
        session: Mutex::new(None),
        standby: AtomicBool::new(true),
    });
    let (trigger_tx, trigger_rx) = channel::<Trigger>();
    let recorder = record::Recorder::spawn()?;
    spawn_mic(shared.clone(), trigger_tx.clone(), recorder)?;
    spawn_button(peripherals.pins.gpio9, trigger_tx)?;

    let idle_call_ms = config::IDLE_CALL_MINUTES * 60_000;
    let mut last_conversation = now_ms();
    loop {
        ui::draw(&mut screen, Screen::Frame("standby"));
        // 對話期間累積的按鍵不算
        while trigger_rx.try_recv().is_ok() {}

        let clip = loop {
            match trigger_rx.recv_timeout(Duration::from_secs(1)) {
                Ok(Trigger::Button) | Ok(Trigger::WakeWord) => break CLIP_WAKE,
                Err(_) => {
                    if idle_call_ms > 0
                        && now_ms().wrapping_sub(last_conversation) > idle_call_ms
                        && in_active_hours()
                    {
                        info!("待機 {} 分鐘，主動招呼", config::IDLE_CALL_MINUTES);
                        break CLIP_ANYONE;
                    }
                }
            }
        };

        // 提示音與連線同時進行：提示音約 1.5 到 3 秒，連線約 3 到 4 秒
        let player = std::thread::Builder::new().stack_size(3072).spawn(move || audio::play_clip(clip))?;
        let result = session::run(&shared, &mut screen);
        let _ = player.join();
        if let Err(e) = result {
            warn!("對話失敗：{e:?}");
            ui::draw(&mut screen, Screen::Sun("error"));
            std::thread::sleep(Duration::from_secs(2));
        }
        last_conversation = now_ms();
    }
}

fn spawn_mic(shared: Arc<Shared>, trigger: Sender<Trigger>, recorder: record::Recorder) -> Result<()> {
    // 喚醒詞模型在這條執行緒初始化與執行（TFLite Micro 推論需要較大的 stack）
    std::thread::Builder::new().name("mic".into()).stack_size(12 * 1024).spawn(move || {
        let mut kws = match kws::Kws::new(config::KWS_THRESHOLD) {
            Ok(k) => k,
            Err(e) => {
                warn!("{e}");
                None
            }
        };
        log_heap("喚醒詞初始化後");
        let mut down = g711::Downsampler::new();
        let mut to16 = resample::Resampler24to16::new();
        let mut pcm = vec![0i16; audio::FRAME_SAMPLES];
        let mut pcm16 = Vec::with_capacity(audio::FRAME_SAMPLES * 2 / 3 + 4);
        let mut ulaw = Vec::with_capacity(audio::FRAME_SAMPLES / 3);
        let mut kws_active = true;
        loop {
            if let Err(e) = audio::read(&mut pcm) {
                warn!("{e}");
                std::thread::sleep(Duration::from_millis(60));
                continue;
            }
            let session = shared.session.lock().unwrap().clone();
            let in_session = session.is_some();

            // 對話連線前釋放喚醒詞的 arena（TLS 握手最吃記憶體），連線完全關閉後再配置回來
            let standby = shared.standby.load(Relaxed);
            if !standby && kws_active {
                if let Some(k) = kws.as_mut() {
                    k.suspend();
                }
                kws_active = false;
            } else if standby && !kws_active {
                if let Some(k) = kws.as_mut() {
                    k.resume();
                }
                kws_active = true;
                log_heap("回到待機");
            }
            // 待機：喚醒詞偵測；錄音連線時串流 16 kHz
            if kws_active || recorder.active() {
                to16.process(&pcm, &mut pcm16);
                recorder.send(&pcm16);
                if kws_active && !in_session {
                    if let Some(p) = kws.as_mut().and_then(|k| k.feed(&pcm16)) {
                        info!("喚醒詞「你好亮亮」（機率 {p}）");
                        let _ = trigger.send(Trigger::WakeWord);
                    }
                }
            }

            // 對話聆聽中：上傳 8 kHz μ-law
            let Some(sender) = session else { continue };
            if shared.speaking.load(Relaxed) || !reached(shared.mic_resume_ms.load(Relaxed)) {
                continue;
            }
            down.process(&pcm, &mut ulaw);
            if let Err(e) = sender.send_audio(&ulaw) {
                warn!("上傳麥克風失敗：{e}");
            }
        }
    })?;
    Ok(())
}

fn spawn_button(pin: esp_idf_svc::hal::gpio::Gpio9<'static>, tx: Sender<Trigger>) -> Result<()> {
    let button = PinDriver::input(pin, Pull::Up)?;
    std::thread::Builder::new().name("button".into()).stack_size(3072).spawn(move || {
        let mut low_since: Option<u32> = None;
        let mut fired = false;
        loop {
            if button.is_low() {
                let t = *low_since.get_or_insert(now_ms());
                // 穩定按下 40 ms 才算，放開前只觸發一次
                if !fired && now_ms().wrapping_sub(t) > 40 {
                    fired = true;
                    info!("BOOT 鍵");
                    let _ = tx.send(Trigger::Button);
                }
            } else {
                low_since = None;
                fired = false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    })?;
    Ok(())
}
