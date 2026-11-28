#!/usr/bin/env bash
# 在 Docker 內把 build/firmware/ 的 merged binary 燒進 /dev/ttyACM0。
# 用法: firmware/flash.sh [image.bin] [port]
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
IMG=${1:-"$ROOT/build/firmware/xiaozhi-xmini-c3-v3-v2.5.2.bin"}
PORT=${2:-/dev/ttyACM0}
test -f "$IMG" && test -c "$PORT"
DIR=$(dirname "$(realpath "$IMG")"); NAME=$(basename "$IMG")
sha256sum "$IMG"
# 序列埠監看容器（固定命名 xz5cm-serial）會佔住埠，燒錄前先停掉
docker stop -t 2 xz5cm-serial >/dev/null 2>&1 || true
timeout 300 docker run --rm --network none \
  --user "$(id -u):$(id -g)" --group-add dialout --device "$PORT" \
  --memory 512m --cpus 1 --pids-limit 64 \
  --log-opt max-size=10m --log-opt max-file=3 \
  -v "$DIR":/img:ro xz5cm-esptool:5.7.0 \
  esptool -p "$PORT" -b 460800 write-flash -z 0x0 "/img/$NAME"
