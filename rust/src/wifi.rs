//! Wi-Fi：掃描附近 AP，在預設清單（device.env 與指令介面存的 NVS 清單）裡挑訊號最強的一組連線，
//! 連不上就重試、重掃，直到連上。

use anyhow::{anyhow, Result};
use esp_idf_svc::{
    eventloop::EspSystemEventLoop,
    hal::modem::Modem,
    nvs::EspDefaultNvsPartition,
    wifi::{AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi, ScanMethod, WifiEvent},
};
use log::{info, warn};
use std::{
    sync::{
        atomic::{AtomicU32, Ordering::Relaxed},
        Arc,
    },
    time::{Duration, Instant},
};

pub struct Network {
    pub ssid: String,
    pub password: String,
}

/// SSID 比對時忽略前後空白（家裡路由器實際廣播的是 " asus-1066f"）
fn same_ssid(a: &str, b: &str) -> bool {
    a.trim() == b.trim()
}

/// 每次嘗試最多等多久。esp_wifi_connect 認證失敗後驅動不會自己重試，BlockingWifi::connect 會白等滿 15 秒。
/// 實測冷開機（斷電再上電）後第一次認證 20 ms 就被拒（log `auth -> init`），第二次就成功；
/// 所以收到 StaDisconnected 就立刻重試，沒有事件時最多等這麼久
const ATTEMPT: Duration = Duration::from_secs(6);
const TRIES_PER_AP: u32 = 3;

pub fn connect(
    modem: Modem<'static>,
    sysloop: EspSystemEventLoop,
    nvs: EspDefaultNvsPartition,
    networks: &[Network],
) -> Result<BlockingWifi<EspWifi<'static>>> {
    // 斷線事件的原因碼（wifi_err_reason_t），0 表示這次嘗試還沒收到
    let disc = Arc::new(AtomicU32::new(0));
    let d = disc.clone();
    let _sub = sysloop.subscribe::<WifiEvent, _>(move |e| {
        if let WifiEvent::StaDisconnected(x) = e {
            d.store(x.reason() as u32 | 0x1_0000, Relaxed);
        }
    })?;
    let mut wifi = BlockingWifi::wrap(EspWifi::new(modem, sysloop.clone(), Some(nvs))?, sysloop)?;
    wifi.set_configuration(&Configuration::Client(ClientConfiguration::default()))?;
    wifi.start()?;
    let t_start = Instant::now();

    // 一直試到連上：手機熱點可能比亮亮晚開，放棄的話只能重新開機
    for round in 1u32.. {
        let aps = wifi.scan()?;
        let mut candidates: Vec<_> = aps
            .iter()
            .filter_map(|ap| {
                networks
                    .iter()
                    .find(|n| same_ssid(&n.ssid, ap.ssid.as_str()))
                    .map(|n| (ap, n))
            })
            .collect();
        candidates.sort_by_key(|(ap, _)| std::cmp::Reverse(ap.signal_strength));
        for (ap, _) in &candidates {
            info!("候選 AP [{}] RSSI {} ch {} 加密 {:?}", ap.ssid, ap.signal_strength, ap.channel, ap.auth_method);
        }
        if candidates.is_empty() {
            warn!("第 {round} 輪：掃到 {} 個 AP，沒有清單裡的，3 秒後重掃", aps.len());
        }

        for (ap, net) in candidates {
            let conf = ClientConfiguration {
                // 用掃描到的原字串，保留前後空白
                ssid: ap.ssid.clone(),
                password: net.password.as_str().try_into().map_err(|_| anyhow!("密碼太長"))?,
                auth_method: ap.auth_method.unwrap_or(AuthMethod::WPA2Personal),
                // 指定 BSSID 與頻道、FastScan：預設的 CompleteScan 每次連線前都掃全部頻道（實測約 2.4 秒）
                bssid: Some(ap.bssid),
                channel: Some(ap.channel),
                scan_method: ScanMethod::FastScan,
                ..Default::default()
            };
            wifi.set_configuration(&Configuration::Client(conf))?;
            for t in 1..=TRIES_PER_AP {
                let t0 = Instant::now();
                disc.store(0, Relaxed);
                if let Err(e) = wifi.wifi_mut().connect() {
                    warn!("[{}] esp_wifi_connect 失敗：{e}", ap.ssid);
                }
                while !wifi.is_connected().unwrap_or(false) && disc.load(Relaxed) == 0 && t0.elapsed() < ATTEMPT {
                    std::thread::sleep(Duration::from_millis(50));
                }
                if wifi.is_connected().unwrap_or(false) && wifi.wait_netif_up().is_ok() {
                    let ip = wifi.wifi().sta_netif().get_ip_info()?;
                    info!(
                        "已連上 [{}]，IP {}（第 {round} 輪第 {t} 次，Wi-Fi 啟動後 {} ms）",
                        ap.ssid,
                        ip.ip,
                        t_start.elapsed().as_millis()
                    );
                    return Ok(wifi);
                }
                let reason = disc.load(Relaxed);
                warn!(
                    "[{}] 第 {round} 輪第 {t} 次沒連上（{} ms，原因碼 {}）",
                    ap.ssid,
                    t0.elapsed().as_millis(),
                    if reason == 0 { "無".to_string() } else { (reason & 0xffff).to_string() }
                );
                let _ = wifi.disconnect();
                std::thread::sleep(Duration::from_millis(300));
            }
        }
        std::thread::sleep(Duration::from_secs(3));
    }
    unreachable!()
}
