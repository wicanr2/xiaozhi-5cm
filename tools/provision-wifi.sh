#!/usr/bin/env bash
# 主機暫時連上裝置配網熱點，把 Wi-Fi 帳密送進去，完成後切回原網路。
# 讀 server/.env 的 WIFI_SSID（預設 " asus-1066f"，開頭有空白）與 WIFI_PASSWORD。
# 用法: tools/provision-wifi.sh [裝置熱點 SSID]
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
set -a; source "$ROOT/server/.env"; set +a
AP=${1:-Xiaozhi-XXXX}
IFACE=${IFACE:-wlp9s0f0}
SSID=${WIFI_SSID:-" asus-1066f"}
: "${WIFI_PASSWORD:?server/.env 缺 WIFI_PASSWORD}"
HOME_CON=$(nmcli -t -f GENERAL.CONNECTION dev show "$IFACE" | cut -d: -f2-)

restore() {
  nmcli con delete "$AP" >/dev/null 2>&1 || true
  nmcli con up "$HOME_CON" >/dev/null 2>&1 || true
  echo "主機網路: $(nmcli -t -f GENERAL.CONNECTION dev show "$IFACE" | cut -d: -f2-)"
}
trap restore EXIT

for _ in 1 2 3 4 5; do
  nmcli -t -f SSID dev wifi list --rescan yes | grep -qx "$AP" && break
done
nmcli dev wifi connect "$AP" ifname "$IFACE" >/dev/null
SCAN=$(curl -s -m 20 http://192.168.4.1/scan || true)
# 路由器 SSID 可能帶前後空白（asus-1066f 實際是 " asus-1066f"），以裝置掃描到的原字串為準
MATCH=$(jq -r --arg want "$SSID" \
  'def t: gsub("^\\s+|\\s+$"; ""); [.aps[].ssid | select(t == ($want|t))][0] // empty' <<<"$SCAN" 2>/dev/null || true)
if [[ -n "$MATCH" ]]; then SSID=$MATCH; else echo "警告: 裝置掃描清單沒有 [$SSID]，照原值送出" >&2; fi
echo "送出 SSID: [$SSID]"
jq -nc --arg ssid "$SSID" --arg password "$WIFI_PASSWORD" '{ssid: $ssid, password: $password}' \
  | curl -s -m 20 -H 'Content-Type: application/json' --data-binary @- http://192.168.4.1/submit
echo
