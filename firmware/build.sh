#!/usr/bin/env bash
# 在 Docker 內以 ESP-IDF v6.1 編譯 xmini-c3-v3 韌體，OTA URL 指向自架 bridge。
# 用法: firmware/build.sh [OTA_URL]
#   預設 OTA_URL=http://<本機 wlp9s0f0 IP>:8003/xiaozhi/ota/
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
UPSTREAM_TAG=v2.5.2
IDF_IMAGE=espressif/idf:v6.1
BOARD_DIR=xmini/c3-v3
VARIANT=xmini-c3-v3

SRC="$ROOT/third_party/xiaozhi-esp32"
WORK="$ROOT/build/fw-src"
OUT="$ROOT/build/firmware"

if [[ ! -d "$SRC/.git" ]]; then
  git clone --depth 1 --branch "$UPSTREAM_TAG" https://github.com/78/xiaozhi-esp32.git "$SRC"
fi

HOST_IP=$(ip -4 -o addr show wlp9s0f0 2>/dev/null | awk '{print $4}' | cut -d/ -f1 || true)
OTA_URL=${1:-"http://${HOST_IP}:8003/xiaozhi/ota/"}
echo "OTA_URL=$OTA_URL"

# 複製上游到工作目錄（上游樹保持乾淨），再套用板子設定
mkdir -p "$WORK" "$OUT"
rsync -a --delete --exclude .git --exclude build --exclude managed_components --exclude .home "$SRC/" "$WORK/"
rm -rf "$WORK/build" "$WORK/sdkconfig"
python3 - "$WORK/main/boards/$BOARD_DIR/config.json" "$OTA_URL" <<'PY'
import json, sys
path, url = sys.argv[1], sys.argv[2]
cfg = json.load(open(path, encoding="utf-8"))
app = cfg["builds"][0]["sdkconfig_append"]
app[:] = [x for x in app if not x.startswith("CONFIG_OTA_URL=")]
app.append(f'CONFIG_OTA_URL="{url}"')
# 本機這顆 ESP32-C3 是內建 4 MB flash，上游 xmini-c3-v3 預設 16 MB。
# 出廠韌體用的就是上游 partitions/v2/4m.csv（見 docs/01-device-recon.md）。
for opt in ("CONFIG_ESPTOOLPY_FLASHSIZE_", "CONFIG_PARTITION_TABLE_CUSTOM_FILENAME="):
    app[:] = [x for x in app if not x.startswith(opt)]
app += ["CONFIG_ESPTOOLPY_FLASHSIZE_4MB=y",
        'CONFIG_PARTITION_TABLE_CUSTOM_FILENAME="partitions/v2/4m.csv"']
json.dump(cfg, open(path, "w", encoding="utf-8"), indent=4, ensure_ascii=False)
PY

timeout 3600 docker run --rm \
  --user "$(id -u):$(id -g)" -e HOME=/work/.home \
  --memory 8g --cpus 6 --pids-limit 2048 \
  --log-opt max-size=10m --log-opt max-file=3 \
  -v "$WORK":/work -w /work \
  "$IDF_IMAGE" bash -lc "mkdir -p /work/.home && source \$IDF_PATH/export.sh >/dev/null && python scripts/build.py $BOARD_DIR --name $VARIANT"

cp "$WORK/build/merged-binary.bin" "$OUT/xiaozhi-$VARIANT-$UPSTREAM_TAG.bin"
sha256sum "$OUT/xiaozhi-$VARIANT-$UPSTREAM_TAG.bin"
