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
    println!("cargo:rerun-if-changed={}", env_path.display());
    println!("cargo:rerun-if-changed={}", instr_path.display());
    println!("cargo:rerun-if-env-changed=XZ5CM_ROOT");

    let text = fs::read_to_string(&env_path)
        .unwrap_or_else(|e| panic!("讀不到 {}：{e}（由 device.env.example 複製）", env_path.display()));
    let vars = parse_env(&text);
    let get = |k: &str| vars.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default();

    let key = get("OPENAI_API_KEY");
    assert!(key.starts_with("sk-") && !key.contains('請'), "device.env 的 OPENAI_API_KEY 未設定");
    let model = Some(get("OPENAI_REALTIME_MODEL")).filter(|s| !s.is_empty()).unwrap_or("gpt-realtime-2.1".into());
    let voice = Some(get("OPENAI_REALTIME_VOICE")).filter(|s| !s.is_empty()).unwrap_or("marin".into());
    let instructions = fs::read_to_string(&instr_path).expect("讀不到 firmware/instructions.txt").trim().replace("{MODEL}", &model);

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
    out += "pub const WIFI: &[(&str, &str)] = &[\n";
    for (s, p) in &wifi {
        out += &format!("    ({s:?}, {p:?}),\n");
    }
    out += "];\n";
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("config.rs"), out).unwrap();
}
