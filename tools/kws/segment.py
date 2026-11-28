"""把一段連續錄音依能量切成單次發音（給喚醒詞訓練用）。
用法: segment.py <輸入.wav> <輸出目錄> [前綴]
規則：20 ms 一幀算 RMS（dB），門檻 = 底噪（第 20 百分位）+ 12 dB；
連續超過門檻 0.35 秒以上算一段，相距 0.25 秒內的段合併，前後各留 0.15 秒，最長 2.0 秒。"""
import os, sys
import numpy as np, soundfile as sf

src, out_dir = sys.argv[1], sys.argv[2]
prefix = sys.argv[3] if len(sys.argv) > 3 else os.path.splitext(os.path.basename(src))[0]
x, sr = sf.read(src, dtype="float32")
if x.ndim > 1:
    x = x.mean(axis=1)
hop = int(sr * 0.02)
n = len(x) // hop
rms = np.sqrt(np.mean(x[: n * hop].reshape(n, hop) ** 2, axis=1) + 1e-12)
db = 20 * np.log10(rms)
floor = np.percentile(db, 20)
active = db > floor + 12

segs, start = [], None
for i, a in enumerate(np.append(active, False)):
    if a and start is None:
        start = i
    elif not a and start is not None:
        segs.append([start, i]); start = None
merged = []
for s, e in segs:
    if merged and s - merged[-1][1] <= int(0.25 / 0.02):
        merged[-1][1] = e
    else:
        merged.append([s, e])
os.makedirs(out_dir, exist_ok=True)
kept = 0
for s, e in merged:
    dur = (e - s) * 0.02
    if dur < 0.35 or dur > 2.0:
        continue
    a = max(0, int((s * 0.02 - 0.15) * sr)); b = min(len(x), int((e * 0.02 + 0.15) * sr))
    kept += 1
    sf.write(os.path.join(out_dir, f"{prefix}-{kept:03d}.wav"), x[a:b], sr, subtype="PCM_16")
print(f"{src}: 底噪 {floor:.1f} dB，偵測 {len(merged)} 段，保留 {kept} 段（0.35 到 2.0 秒）")
