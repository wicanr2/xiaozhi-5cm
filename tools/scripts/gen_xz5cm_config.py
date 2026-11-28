"""由 device.env 與 firmware/instructions.txt 產生 main/xz5cm_config.h（含金鑰，只存在 build/）。

用法: gen_xz5cm_config.py <device.env> <instructions.txt> <輸出.h> <mode: realtime|bridge>
  realtime：直連 OpenAI，定義 XZ5CM_OPENAI_REALTIME 與金鑰
  bridge  ：只預載 Wi-Fi，仍走自架 bridge（除錯用）
"""
import sys

env_path, instr_path, out_path, mode = sys.argv[1:5]

def parse_env(path):
    env = {}
    for raw in open(path, encoding="utf-8"):
        line = raw.rstrip("\n")
        if not line.strip() or line.lstrip().startswith("#") or "=" not in line:
            continue
        k, v = line.split("=", 1)
        v = v.strip()
        if len(v) >= 2 and v[0] == v[-1] and v[0] in "\"'":
            v = v[1:-1]
        env[k.strip()] = v
    return env

def c_str(s):
    out = []
    for ch in s.encode("utf-8"):
        c = chr(ch)
        if c == "\\": out.append("\\\\")
        elif c == '"': out.append('\\"')
        elif c == "\n": out.append("\\n")
        elif 0x20 <= ch < 0x7F: out.append(c)
        else: out.append(f"\\{ch:03o}")
    return '"' + "".join(out) + '"'

env = parse_env(env_path)
wifi = []
for i in (1, 2, 3):
    ssid, pw = env.get(f"WIFI_{i}_SSID", ""), env.get(f"WIFI_{i}_PASSWORD", "")
    if ssid:
        if not pw:
            print(f"略過 WIFI_{i}（{ssid!r}）：沒有密碼", file=sys.stderr)
            continue
        wifi.append((ssid, pw))

lines = ["// 由 tools/scripts/gen_xz5cm_config.py 產生，含金鑰與 Wi-Fi 密碼，勿進版控。", "#pragma once", ""]
if mode == "realtime":
    key = env.get("OPENAI_API_KEY", "")
    if not key.startswith("sk-") or "請" in key:
        sys.exit("device.env 的 OPENAI_API_KEY 未設定")
    model = env.get("OPENAI_REALTIME_MODEL", "gpt-realtime-2.1")
    voice = env.get("OPENAI_REALTIME_VOICE", "marin")
    instr = open(instr_path, encoding="utf-8").read().strip().replace("{MODEL}", model)
    lines += ["#define XZ5CM_OPENAI_REALTIME 1",
              f"#define XZ5CM_OPENAI_API_KEY {c_str(key)}",
              f"#define XZ5CM_OPENAI_MODEL {c_str(model)}",
              f"#define XZ5CM_OPENAI_VOICE {c_str(voice)}",
              f"#define XZ5CM_INSTRUCTIONS {c_str(instr)}", ""]
lines.append(f"#define XZ5CM_WIFI_COUNT {len(wifi)}")
if wifi:
    lines += ["struct Xz5cmWifi { const char* ssid; const char* password; };",
              "static const Xz5cmWifi kXz5cmWifi[] = {"]
    lines += [f"    {{{c_str(s)}, {c_str(p)}}}," for s, p in wifi]
    lines.append("};")
open(out_path, "w", encoding="utf-8").write("\n".join(lines) + "\n")
print(f"xz5cm_config.h：mode={mode}，Wi-Fi {len(wifi)} 組：{[s for s, _ in wifi]}")
