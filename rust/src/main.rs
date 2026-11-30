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
//! - 播放（常駐）：提示音與對話語音寫進 I2S，不呼叫 WebSocket send，避免跟回呼持有的鎖互等。
//! - 網路（常駐）：網路查詢（Responses API）與 gpt-audio 清唱、招呼台詞。
//! - 畫面（常駐）：切換畫面與動畫。
//! - 控制（主執行緒）：待機、觸發與對話流程。
//!
//! 所有執行緒開機時建立，對話中不再建立新執行緒：Rust std 在 ESP-IDF 上每條執行緒結束後約有 200 bytes 不會釋放。

mod anim;
mod audio;
mod audioq;
mod barge;
mod ctl;
mod config {
    include!(concat!(env!("OUT_DIR"), "/config.rs"));
}
mod display;
mod g711;
mod heapwalk;
mod kws;
mod music;
mod player;
mod profile;
mod quad;
mod realtime;
mod record;
mod resample;
mod session;
mod tools;
mod ui;
mod web;
mod voice;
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
use ui::{Screen, Ui};

static CLIP_WELCOME: &[u8] = include_bytes!("../assets/clips/welcome.pcm");
static CLIP_ANYONE: &[u8] = include_bytes!("../assets/clips/anyone.pcm");
static CLIP_WAKE: &[u8] = include_bytes!("../assets/clips/wake.pcm");

pub struct Shared {
    pub speaking: AtomicBool,
    /// 麥克風執行緒偵測到插話，由對話迴圈處理（取消回覆、回到聆聽）
    pub barge: AtomicBool,
    /// 最後一次寫完語音的時間（開機後毫秒）
    pub last_play_ms: AtomicU32,
    /// 在這個時間之前不上傳麥克風
    pub mic_resume_ms: AtomicU32,
    pub volume: AtomicI32,
    pub ssid: String,
    /// 對話中的送出端；待機時是 None，麥克風就不上傳
    pub session: Mutex<Option<RtSender>>,
    /// 常駐播放執行緒的工作佇列
    pub player: Sender<player::Job>,
    /// 常駐網路執行緒（查詢、gpt-audio）的工作佇列
    pub net: Sender<tools::NetJob>,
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

/// 招呼與待機動畫的排程：開機時取 device.env 的值，NVS 存過就用 NVS（指令介面 schedule 可改）
pub mod schedule {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static PACKED: AtomicU32 = AtomicU32::new(0);

    pub fn init(saved: Option<[u8; 4]>) {
        let c = crate::config::IDLE_CALL_MINUTES.min(240) as u8;
        let a = crate::config::ANIM_IDLE_MINUTES.min(240) as u8;
        let (h0, h1) = crate::config::ACTIVE_HOURS;
        set(saved.unwrap_or([c, a, h0 as u8, h1 as u8]));
    }

    /// [招呼分鐘, 動畫分鐘, 開始小時, 結束小時]
    pub fn get() -> [u8; 4] {
        PACKED.load(Relaxed).to_be_bytes()
    }

    pub fn set(s: [u8; 4]) {
        PACKED.store(u32::from_be_bytes(s), Relaxed);
    }
}

/// 在招呼時段內；開始大於結束表示跨午夜（例如 20 到 2）
fn in_active_hours() -> bool {
    let s = schedule::get();
    let (start, end) = (s[2] as u32, s[3] as u32);
    local_hour().is_some_and(|h| if start <= end { h >= start && h < end } else { h >= start || h < end })
}

pub enum Trigger {
    Button,
    WakeWord,
    /// 指令介面 greet：立刻做一次待機招呼（測試台詞用）
    Greet,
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
    audio::set_volume(config::SPEAKER_VOLUME);
    let display = match display::Display::new(0xCF) {
        Ok(d) => Some(d),
        Err(e) => {
            warn!("螢幕初始化失敗：{e}");
            None
        }
    };
    let ui = Ui::spawn(display)?;
    ui.show(Screen::Hello);
    audio::play_clip(CLIP_WELCOME);

    // Wi-Fi 候選：指令介面存在 NVS 的清單，加上 device.env 編進韌體的清單
    let store = ctl::Store::open(nvs.clone())?;
    profile::MODE_ON.store(store.profile_mode(), Relaxed);
    schedule::init(store.schedule());
    let networks = store.networks(config::WIFI);
    ui.show(Screen::Wifi);
    let wifi = wifi::connect(peripherals.modem, sysloop, nvs, &networks)?;
    let ssid = match wifi.wifi().get_configuration()? {
        esp_idf_svc::wifi::Configuration::Client(c) => c.ssid.to_string(),
        _ => String::new(),
    };
    {
        let netif = wifi.wifi().sta_netif();
        let ip = netif.get_ip_info().map(|i| i.ip.to_string()).unwrap_or_default();
        ui::set_net(&ssid, &ip, netif.get_mac().unwrap_or_default());
        ui.show(Screen::NetInfo);
    }
    let _sntp = EspSntp::new_default()?;
    let wifi = Arc::new(Mutex::new(wifi));
    // mDNS：區網內用 <MDNS_HOSTNAME>.local 找到裝置
    let _mdns = match start_mdns() {
        Ok(m) => Some(m),
        Err(e) => {
            warn!("mDNS 啟動失敗：{e}");
            None
        }
    };
    log_heap("Wi-Fi 連線後");

    let (player_tx, player_rx) = channel();
    let (net_tx, net_rx) = channel();
    let shared = Arc::new(Shared {
        speaking: AtomicBool::new(false),
        barge: AtomicBool::new(false),
        last_play_ms: AtomicU32::new(0),
        mic_resume_ms: AtomicU32::new(0),
        volume: AtomicI32::new(config::SPEAKER_VOLUME),
        ssid,
        session: Mutex::new(None),
        standby: AtomicBool::new(true),
        player: player_tx,
        net: net_tx,
    });
    // 播放與查詢都用常駐執行緒，對話中不再建立新執行緒（見 player.rs 的說明）
    player::spawn(player_rx, shared.clone())?;
    tools::spawn_net_worker(net_rx)?;
    // 雲端個性與記憶：開機後先讀一次存進 flash
    if profile::enabled() {
        let _ = shared.net.send(tools::NetJob::RefreshProfile);
    }
    let (trigger_tx, trigger_rx) = channel::<Trigger>();
    if config::CONTROL_TOKEN.is_empty() {
        warn!("device.env 沒有 CONTROL_TOKEN，Wi-Fi 指令介面不啟動");
    } else {
        ctl::spawn(ctl::Ctl {
            token: config::CONTROL_TOKEN,
            store,
            wifi: wifi.clone(),
            builtin: config::WIFI,
            shared: shared.clone(),
            ui: ui.clone(),
            trigger: trigger_tx.clone(),
        })?;
    }
    // 錄音埠只在收集喚醒詞訓練資料時用（device.env RECORD_PORT=1），平常不佔執行緒與 socket
    let recorder = if config::RECORD_PORT { record::Recorder::spawn()? } else { record::Recorder::default() };
    spawn_mic(shared.clone(), trigger_tx.clone(), recorder)?;
    spawn_button(peripherals.pins.gpio9, trigger_tx)?;

    let mut last_conversation = now_ms();
    // 待機時定期記錄 heap，觀察多次對話後是否有洩漏
    const HEAP_LOG_MS: u32 = 5 * 60_000;
    let mut last_heap_log = now_ms();
    const PROFILE_REFRESH_MS: u32 = 60 * 60_000;
    let mut last_profile = now_ms();
    // 待機隨機動畫（間隔見 schedule，0 = 關閉）
    let mut last_anim = now_ms();
    let mut walk_at = config::HEAP_WALK.then(|| now_ms().wrapping_add(30_000));
    let mut rounds = 0u32;
    // 招呼台詞輪流用；開機時從隨機一句開始，重開機不會老是同一句
    // SAFETY: 純查詢
    let mut next_line = unsafe { sys::esp_random() } as usize;
    loop {
        ui.show(Screen::Standby);
        // 對話期間累積的按鍵不算
        while trigger_rx.try_recv().is_ok() {}

        let idle_call = loop {
            match trigger_rx.recv_timeout(Duration::from_secs(1)) {
                Ok(Trigger::Button) | Ok(Trigger::WakeWord) => break false,
                Ok(Trigger::Greet) => break true,
                Err(_) => {
                    let sched = schedule::get();
                    let idle_call_ms = sched[0] as u32 * 60_000;
                    let anim_idle_ms = sched[1] as u32 * 60_000;
                    if walk_at.is_some_and(reached) {
                        walk_at = None;
                        heapwalk::dump(&format!("第 {rounds} 次對話後"));
                    }
                    if now_ms().wrapping_sub(last_heap_log) > HEAP_LOG_MS {
                        last_heap_log = now_ms();
                        log_heap("待機");
                    }
                    // 家人可能在手機上改了試算表：待機每 60 分鐘重新讀一次
                    if profile::enabled() && now_ms().wrapping_sub(last_profile) > PROFILE_REFRESH_MS {
                        last_profile = now_ms();
                        let _ = shared.net.send(tools::NetJob::RefreshProfile);
                    }
                    if anim_idle_ms > 0
                        && now_ms().wrapping_sub(last_anim) > anim_idle_ms
                        && now_ms().wrapping_sub(last_conversation) > 60_000
                        && in_active_hours()
                    {
                        last_anim = now_ms();
                        info!("待機隨機動畫");
                        let _ = shared.net.send(tools::NetJob::Anim { idea: anim::random_idea(), ui: ui.clone(), reply: None });
                    }
                    if idle_call_ms > 0
                        && now_ms().wrapping_sub(last_conversation) > idle_call_ms
                        && in_active_hours()
                    {
                        info!("待機 {} 分鐘，主動招呼", sched[0]);
                        break true;
                    }
                }
            }
        };

        if idle_call {
            // 招呼台詞要連網合成，念完才連 Realtime，避免兩條 TLS 同時佔記憶體
            idle_greeting(&shared, &ui, &mut next_line);
        } else {
            // 提示音與連線同時進行：提示音約 1.5 到 3 秒，連線約 3 到 4 秒
            let _ = shared.player.send(player::Job::Clip(CLIP_WAKE));
        }
        let result = session::run(&shared, &ui);
        if let Err(e) = result {
            warn!("對話失敗：{e:?}");
            // 沒接 USB 時看不到 log，畫面上留一行原因
            ui::set_error(&if tools::wifi_rssi() == 0 { "Wi-Fi lost".to_string() } else { format!("{e:#}") });
            ui.show(Screen::Error);
            std::thread::sleep(Duration::from_secs(2));
        }
        last_conversation = now_ms();
        rounds += 1;
        // 這次對話寫過記憶：重新讀一次，下次對話就看得到
        if profile::DIRTY.swap(false, Relaxed) {
            let _ = shared.net.send(tools::NetJob::RefreshProfile);
            last_profile = now_ms();
        }
        if config::HEAP_WALK {
            walk_at = Some(now_ms().wrapping_add(30_000));
        }
    }
}

/// 待機招呼：用 gpt-audio 念台詞清單的下一句；連不上網路就播內建的「有人在嗎～我是亮亮」
fn idle_greeting(shared: &Arc<Shared>, ui: &Ui, next: &mut usize) {
    let lines = config::IDLE_LINES;
    if lines.is_empty() {
        let _ = shared.player.send(player::Job::Clip(CLIP_ANYONE));
        return;
    }
    let line = lines[*next % lines.len()];
    *next = next.wrapping_add(1);
    // 先釋放喚醒詞的記憶體給 TLS，也免得喚醒詞聽到自己的聲音
    shared.standby.store(false, Relaxed);
    std::thread::sleep(Duration::from_millis(150));
    ui.show(Screen::Speaking);
    audio::enable_pa(true);
    let (audio_tx, audio_rx) = audioq::bounded(6);
    let (done_tx, done_rx) = channel();
    let _ = shared.player.send(player::Job::Stream(audio_rx));
    let _ = shared.net.send(tools::NetJob::Say { line: line.to_string(), audio: audio_tx, done: done_tx });
    let ok = done_rx.recv_timeout(Duration::from_secs(30)).unwrap_or(false);
    // 等播放佇列播完
    let t0 = now_ms();
    while now_ms().wrapping_sub(shared.last_play_ms.load(Relaxed)) < 500 && now_ms().wrapping_sub(t0) < 5000 {
        std::thread::sleep(Duration::from_millis(100));
    }
    if ok {
        audio::enable_pa(false);
    } else {
        let _ = shared.player.send(player::Job::Clip(CLIP_ANYONE));
    }
}

fn start_mdns() -> Result<esp_idf_svc::mdns::EspMdns> {
    let mut mdns = esp_idf_svc::mdns::EspMdns::take()?;
    mdns.set_hostname(config::MDNS_HOSTNAME)?;
    mdns.set_instance_name("亮亮")?;
    mdns.add_service(Some("亮亮"), "_xz5cm-ctl", "_tcp", ctl::PORT, &[])?;
    info!("mDNS：{}.local", config::MDNS_HOSTNAME);
    Ok(mdns)
}

fn spawn_mic(shared: Arc<Shared>, trigger: Sender<Trigger>, recorder: record::Recorder) -> Result<()> {
    // 喚醒詞模型在這條執行緒初始化與執行。實測 stack 最多用約 2.4 KB（含推論），配 4.5 KB
    std::thread::Builder::new().name("mic".into()).stack_size(4608).spawn(move || {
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
        let mut detector = barge::Detector::new();
        let mut was_speaking = false;
        // 插話後先把最近 300 ms 的聲音補送，伺服器的 VAD 才抓得到開頭
        let mut preroll: std::collections::VecDeque<u8> = std::collections::VecDeque::with_capacity(2400);
        let mut barging = false;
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
                // SAFETY: 查詢目前 task 的 stack 剩餘最小值（bytes）
                info!("[stack] 麥克風執行緒剩餘最少 {} bytes", unsafe { sys::uxTaskGetStackHighWaterMark(core::ptr::null_mut()) });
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
            let Some(sender) = session else {
                was_speaking = false;
                continue;
            };
            let speaking = shared.speaking.load(Relaxed);
            let ref_ms = audio::take_ref_energy();
            if speaking && !was_speaking {
                detector.start();
                preroll.clear();
                barging = false;
            }
            was_speaking = speaking;
            down.process(&pcm, &mut ulaw);
            if speaking && !barging {
                // 說話中：不上傳，只偵測插話
                preroll.extend(ulaw.iter().copied());
                while preroll.len() > 2400 {
                    preroll.pop_front();
                }
                if detector.feed(&pcm, ref_ms) {
                    audio::MUTE_OUTPUT.store(true, Relaxed);
                    shared.barge.store(true, Relaxed);
                    barging = true;
                    let (a, b) = preroll.as_slices();
                    for part in [a, b] {
                        for c in part.chunks(480) {
                            let _ = sender.send_audio(c);
                        }
                    }
                    preroll.clear();
                } else {
                    continue;
                }
            } else if !barging && !reached(shared.mic_resume_ms.load(Relaxed)) {
                continue;
            }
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
