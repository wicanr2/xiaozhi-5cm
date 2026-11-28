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
