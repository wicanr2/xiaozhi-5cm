//! 編譯時由 device.env 與 firmware/instructions.txt 產生 config.rs（金鑰、Wi-Fi），只存在 target/。
//! repo 根目錄由環境變數 XZ5CM_ROOT 指定（rust/build.sh 會設定），預設為上一層目錄。

use std::{env, fs, path::PathBuf};

fn parse_env(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim_end();
            if line.trim_start().starts_with('#') || !line.contains('=') {
                return None;
            }
            let (k, v) = line.split_once('=')?;
            let v = v.trim();
            let v = if v.len() >= 2
                && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\'')))
            {
                &v[1..v.len() - 1]
            } else {
                v
            };
            Some((k.trim().to_string(), v.to_string()))
        })
        .collect()
}

fn main() {
    embuild::espidf::sysenv::output();

    let root = PathBuf::from(env::var("XZ5CM_ROOT").unwrap_or_else(|_| "..".into()));
    let env_path = root.join("device.env");
    let instr_path = root.join("firmware/instructions.txt");
    let lines_path = root.join("firmware/idle_lines.txt");
    let soul_path = root.join("firmware/soul.md");
    println!("cargo:rerun-if-changed={}", env_path.display());
    println!("cargo:rerun-if-changed={}", instr_path.display());
    println!("cargo:rerun-if-changed={}", lines_path.display());
    println!("cargo:rerun-if-changed={}", soul_path.display());
    println!("cargo:rerun-if-env-changed=XZ5CM_ROOT");

    let text = fs::read_to_string(&env_path)
        .unwrap_or_else(|e| panic!("讀不到 {}：{e}（由 device.env.example 複製）", env_path.display()));
    let vars = parse_env(&text);
    let get = |k: &str| vars.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default();

    let key = get("OPENAI_API_KEY");
    assert!(key.starts_with("sk-") && !key.contains('請'), "device.env 的 OPENAI_API_KEY 未設定");
    let model = Some(get("OPENAI_REALTIME_MODEL")).filter(|s| !s.is_empty()).unwrap_or("gpt-realtime-2.1".into());
    let voice = Some(get("OPENAI_REALTIME_VOICE")).filter(|s| !s.is_empty()).unwrap_or("marin".into());
    // 下行語音格式：pcm24（24 kHz 16-bit，音質好、資料量大）或 pcmu（G.711 8 kHz）
    let output_pcm = get("OPENAI_OUTPUT_AUDIO") != "pcmu";
    let search_model = Some(get("OPENAI_SEARCH_MODEL")).filter(|s| !s.is_empty()).unwrap_or("gpt-5.5".into());
    // 待機多久主動招呼（分鐘，0 = 關閉）與允許的時段（台灣時間，起-迄小時）
    let idle_call: u32 = get("IDLE_CALL_MINUTES").parse().unwrap_or(20);
    let hours = get("ACTIVE_HOURS");
    let (h0, h1) = hours.split_once('-').and_then(|(a, b)| Some((a.trim().parse::<u32>().ok()?, b.trim().parse::<u32>().ok()?))).unwrap_or((8, 21));
    let mut instructions = fs::read_to_string(&instr_path).expect("讀不到 firmware/instructions.txt").trim().replace("{MODEL}", &model);
    // 基本個性（firmware/soul.md，公開版）；開雲端記憶時，試算表 soul 分頁的個性會接在後面並優先
    if let Ok(soul) = fs::read_to_string(&soul_path) {
        instructions.push_str("\n\n");
        instructions.push_str(soul.trim());
    }

    let mut wifi = Vec::new();
    for i in 1..=3 {
        let (ssid, pw) = (get(&format!("WIFI_{i}_SSID")), get(&format!("WIFI_{i}_PASSWORD")));
        if !ssid.is_empty() && !pw.is_empty() {
            wifi.push((ssid, pw));
        }
    }

    let mut out = String::from("// 由 build.rs 產生，含金鑰，勿進版控。\n");
    out += &format!("pub const OPENAI_API_KEY: &str = {key:?};\n");
    out += &format!("pub const OPENAI_MODEL: &str = {model:?};\n");
    out += &format!("pub const OPENAI_VOICE: &str = {voice:?};\n");
    out += &format!("pub const INSTRUCTIONS: &str = {instructions:?};\n");
    out += &format!("pub const OUTPUT_PCM24: bool = {output_pcm};\n");
    out += &format!("pub const SEARCH_MODEL: &str = {search_model:?};\n");
    // 動畫：編排模型與待機隨機動畫的間隔（分鐘，0 = 關閉）
    let anim_model = Some(get("ANIM_MODEL")).filter(|s| !s.is_empty()).unwrap_or("gpt-5.5".into());
    let anim_idle: u32 = get("ANIM_IDLE_MINUTES").parse().unwrap_or(30);
    out += &format!("pub const ANIM_MODEL: &str = {anim_model:?};\n");
    out += &format!("pub const ANIM_IDLE_MINUTES: u32 = {anim_idle};\n");
    out += &format!("pub const IDLE_CALL_MINUTES: u32 = {idle_call};\n");
    out += &format!("pub const ACTIVE_HOURS: (u32, u32) = ({h0}, {h1});\n");
    // 開機音量 0 到 120（100 以上是數位加強，見 audio.rs）
    let speaker_volume: i32 = get("SPEAKER_VOLUME").parse().unwrap_or(110);
    out += &format!("pub const SPEAKER_VOLUME: i32 = {speaker_volume};\n");
    // 喚醒詞門檻（0 到 255）。第二版模型（加入敲擊聲負樣本）建議 240，見 docs/06
    let kws_threshold: u8 = get("KWS_THRESHOLD").parse().unwrap_or(240);
    out += &format!("pub const KWS_THRESHOLD: u8 = {kws_threshold};\n");
    // 診斷：每次對話結束後列出 heap 區塊（tools/scripts/heapwalk_diff.py 比對）
    let heap_walk = get("HEAP_WALK") == "1";
    // 錄音埠（TCP 9000）：收集喚醒詞真人樣本時才開
    let record_port = get("RECORD_PORT") == "1";
    out += &format!("pub const RECORD_PORT: bool = {record_port};\n");
    out += &format!("pub const HEAP_WALK: bool = {heap_walk};\n");
    // Wi-Fi 指令介面的 token（空的就不啟動）與 mDNS 名稱
    let token = get("CONTROL_TOKEN");
    let hostname = Some(get("MDNS_HOSTNAME")).filter(|s| !s.is_empty()).unwrap_or("liangliang".into());
    out += &format!("pub const CONTROL_TOKEN: &str = {token:?};\n");
    out += &format!("pub const MDNS_HOSTNAME: &str = {hostname:?};\n");
    // 四足機器人轉達（quad_control 工具）：位址與指令介面 token，token 空的就不註冊工具
    let quad_host = Some(get("QUAD_HOST")).filter(|s| !s.is_empty()).unwrap_or("quad.local".into());
    out += &format!("pub const QUAD_HOST: &str = {quad_host:?};\n");
    out += &format!("pub const QUAD_TOKEN: &str = {:?};\n", get("QUAD_TOKEN"));
    // gpt-audio：清唱與待機招呼台詞（firmware/idle_lines.txt 一行一句，# 開頭是註解）
    let audio_model = Some(get("GPT_AUDIO_MODEL")).filter(|s| !s.is_empty()).unwrap_or("gpt-audio-1.5".into());
    out += &format!("pub const GPT_AUDIO_MODEL: &str = {audio_model:?};\n");
    // Realtime 裡的語音轉文字（只用在 log）：gpt-4o-mini-transcribe 2027-02-26 停用，預設 gpt-transcribe
    let transcribe = Some(get("OPENAI_TRANSCRIBE_MODEL")).filter(|s| !s.is_empty()).unwrap_or("gpt-transcribe".into());
    out += &format!("pub const TRANSCRIBE_MODEL: &str = {transcribe:?};\n");
    let lines: Vec<String> = fs::read_to_string(&lines_path)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(String::from)
        .collect();
    out += &format!("pub const IDLE_LINES: &[&str] = &{lines:?};\n");
    // 雲端個性與記憶（Google Apps Script 網頁服務網址與密碼），空的就不啟用
    out += &format!("pub const PROFILE_URL: &str = {:?};\n", get("PROFILE_URL"));
    out += &format!("pub const PROFILE_SECRET: &str = {:?};\n", get("PROFILE_SECRET"));
    out += "pub const WIFI: &[(&str, &str)] = &[\n";
    for (s, p) in &wifi {
        out += &format!("    ({s:?}, {p:?}),\n");
    }
    out += "];\n";
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::write(out_dir.join("config.rs"), out).unwrap();

    // OLED 點陣：build.sh 產生在 target/generated/；沒有就放空檔（程式會略過）
    for name in ["sun.raw", "family.raw", "kws.tflite", "glyphs.raw", "ear.raw", "talk.raw", "note.raw"] {
        let src = PathBuf::from("target/generated").join(name);
        println!("cargo:rerun-if-changed={}", src.display());
        let data = fs::read(&src).unwrap_or_default();
        fs::write(out_dir.join(name), data).unwrap();
    }
}
