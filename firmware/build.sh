#!/usr/bin/env bash
# 在 Docker 內以 ESP-IDF v6.1 編譯 xmini-c3-v3 韌體，OTA URL 指向自架 bridge。
# 用法: [XZ5CM_MODE=realtime|bridge] firmware/build.sh [OTA_URL]
#   realtime（預設，需要 device.env）：裝置直連 OpenAI Realtime，不需要 bridge
#   bridge：走自架 bridge（除錯用），OTA_URL 預設 http://<本機 wlp9s0f0 IP>:8003/xiaozhi/ota/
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
for opt in ("CONFIG_ESPTOOLPY_FLASHSIZE_", "CONFIG_PARTITION_TABLE_CUSTOM_FILENAME=", "CONFIG_LANGUAGE_"):
    app[:] = [x for x in app if not x.startswith(opt)]
app += ["CONFIG_ESPTOOLPY_FLASHSIZE_4MB=y",
        'CONFIG_PARTITION_TABLE_CUSTOM_FILENAME="partitions/v2/4m.csv"',
        # 螢幕介面與提示音改繁體中文（上游 main/assets/locales/zh-TW）
        "CONFIG_LANGUAGE_ZH_CN=n", "CONFIG_LANGUAGE_ZH_TW=y"]
json.dump(cfg, open(path, "w", encoding="utf-8"), indent=4, ensure_ascii=False)
PY

# 套用本 repo 的韌體修改（firmware/patches/*.patch）與新增原始檔（firmware/src/）
for pf in "$ROOT"/firmware/patches/*.patch; do
  git -C "$WORK" apply --verbose "$pf"
done
cp -r "$ROOT/firmware/src/." "$WORK/"

# 產生 main/xz5cm_config.h（金鑰與 Wi-Fi 密碼只寫進 build/，不進版控）
MODE=${XZ5CM_MODE:-realtime}
if [[ -f "$ROOT/device.env" ]]; then
  timeout 60 docker run --rm --network none --user "$(id -u):$(id -g)" \
    --memory 256m --cpus 1 --pids-limit 64 --log-opt max-size=10m --log-opt max-file=3 \
    -v "$ROOT":/r:ro -v "$WORK/main":/out xz5cm-imgtool:1 \
    python -I /r/tools/scripts/gen_xz5cm_config.py /r/device.env /r/firmware/instructions.txt /out/xz5cm_config.h "$MODE"
elif [[ "$MODE" == "realtime" ]]; then
  echo "直連模式需要 device.env（由 device.env.example 複製）" >&2; exit 1
fi

# 產生 OLED 圖片：太陽圖示（repo 內）與全家福（assets/private/，不進版控，沒有就略過）
IMG_TOOL=xz5cm-imgtool:1
docker image inspect "$IMG_TOOL" >/dev/null 2>&1 || docker build -q -t "$IMG_TOOL" "$ROOT/tools/imgtool" >/dev/null
BOARD_SRC="$WORK/main/boards/$BOARD_DIR"
img() {
  timeout 120 docker run --rm --network none --user "$(id -u):$(id -g)" \
    --memory 512m --cpus 1 --pids-limit 64 --log-opt max-size=10m --log-opt max-file=3 \
    -v "$ROOT/assets":/a:ro -v "$ROOT/tools/scripts":/s:ro -v "$BOARD_SRC":/out \
    "$IMG_TOOL" python -I /s/make_oled_image.py "$@"
}
img /a/oled/sun-icon.png xz5cm_sun_icon 32 32 /out/xz5cm_sun_icon.c /tmp/p.png \
  --mode threshold --threshold 128 --invert --contrast 1.0
if [[ -f "$ROOT/assets/private/family.png" ]]; then
  img /a/private/family.png xz5cm_family_photo 64 64 /out/xz5cm_family_photo.c /tmp/p.png \
    --channel B --mode threshold --threshold 110 --contrast 1.2
else
  echo "沒有 assets/private/family.png，待命相框停用"
fi

timeout 3600 docker run --rm \
  --user "$(id -u):$(id -g)" -e HOME=/work/.home \
  --memory 8g --cpus 6 --pids-limit 2048 \
  --log-opt max-size=10m --log-opt max-file=3 \
  -v "$WORK":/work -w /work \
  "$IDF_IMAGE" bash -lc "mkdir -p /work/.home && source \$IDF_PATH/export.sh >/dev/null && python scripts/build.py $BOARD_DIR --name $VARIANT"

cp "$WORK/build/merged-binary.bin" "$OUT/xiaozhi-$VARIANT-$UPSTREAM_TAG.bin"
sha256sum "$OUT/xiaozhi-$VARIANT-$UPSTREAM_TAG.bin"
