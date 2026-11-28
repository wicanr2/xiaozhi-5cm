#!/usr/bin/env bash
# 在 Docker 內訓練喚醒詞模型。原始資料唯讀掛載，只寫 assets/private/kws/model/，訓練時不開網路。
# 用法: tools/kws/train/run.sh [train.py 參數，例如 --quick]
set -euo pipefail
REPO="$(cd "$(dirname "$0")/../../.." && pwd)"
OUT="$REPO/assets/private/kws/model"
for d in "$REPO/tools/kws/train" "$REPO/assets/private/kws/synth" "$REPO/assets/private/kws/real"; do
  test -d "$d" || { echo "缺少目錄 $d"; exit 1; }
done
test -f "$REPO/tools/kws/synth.py" || { echo "缺少 synth.py"; exit 1; }
mkdir -p "$OUT"
LOG_MOUNT=()
if test -f "$REPO/build-kws-synth.log"; then
  LOG_MOUNT=(-v "$REPO/build-kws-synth.log:/src/build-kws-synth.log:ro")
fi
exec timeout "${KWS_TIMEOUT:-4h}" docker run --rm --network none \
  --user "$(id -u):$(id -g)" -e HOME=/tmp \
  --memory 8g --cpus 8 --pids-limit 1024 \
  --log-opt max-size=10m --log-opt max-file=3 \
  --name "xz5cm-kws-train-$$" \
  -v "$REPO/tools/kws/train:/work:ro" \
  -v "$REPO/tools/kws:/src/kws:ro" \
  "${LOG_MOUNT[@]}" \
  -v "$REPO/assets/private/kws/synth:/data/synth:ro" \
  -v "$REPO/assets/private/kws/real:/data/real:ro" \
  -v "$OUT:/out" \
  xz5cm-kws-train:1 \
  python train.py --synth /data/synth --real /data/real --synth-py /src/kws/synth.py \
    --synth-log /src/build-kws-synth.log --out /out --workers 8 "$@"
