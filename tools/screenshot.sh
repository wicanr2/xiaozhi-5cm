#!/usr/bin/env bash
# 從亮亮的指令介面截取螢幕畫面（tools/screenshot.py），全家福預設遮掉。
# 用法: tools/screenshot.sh <輸出目錄> [--host liangliang.local|IP] [--keep-photo]
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
test -f "$ROOT/device.env" || { echo "缺少 device.env" >&2; exit 1; }
OUT=${1:?用法: tools/screenshot.sh <輸出目錄> [--host ...] [--keep-photo]}
shift
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
exec timeout 180 docker run --rm --network host \
  --user "$(id -u):$(id -g)" --memory 256m --cpus 1 --pids-limit 32 \
  --log-opt max-size=10m --log-opt max-file=3 \
  -v "$ROOT":/repo:ro -v "$OUT":/out xz5cm-fontgen:1 python -I /repo/tools/screenshot.py /out "$@"
