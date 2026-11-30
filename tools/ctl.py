"""亮亮的 Wi-Fi 指令介面客戶端（TCP 9001，一行一個 JSON）。由 tools/ctl.sh 在容器內執行。

用法: ctl.sh [--host 名稱.local 或 IP] <指令>
  status                 版本、IP、目前的 Wi-Fi、訊號、heap
  wifi list              存在裝置上的清單（saved）與編進韌體的清單（builtin）
  wifi scan              掃描附近的 AP（對話中不能掃描）
  wifi add <SSID>        新增或更新一組。密碼先找 device.env 裡同名的 WIFI_n，找不到就提示輸入
  wifi remove <SSID>     刪除一組
  wifi apply             重新開機，用新清單連線
  reboot                 重新開機
  volume <0-120>         喇叭音量，100 以上是數位加強（重開機回到 device.env 的 SPEAKER_VOLUME）
  anim [主題]            請模型畫一段動畫在螢幕播放（不給主題就隨機）
  schedule [招呼分鐘] [動畫分鐘] [開始小時] [結束小時]
                         招呼與待機動畫的間隔（0 = 關閉）與時段，例：schedule 20 30 8 22；不給參數就顯示目前設定
  anim-file <檔案.json>   直接播放一段動畫 JSON（格式同模型輸出，見 README「動態繪圖」）
  greet                  立刻做一次待機招呼（測試台詞），對話中不做
  profile refresh        立刻重新讀雲端個性與記憶（手機改了試算表之後）
  profile on|off         開關雲端記憶（存在裝置上，重開機也記得；下一次對話生效）
  screen show <名稱>     切換畫面：standby、listening、speaking、searching、singing、connecting、wifi、hello、error、netinfo

token 與預設主機名稱讀 device.env 的 CONTROL_TOKEN、MDNS_HOSTNAME。
主機名稱以 .local 結尾時，自己送 mDNS 查詢（224.0.0.251:5353）取得 IP。
"""
import argparse, getpass, json, socket, struct, sys

ENV_PATH = "/repo/device.env"
PORT = 9001


def load_env(path):
    out = {}
    for line in open(path, encoding="utf-8"):
        line = line.rstrip("\n")
        if line.lstrip().startswith("#") or "=" not in line:
            continue
        k, v = line.split("=", 1)
        v = v.strip()
        if len(v) >= 2 and v[0] == v[-1] and v[0] in "\"'":
            v = v[1:-1]
        out[k.strip()] = v
    return out


def skip_name(buf, i):
    while True:
        n = buf[i]
        if n == 0:
            return i + 1
        if n & 0xC0 == 0xC0:
            return i + 2
        i += 1 + n


def mdns_resolve(host, timeout=3.0):
    """送一個要求單播回覆的 mDNS A 記錄查詢，回傳 IPv4 字串"""
    q = struct.pack(">HHHHHH", 0, 0, 1, 0, 0, 0)
    for label in host.rstrip(".").split("."):
        q += bytes([len(label.encode())]) + label.encode()
    q += b"\x00" + struct.pack(">HH", 1, 0x8001)  # A、IN，最高位元要求單播回覆
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(timeout)
    s.sendto(q, ("224.0.0.251", 5353))
    try:
        while True:
            buf, _ = s.recvfrom(1500)
            _, flags, qd, an, ns, ar = struct.unpack(">HHHHHH", buf[:12])
            if not flags & 0x8000:
                continue
            i = 12
            for _ in range(qd):
                i = skip_name(buf, i) + 4
            for _ in range(an + ns + ar):
                i = skip_name(buf, i)
                rtype, _, _, rdlen = struct.unpack(">HHIH", buf[i:i + 10])
                i += 10
                if rtype == 1 and rdlen == 4:
                    return socket.inet_ntoa(buf[i:i + 4])
                i += rdlen
    except socket.timeout:
        sys.exit(f"mDNS 找不到 {host}：確認裝置已開機並連上同一個網路，或改用 --host <IP>")


class Conn:
    def __init__(self, ip, token):
        self.s = socket.create_connection((ip, PORT), timeout=30)
        self.f = self.s.makefile("rw", encoding="utf-8", newline="\n")
        r = self.call({"cmd": "auth", "token": token})
        if not r.get("ok"):
            sys.exit("驗證失敗：device.env 的 CONTROL_TOKEN 與燒進裝置的不同")

    def call(self, req):
        self.f.write(json.dumps(req, ensure_ascii=False) + "\n")
        self.f.flush()
        line = self.f.readline()
        if not line:
            sys.exit("裝置關閉了連線")
        return json.loads(line)


def main():
    env = load_env(ENV_PATH)
    ap = argparse.ArgumentParser(description="亮亮 Wi-Fi 指令介面")
    ap.add_argument("--host", default=env.get("MDNS_HOSTNAME", "liangliang") + ".local")
    ap.add_argument("args", nargs="+")
    a = ap.parse_args()
    token = env.get("CONTROL_TOKEN", "")
    if not token:
        sys.exit("device.env 沒有 CONTROL_TOKEN")

    ip = mdns_resolve(a.host) if a.host.endswith(".local") else a.host
    words = a.args
    if words == ["status"]:
        req = {"cmd": "status"}
    elif words == ["reboot"]:
        req = {"cmd": "reboot"}
    elif words[:1] == ["volume"] and len(words) == 2 and words[1].isdigit():
        req = {"cmd": "volume", "value": int(words[1])}
    elif words[:1] == ["anim"]:
        req = {"cmd": "anim", "idea": " ".join(words[1:])}
    elif words[:1] == ["schedule"] and all(w.isdigit() for w in words[1:]) and len(words) <= 5:
        keys = ["greet_minutes", "anim_minutes", "start", "end"]
        req = {"cmd": "schedule", **{k: int(v) for k, v in zip(keys, words[1:])}}
    elif words[:1] == ["anim-file"] and len(words) == 2:
        req = {"cmd": "anim.play", "anim": json.load(open(words[1], encoding="utf-8"))}
    elif words == ["greet"]:
        req = {"cmd": "greet"}
    elif words == ["profile", "refresh"]:
        req = {"cmd": "profile.refresh"}
    elif words[:1] == ["profile"] and len(words) == 2 and words[1] in ("on", "off"):
        req = {"cmd": "profile.mode", "on": words[1] == "on"}
    elif words[:2] == ["screen", "show"] and len(words) == 3:
        req = {"cmd": "screen.show", "name": words[2]}
    elif words[:1] == ["wifi"] and len(words) >= 2:
        sub = words[1]
        if sub in ("list", "scan", "apply") and len(words) == 2:
            req = {"cmd": f"wifi.{sub}"}
        elif sub == "remove" and len(words) == 3:
            req = {"cmd": "wifi.remove", "ssid": words[2]}
        elif sub == "add" and len(words) == 3:
            ssid = words[2]
            pw = next((env.get(f"WIFI_{n}_PASSWORD", "") for n in (1, 2, 3)
                       if env.get(f"WIFI_{n}_SSID", "").strip() == ssid.strip()), None)
            if pw is None:
                pw = getpass.getpass(f"{ssid} 的密碼（開放網路直接按 Enter）：")
            else:
                print(f"使用 device.env 裡 {ssid} 的密碼")
            req = {"cmd": "wifi.add", "ssid": ssid, "password": pw}
        else:
            sys.exit(__doc__)
    else:
        sys.exit(__doc__)

    print(f"連線 {a.host}（{ip}:{PORT}）")
    r = Conn(ip, token).call(req)
    print(json.dumps(r, ensure_ascii=False, indent=2))
    sys.exit(0 if r.get("ok") else 1)


if __name__ == "__main__":
    main()
