#!/usr/bin/env bash
# 在容器內執行亮亮的 Wi-Fi 指令介面客戶端（tools/ctl.py）。
# 用法: tools/ctl.sh [--host liangliang.local|IP] <指令>，指令列表見 tools/ctl.py 開頭
# 檔案參數（anim-file）以 repo 根目錄為基準，例如 docs/examples/anim-rocket.json
# 需要區網與 mDNS 多播，所以用 --network host；device.env 唯讀掛載，token 與密碼不出現在命令列。
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
test -f "$ROOT/device.env" || { echo "缺少 device.env" >&2; exit 1; }
TTY=$([[ -t 0 ]] && echo -t || true)
exec timeout 120 docker run --rm -i $TTY --network host \
  --user "$(id -u):$(id -g)" --memory 256m --cpus 1 --pids-limit 32 \
  --log-opt max-size=10m --log-opt max-file=3 \
  -v "$ROOT":/repo:ro -w /repo xz5cm-imgtool:1 python -I /repo/tools/ctl.py "$@"
