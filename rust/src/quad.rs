//! 四足機器人轉達：模型呼叫 quad_control 工具，亮亮把參數轉成一行 JSON 送到四足機器人的
//! 指令介面（TCP 9001），回應原樣回填給模型。協定見 wicanr2/4quad_robot 的 docs/03-liangliang-relay.md。
//!
//! 在對話迴圈裡直接處理：四足機器人收到指令就回應，不等動作做完，通常幾十到幾百毫秒。
//! 不排進常駐網路執行緒，否則畫動畫（20 到 30 秒）時「停下來」會被延後。
//! 解析到的位址記下來重用，`quad.local` 只在第一次與連線失敗後重新查（lwIP 的 mDNS 查詢）。

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    sync::Mutex,
    time::Duration,
};

use log::{info, warn};
use serde_json::{json, Value};

pub const PORT: u16 = 9001;
const CONNECT_TIMEOUT: Duration = Duration::from_millis(2500);
const IO_TIMEOUT: Duration = Duration::from_millis(2000);
/// 回應一行的上限。status 約 400 bytes
const LINE_CAP: u64 = 2048;
/// 沒說幾步時的步態週期數，與四足機器人的預設相同
const DEFAULT_STEPS: i64 = 2;

static ADDR: Mutex<Option<SocketAddr>> = Mutex::new(None);

pub const ACTIONS: [&str; 15] = [
    "forward", "backward", "turn_left", "turn_right", "dance", "hello", "wave_hand", "push_up", "up_down",
    "moonwalk", "hide", "scared", "home", "stop", "status",
];

/// 給 Realtime 模型的工具定義
pub fn definition() -> Value {
    json!({
        "type": "function",
        "name": "quad_control",
        "description": "控制四足機器人。主人要它走路、轉彎、跳舞、打招呼、停下來，或問它在做什麼時，立刻呼叫，呼叫前不要先說話，回傳後再用一句話回覆。動作排隊執行，回傳時才剛開始做，不會等做完；要它停就用 stop",
        "parameters": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ACTIONS},
                "steps": {"type": "integer", "minimum": 1, "maximum": 6, "description": "步態週期數，主人沒說就用 2"}
            },
            "required": ["action"]
        }
    })
}

/// 工具參數 → 指令介面的一行 JSON。與 4quad_robot 的 tools/liangliang_sim.py `tool_call_to_command` 相同
pub fn to_command(arguments: &str) -> Result<Value, String> {
    let args: Value = serde_json::from_str(arguments).map_err(|_| "參數不是 JSON".to_string())?;
    let action = args["action"].as_str().ok_or_else(|| "缺少 action".to_string())?;
    Ok(match action {
        "stop" => json!({"cmd": "stop"}),
        "status" => json!({"cmd": "status"}),
        // 不認得的名稱照樣送出，由四足機器人回 unknown action 與可用清單
        _ => json!({"cmd": "action", "name": action, "steps": args["steps"].as_i64().unwrap_or(DEFAULT_STEPS)}),
    })
}

/// 送一個工具呼叫，回傳要回填給模型的 JSON 字串
pub fn call(host: &str, token: &str, arguments: &str) -> String {
    let cmd = match to_command(arguments) {
        Ok(c) => c,
        Err(e) => return json!({"error": e}).to_string(),
    };
    let t0 = std::time::Instant::now();
    match send(host, token, &cmd) {
        Ok(r) => {
            info!("四足機器人 {cmd} → {r}，{} ms", t0.elapsed().as_millis());
            r.to_string()
        }
        Err(e) => {
            warn!("四足機器人沒有回應：{e}");
            *ADDR.lock().unwrap() = None;
            json!({"error": "四足機器人沒有回應，請跟主人說它可能沒開機，或不在同一個 Wi-Fi"}).to_string()
        }
    }
}

fn resolve(host: &str) -> Result<SocketAddr, String> {
    if let Some(a) = *ADDR.lock().unwrap() {
        return Ok(a);
    }
    let a = (host, PORT)
        .to_socket_addrs()
        .map_err(|e| format!("解析 {host} 失敗：{e}"))?
        .find(SocketAddr::is_ipv4)
        .ok_or_else(|| format!("解析不到 {host}"))?;
    info!("四足機器人 {host} → {a}");
    *ADDR.lock().unwrap() = Some(a);
    Ok(a)
}

fn read_line(reader: &mut BufReader<&TcpStream>) -> Result<Value, String> {
    let mut line = String::new();
    let n = reader.take(LINE_CAP).read_line(&mut line).map_err(|e| format!("讀取失敗：{e}"))?;
    if n == 0 {
        return Err("連線被關閉".into());
    }
    serde_json::from_str(line.trim()).map_err(|_| "回應不是 JSON".into())
}

fn send(host: &str, token: &str, cmd: &Value) -> Result<Value, String> {
    let addr = resolve(host)?;
    let stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).map_err(|e| format!("連不上 {addr}：{e}"))?;
    stream.set_read_timeout(Some(IO_TIMEOUT)).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(IO_TIMEOUT)).map_err(|e| e.to_string())?;
    // 預設 8 KB 緩衝對 C3 太大
    let mut reader = BufReader::with_capacity(512, &stream);
    (&stream)
        .write_all(format!("{}\n", json!({"cmd": "auth", "token": token})).as_bytes())
        .map_err(|e| format!("送出失敗：{e}"))?;
    let auth = read_line(&mut reader)?;
    if auth["ok"] != true {
        return Err("token 不對".into());
    }
    (&stream).write_all(format!("{cmd}\n").as_bytes()).map_err(|e| format!("送出失敗：{e}"))?;
    read_line(&mut reader)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn converts_like_the_simulator() {
        assert_eq!(to_command(r#"{"action":"stop"}"#).unwrap(), json!({"cmd": "stop"}));
        assert_eq!(to_command(r#"{"action":"status"}"#).unwrap(), json!({"cmd": "status"}));
        assert_eq!(
            to_command(r#"{"action":"forward","steps":3}"#).unwrap(),
            json!({"cmd": "action", "name": "forward", "steps": 3})
        );
        assert_eq!(
            to_command(r#"{"action":"hello"}"#).unwrap(),
            json!({"cmd": "action", "name": "hello", "steps": 2})
        );
        assert_eq!(to_command(r#"{"steps":3}"#).unwrap_err(), "缺少 action");
        assert_eq!(to_command("nope").unwrap_err(), "參數不是 JSON");
    }

    /// 假的四足機器人：檢查 auth，收到的指令原樣包在回應裡
    fn fake_quad(token: &'static str, conns: usize) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming().take(conns) {
                let s = s.unwrap();
                let mut r = BufReader::new(&s);
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let a: Value = serde_json::from_str(&line).unwrap();
                if a["token"] != token {
                    (&s).write_all(b"{\"ok\": false, \"error\": \"auth\"}\n").unwrap();
                    continue;
                }
                (&s).write_all(b"{\"ok\": true, \"auth\": true}\n").unwrap();
                line.clear();
                r.read_line(&mut line).unwrap();
                let c: Value = serde_json::from_str(&line).unwrap();
                (&s).write_all(format!("{}\n", json!({"ok": true, "got": c})).as_bytes()).unwrap();
            }
        });
        port
    }

    #[test]
    fn round_trip_with_fake_quad() {
        let port = fake_quad("t0k", 2);
        *ADDR.lock().unwrap() = Some(SocketAddr::from(([127, 0, 0, 1], port)));
        let out: Value = serde_json::from_str(&call("ignored", "t0k", r#"{"action":"dance","steps":4}"#)).unwrap();
        assert_eq!(out["got"], json!({"cmd": "action", "name": "dance", "steps": 4}));
        // 位址沿用快取
        let out: Value = serde_json::from_str(&call("ignored", "t0k", r#"{"action":"stop"}"#)).unwrap();
        assert_eq!(out["got"], json!({"cmd": "stop"}));

        // token 錯誤：回錯誤給模型，並清掉快取
        let port = fake_quad("t0k", 1);
        *ADDR.lock().unwrap() = Some(SocketAddr::from(([127, 0, 0, 1], port)));
        let out: Value = serde_json::from_str(&call("ignored", "wrong", r#"{"action":"stop"}"#)).unwrap();
        assert!(out["error"].as_str().unwrap().contains("沒有回應"));
        assert!(ADDR.lock().unwrap().is_none());

        // 沒人聽的埠：連不上，回錯誤
        let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        *ADDR.lock().unwrap() = Some(SocketAddr::from(([127, 0, 0, 1], free)));
        let out: Value = serde_json::from_str(&call("ignored", "t0k", r#"{"action":"stop"}"#)).unwrap();
        assert!(out["error"].is_string());
    }

    #[test]
    fn tool_enum_matches_quad_whitelist() {
        // 四足機器人的動作白名單（quad-core motion::Action）加上 stop、status
        let quad = [
            "forward", "backward", "turn_left", "turn_right", "dance", "front_back", "moonwalk", "up_down",
            "push_up", "wave_hand", "hide", "hello", "scared", "home",
        ];
        for a in ACTIONS {
            assert!(quad.contains(&a) || a == "stop" || a == "status", "{a}");
        }
    }
}
