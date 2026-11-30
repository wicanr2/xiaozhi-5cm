//! Wi-Fi 指令介面：TCP 9001 埠，一行一個 JSON，主機端用 tools/ctl.sh 操作。
//!
//! 連上後第一行必須是 `{"cmd":"auth","token":"..."}`，token 由 device.env 的 CONTROL_TOKEN 編進韌體，
//! 錯了就斷線。之後每行一個指令，每個指令回一行 JSON。同時只服務一個連線。
//!
//! Wi-Fi 清單存在 NVS（最多三組）。開機時 NVS 清單與 device.env 編進韌體的清單一起當候選，
//! 挑訊號最強的連；SSID 相同時用 NVS 的密碼。所以 NVS 寫錯也還能連回 device.env 的網路。

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{atomic::Ordering::Relaxed, Arc, Mutex},
    time::Duration,
};

use anyhow::{bail, Result};
use esp_idf_svc::{
    nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault},
    sys,
    wifi::{BlockingWifi, EspWifi},
};
use log::{info, warn};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};

use crate::{
    display, now_ms, tools,
    ui::{Screen, Ui},
    wifi::Network,
    Shared,
};

pub const PORT: u16 = 9001;
const MAX_SAVED: usize = 3;
/// 一行指令的上限；anim.play 帶整段動畫 JSON（1 到 3 KB）
const LINE_CAP: u64 = 4096;
const NVS_NAMESPACE: &str = "xz_ctl";
const NVS_KEY: &str = "wifi";
const NVS_PROFILE_MODE: &str = "cloud_mem";
/// 招呼與動畫排程：u32 由高到低四個 byte＝招呼間隔分鐘、動畫間隔分鐘、開始小時、結束小時
const NVS_SCHEDULE: &str = "schedule";

#[derive(Serialize, Deserialize, Clone)]
struct Saved {
    ssid: String,
    password: String,
}

/// NVS 裡的 Wi-Fi 清單
pub struct Store {
    nvs: EspNvs<NvsDefault>,
}

impl Store {
    pub fn open(part: EspDefaultNvsPartition) -> Result<Self> {
        Ok(Self { nvs: EspNvs::new(part, NVS_NAMESPACE, true)? })
    }

    fn load(&self) -> Vec<Saved> {
        let mut buf = [0u8; 512];
        match self.nvs.get_str(NVS_KEY, &mut buf) {
            Ok(Some(s)) => serde_json::from_str(s).unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    fn save(&mut self, list: &[Saved]) -> Result<()> {
        self.nvs.set_str(NVS_KEY, &serde_json::to_string(list)?)?;
        Ok(())
    }

    /// 雲端記憶開關；沒存過就是開
    pub fn profile_mode(&self) -> bool {
        !matches!(self.nvs.get_u8(NVS_PROFILE_MODE), Ok(Some(0)))
    }

    fn set_profile_mode(&mut self, on: bool) -> Result<()> {
        self.nvs.set_u8(NVS_PROFILE_MODE, on as u8)?;
        Ok(())
    }

    /// 存過的排程 [招呼分鐘, 動畫分鐘, 開始小時, 結束小時]；沒存過回傳 None（用 device.env 的值）
    pub fn schedule(&self) -> Option<[u8; 4]> {
        self.nvs.get_u32(NVS_SCHEDULE).ok().flatten().map(u32::to_be_bytes)
    }

    fn set_schedule(&mut self, s: [u8; 4]) -> Result<()> {
        self.nvs.set_u32(NVS_SCHEDULE, u32::from_be_bytes(s))?;
        Ok(())
    }

    /// 開機連線用的候選清單：NVS 在前，再補上 device.env 裡 SSID 不重複的
    pub fn networks(&self, builtin: &[(&str, &str)]) -> Vec<Network> {
        let mut out: Vec<Network> =
            self.load().into_iter().map(|s| Network { ssid: s.ssid, password: s.password }).collect();
        for (ssid, pw) in builtin {
            if !out.iter().any(|n| n.ssid.trim() == ssid.trim()) {
                out.push(Network { ssid: ssid.to_string(), password: pw.to_string() });
            }
        }
        out
    }
}

pub struct Ctl {
    pub token: &'static str,
    pub store: Store,
    pub wifi: Arc<Mutex<BlockingWifi<EspWifi<'static>>>>,
    pub builtin: &'static [(&'static str, &'static str)],
    pub shared: Arc<Shared>,
    pub ui: Ui,
    pub trigger: std::sync::mpsc::Sender<crate::Trigger>,
}

pub fn spawn(mut ctl: Ctl) -> Result<()> {
    let listener = TcpListener::bind(("0.0.0.0", PORT))?;
    std::thread::Builder::new().name("ctl".into()).stack_size(5 * 1024).spawn(move || {
        for stream in listener.incoming().flatten() {
            info!("指令連線：{:?}", stream.peer_addr());
            if let Err(e) = ctl.serve(stream) {
                warn!("指令連線結束：{e}");
            }
            // SAFETY: 查詢目前 task 的 stack 剩餘最小值（bytes）
            info!("[stack] 指令執行緒剩餘最少 {} bytes", unsafe { sys::uxTaskGetStackHighWaterMark(core::ptr::null_mut()) });
        }
    })?;
    info!("Wi-Fi 指令介面在 TCP {PORT} 埠等待");
    Ok(())
}

impl Ctl {
    fn serve(&mut self, stream: TcpStream) -> Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(120)))?;
        // ESP-IDF 的 socket 不支援 dup（try_clone 會回 ENOSYS），讀寫共用同一個 stream 的參考
        let mut out = &stream;
        let mut reader = BufReader::new(&stream);
        let mut line = String::new();

        let mut authed = false;
        loop {
            line.clear();
            // 單行上限 LINE_CAP（4 KB，容得下一段動畫 JSON），避免對方送超長資料吃光記憶體
            if (&mut reader).take(LINE_CAP).read_line(&mut line)? == 0 {
                return Ok(());
            }
            let req: Value = match serde_json::from_str(line.trim()) {
                Ok(v) => v,
                Err(_) => {
                    reply(&mut out, &json!({"ok": false, "error": "不是 JSON"}))?;
                    continue;
                }
            };
            let cmd = req["cmd"].as_str().unwrap_or("");
            if !authed {
                if cmd == "auth" && req["token"].as_str() == Some(self.token) {
                    authed = true;
                    reply(&mut out, &json!({"ok": true}))?;
                    continue;
                }
                warn!("指令連線驗證失敗");
                std::thread::sleep(Duration::from_secs(1));
                reply(&mut out, &json!({"ok": false, "error": "驗證失敗"}))?;
                return Ok(());
            }
            let res = self.handle(cmd, &req).unwrap_or_else(|e| json!({"ok": false, "error": e.to_string()}));
            reply(&mut out, &res)?;
            if res["reboot"].as_bool() == Some(true) {
                std::thread::sleep(Duration::from_millis(500));
                info!("依指令重新開機");
                // SAFETY: 重新開機，不會返回
                unsafe { sys::esp_restart() };
            }
        }
    }

    fn handle(&mut self, cmd: &str, req: &Value) -> Result<Value> {
        let mut list = self.store.load();
        Ok(match cmd {
            "status" => {
                let ip = self.wifi.lock().unwrap().wifi().sta_netif().get_ip_info().map(|i| i.ip.to_string()).ok();
                // SAFETY: 純查詢
                let (free, min) = unsafe { (sys::esp_get_free_heap_size(), sys::esp_get_minimum_free_heap_size()) };
                json!({
                    "ok": true,
                    "version": env!("CARGO_PKG_VERSION"),
                    "ip": ip,
                    "ssid": self.shared.ssid.trim(),
                    "rssi": tools::wifi_rssi(),
                    "volume": self.shared.volume.load(Relaxed),
                    "free_heap": free,
                    "min_heap": min,
                    "uptime_s": now_ms() / 1000,
                    "standby": self.shared.standby.load(Relaxed),
                    "cloud_memory": if crate::profile::configured() { json!(crate::profile::enabled()) } else { json!("未設定") },
                    "schedule": schedule_json(),
                })
            }
            // 招呼與待機動畫的間隔（分鐘，0 = 關閉）與時段（台灣時間，開始小時含、結束小時不含），存在 NVS
            "schedule" => {
                let cur = crate::schedule::get();
                let pick = |k: &str, old: u8, max: u64| -> Result<u8> {
                    match req[k].as_u64() {
                        None => Ok(old),
                        Some(v) if v <= max => Ok(v as u8),
                        Some(v) => bail!("{k} 超出範圍：{v}（最大 {max}）"),
                    }
                };
                let s = [
                    pick("greet_minutes", cur[0], 240)?,
                    pick("anim_minutes", cur[1], 240)?,
                    pick("start", cur[2], 24)?,
                    pick("end", cur[3], 24)?,
                ];
                crate::schedule::set(s);
                self.store.set_schedule(s)?;
                json!({"ok": true, "schedule": schedule_json()})
            }
            "wifi.list" => json!({
                "ok": true,
                "connected": self.shared.ssid.trim(),
                "saved": list.iter().map(|s| s.ssid.as_str()).collect::<Vec<_>>(),
                "builtin": self.builtin.iter().map(|(s, _)| *s).collect::<Vec<_>>(),
            }),
            "wifi.add" => {
                let net = parse_network(req)?;
                match list.iter().position(|s| s.ssid.trim() == net.ssid.trim()) {
                    Some(i) => list[i].password = net.password,
                    None if list.len() >= MAX_SAVED => bail!("已存滿 {MAX_SAVED} 組，先刪除一組"),
                    None => list.push(net),
                }
                self.store.save(&list)?;
                json!({"ok": true, "saved": list.iter().map(|s| s.ssid.as_str()).collect::<Vec<_>>()})
            }
            "wifi.remove" => {
                let ssid = req["ssid"].as_str().unwrap_or("");
                let before = list.len();
                list.retain(|s| s.ssid.trim() != ssid.trim());
                if list.len() == before {
                    bail!("清單裡沒有 {ssid}");
                }
                self.store.save(&list)?;
                json!({"ok": true, "saved": list.iter().map(|s| s.ssid.as_str()).collect::<Vec<_>>()})
            }
            "wifi.set" => {
                let Some(arr) = req["networks"].as_array() else { bail!("缺少 networks") };
                if arr.len() > MAX_SAVED {
                    bail!("最多 {MAX_SAVED} 組");
                }
                let list = arr.iter().map(parse_network).collect::<Result<Vec<_>>>()?;
                self.store.save(&list)?;
                json!({"ok": true, "saved": list.iter().map(|s| s.ssid.as_str()).collect::<Vec<_>>()})
            }
            "wifi.scan" => {
                // 掃描會短暫中斷連線上的收發，對話中不做
                if !self.shared.standby.load(Relaxed) {
                    bail!("對話中不能掃描，請稍後再試");
                }
                let aps = self.wifi.lock().unwrap().scan()?;
                let mut aps: Vec<_> = aps.iter().map(|a| (a.ssid.to_string(), a.signal_strength, a.channel)).collect();
                aps.sort_by_key(|a| std::cmp::Reverse(a.1));
                aps.dedup_by(|a, b| a.0 == b.0);
                json!({"ok": true, "aps": aps.iter().map(|(s, r, c)| json!({"ssid": s, "rssi": r, "channel": c})).collect::<Vec<_>>()})
            }
            // 截圖：最後一次送上螢幕的 1 KB 畫面（頁面排列：第 p 頁第 x 欄一個 byte，bit n 是 y = p*8+n）
            "screen.dump" => {
                let fb = *display::SNAPSHOT.lock().unwrap();
                json!({"ok": true, "width": display::WIDTH, "height": display::HEIGHT, "layout": "ssd1306-page", "fb": B64.encode(fb)})
            }
            // 截圖用：切到指定畫面（待機時用，對話中會被對話流程蓋掉）
            "screen.show" => {
                let name = req["name"].as_str().unwrap_or("");
                let Some(screen) = Screen::from_name(name) else { bail!("不認得的畫面 {name}") };
                self.ui.show(screen);
                json!({"ok": true})
            }
            // 喇叭音量 0 到 120（100 以上是數位加強）；重開機回到 device.env 的 SPEAKER_VOLUME
            "volume" => {
                let v = req["value"].as_i64().ok_or_else(|| anyhow::anyhow!("缺少 value（0 到 120）"))? as i32;
                let v = crate::audio::set_volume(v);
                self.shared.volume.store(v, Relaxed);
                json!({"ok": true, "volume": v})
            }
            // 雲端記憶開關：關掉時對話只用韌體內建的指示與個性，也不提供 memory 工具
            "profile.mode" => {
                if !crate::profile::configured() {
                    bail!("沒有設定 PROFILE_URL");
                }
                let on = req["on"].as_bool().ok_or_else(|| anyhow::anyhow!("缺少 on（true 或 false）"))?;
                self.store.set_profile_mode(on)?;
                crate::profile::MODE_ON.store(on, Relaxed);
                if on {
                    let _ = self.shared.net.send(tools::NetJob::RefreshProfile);
                }
                json!({"ok": true, "cloud_memory": on, "message": "下一次對話開始生效"})
            }
            // 家人在手機上改了試算表後，立刻重新讀雲端個性與記憶
            "profile.refresh" => {
                if !crate::profile::enabled() {
                    bail!("沒有設定 PROFILE_URL");
                }
                let _ = self.shared.net.send(tools::NetJob::RefreshProfile);
                json!({"ok": true, "message": "已排入，約 10 秒後生效"})
            }
            // 請模型畫一段動畫（idea 沒給就隨機挑主題）
            "anim" => {
                let idea = req["idea"].as_str().filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(crate::anim::random_idea);
                let _ = self.shared.net.send(tools::NetJob::Anim { idea, ui: self.ui.clone(), reply: None });
                json!({"ok": true, "message": "已排入，約 10 秒後在螢幕播放"})
            }
            // 直接播放一段動畫 JSON（格式同模型輸出），不呼叫模型
            "anim.play" => {
                let a = crate::anim::parse_json(&req["anim"].to_string())?;
                let out = json!({"ok": true, "title": a.title, "frames": a.frames.len()});
                self.ui.play(a);
                out
            }
            // 立刻做一次待機招呼（測試台詞）；對話中不做
            "greet" => {
                if !self.shared.standby.load(Relaxed) {
                    bail!("對話中，稍後再試");
                }
                let _ = self.trigger.send(crate::Trigger::Greet);
                json!({"ok": true})
            }
            // 新清單在開機時才生效：重新開機時會掃描並挑訊號最強的一組
            "wifi.apply" | "reboot" => json!({"ok": true, "reboot": true}),
            _ => bail!("不認得的指令 {cmd}"),
        })
    }
}

fn parse_network(v: &Value) -> Result<Saved> {
    let ssid = v["ssid"].as_str().unwrap_or("");
    let password = v["password"].as_str().unwrap_or("");
    if ssid.is_empty() || ssid.len() > 32 {
        bail!("SSID 長度要在 1 到 32 bytes");
    }
    if !password.is_empty() && !(8..=63).contains(&password.len()) {
        bail!("密碼長度要在 8 到 63 bytes（開放網路留空）");
    }
    Ok(Saved { ssid: ssid.into(), password: password.into() })
}

fn reply(out: &mut &TcpStream, v: &Value) -> Result<()> {
    let mut s = v.to_string();
    s.push('\n');
    out.write_all(s.as_bytes())?;
    Ok(())
}

fn schedule_json() -> serde_json::Value {
    let s = crate::schedule::get();
    json!({"greet_minutes": s[0], "anim_minutes": s[1], "start": s[2], "end": s[3]})
}
