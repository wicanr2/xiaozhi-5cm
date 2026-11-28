#!/usr/bin/env bash
# 在鎖版容器內編譯小又 Rust 韌體，輸出合併映像 target/xiaoyou-merged.bin。
# 用法: rust/build.sh [release|debug]
set -euo pipefail
cd "$(dirname "$0")"
PROFILE=${1:-release}
IMAGE=xz5cm-rust:nightly-2026-10-19
FLAG=$([[ "$PROFILE" == release ]] && echo --release || true)
mkdir -p target
test -f ../device.env || { echo "缺少 device.env（由 device.env.example 複製）" >&2; exit 1; }

# OLED 圖片：太陽圖示（repo 內）與全家福（assets/private/，不進版控，沒有就略過）
mkdir -p target/generated
img() {
  timeout 120 docker run --rm --network none --user "$(id -u):$(id -g)" \
    --memory 512m --cpus 1 --pids-limit 64 --log-opt max-size=10m --log-opt max-file=3 \
    -v "$(cd .. && pwd)/assets":/a:ro -v "$(cd .. && pwd)/tools/scripts":/s:ro -v "$PWD/target/generated":/out \
    xz5cm-imgtool:1 python -I /s/make_oled_image.py "$@"
}
img /a/oled/sun-icon.png sun 32 32 /out/sun.c /out/sun.png --mode threshold --threshold 128 --invert --contrast 1.0 --raw /out/sun.raw
rm -f target/generated/family.raw target/generated/kws.tflite
# 喚醒詞模型（訓練產出，私人資料訓練，不進版控）
if [[ -f ../assets/private/kws/model/nihao_liangliang.tflite ]]; then
  cp ../assets/private/kws/model/nihao_liangliang.tflite target/generated/kws.tflite
fi
if [[ -f ../assets/private/family.png ]]; then
  img /a/private/family.png family 64 64 /out/family.c /out/family.png \
    --channel B --mode threshold --threshold 110 --contrast 1.2 --raw /out/family.raw
fi
timeout 3600 docker run --rm \
  --user "$(id -u):$(id -g)" -e HOME=/work/target/.home -e CARGO_HOME=/work/target/.cargo-home \
  --memory 8g --cpus 6 --pids-limit 4096 --log-opt max-size=10m --log-opt max-file=3 \
  -v "$PWD":/work -v "$(cd .. && pwd)":/repo:ro -e XZ5CM_ROOT=/repo -w /work "$IMAGE" bash -lc "
    set -e
    cargo build $FLAG
    ELF=target/riscv32imc-esp-espidf/$PROFILE/xiaoyou
    espflash save-image --chip esp32c3 --merge --partition-table partitions.csv --flash-size 4mb \$ELF target/xiaoyou-merged.bin
    ls -l \$ELF target/xiaoyou-merged.bin"
sha256sum target/xiaoyou-merged.bin
