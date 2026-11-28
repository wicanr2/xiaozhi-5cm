//! Wi-Fi：掃描附近 AP，在預設清單（device.env 最多三組）裡挑訊號最強的一組連線。

use anyhow::{anyhow, Result};
use esp_idf_svc::{
    eventloop::EspSystemEventLoop,
    hal::modem::Modem,
    nvs::EspDefaultNvsPartition,
    wifi::{AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi},
};
use log::{info, warn};

pub struct Network {
    pub ssid: String,
    pub password: String,
}

/// SSID 比對時忽略前後空白（家裡路由器實際廣播的是 " asus-1066f"）
fn same_ssid(a: &str, b: &str) -> bool {
    a.trim() == b.trim()
}

pub fn connect(
    modem: Modem<'static>,
    sysloop: EspSystemEventLoop,
    nvs: EspDefaultNvsPartition,
    networks: &[Network],
) -> Result<BlockingWifi<EspWifi<'static>>> {
    let mut wifi = BlockingWifi::wrap(EspWifi::new(modem, sysloop.clone(), Some(nvs))?, sysloop)?;
    wifi.set_configuration(&Configuration::Client(ClientConfiguration::default()))?;
    wifi.start()?;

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
        info!("候選 AP [{}] RSSI {} ch {}", ap.ssid, ap.signal_strength, ap.channel);
    }

    for (ap, net) in candidates {
        let conf = ClientConfiguration {
            // 用掃描到的原字串，保留前後空白
            ssid: ap.ssid.clone(),
            password: net.password.as_str().try_into().map_err(|_| anyhow!("密碼太長"))?,
            auth_method: ap.auth_method.unwrap_or(AuthMethod::WPA2Personal),
            channel: Some(ap.channel),
            ..Default::default()
        };
        wifi.set_configuration(&Configuration::Client(conf))?;
        match wifi.connect().and_then(|_| wifi.wait_netif_up()) {
            Ok(()) => {
                let ip = wifi.wifi().sta_netif().get_ip_info()?;
                info!("已連上 [{}]，IP {}", ap.ssid, ip.ip);
                return Ok(wifi);
            }
            Err(e) => {
                warn!("連不上 [{}]：{e}", ap.ssid);
                let _ = wifi.disconnect();
            }
        }
    }
    Err(anyhow!("清單裡的 Wi-Fi 都連不上（掃到 {} 個 AP）", aps.len()))
}
