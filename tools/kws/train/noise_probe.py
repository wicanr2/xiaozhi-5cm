"""量喚醒詞模型對敲擊聲（鍵盤）的誤觸發：合成打字聲，用裝置同一套特徵與判定規則（每 10 幀推論、連續 k 次）計數。

用法（xz5cm-kws-train 容器內）: noise_probe.py <model.tflite> [分鐘] [門檻,門檻...]
合成方式：一陣一陣地打字（每陣 3 到 12 鍵，鍵距 0.08 到 0.3 秒，陣與陣之間停 0.4 到 2.5 秒）；
每鍵是按下與放開兩聲高頻短脈衝（1 到 6 kHz，衰減 5 到 15 ms），加一聲低頻撞擊（150 到 400 Hz）；
空白鍵較重。底噪 -55 dBFS（接近機器人實測的 -55.2 dBFS）。音量分三級測。
"""
import sys
import numpy as np
from scipy.signal import butter, sosfilt

import features as F
from train import TFLiteScorer, detect, stream_windows

SR = F.SR
rng = np.random.default_rng(7)


def click(level_db, hf=True):
    n = int(0.04 * SR)
    t = np.arange(n) / SR
    if hf:
        sos = butter(4, [1000, 6000], btype="band", fs=SR, output="sos")
        x = sosfilt(sos, rng.standard_normal(n)) * np.exp(-t / rng.uniform(0.005, 0.015))
    else:
        f = rng.uniform(150, 400)
        x = np.sin(2 * np.pi * f * t) * np.exp(-t / rng.uniform(0.01, 0.03))
    x /= np.max(np.abs(x)) + 1e-9
    return x * 10 ** (level_db / 20)


def reverb(x, rt60):
    """指數衰減的雜訊脈衝響應，模擬房間回音（喇叭播放或桌面反射）"""
    n = int(rt60 * SR)
    t = np.arange(n) / SR
    ir = rng.standard_normal(n) * np.exp(-6.9 * t / rt60)
    ir[0] = 1.0
    ir /= np.sqrt(np.sum(ir ** 2))
    from scipy.signal import fftconvolve
    return fftconvolve(x, ir)[: len(x)]


def typing(minutes, level_db):
    n = int(minutes * 60 * SR)
    out = rng.standard_normal(n) * 10 ** (-55 / 20)
    t = 0.5
    while t < minutes * 60 - 1:
        for _ in range(rng.integers(3, 13)):
            lvl = level_db + rng.uniform(-4, 4)
            space = rng.random() < 0.15
            for dt, hf, extra in ((0.0, True, 0), (0.0, False, -6), (rng.uniform(0.04, 0.09), True, -4)):
                k = click(lvl + extra + (3 if space else 0), hf)
                i = int((t + dt) * SR)
                out[i:i + len(k)] += k[: max(0, min(len(k), n - i))]
            t += rng.uniform(0.08, 0.3)
        t += rng.uniform(0.4, 2.5)
    return np.clip(out, -1, 1)


HOP = 160            # 10 ms
GATE_WIN = 130       # 最近 1.3 秒
GATE_DB = 4.0        # 比底噪高幾 dB 算有聲（裝置端 kws.rs 同值）
FLOOR_UP = 0.02      # 底噪每幀最多上升 0.02 dB（每秒 2 dB），下降立即跟上


def gate_track(audio, run_min):
    """每 10 ms 一個布林值：最近 1.3 秒內有沒有連續 run_min 幀的有聲段（裝置端 kws.rs 用同一套規則）"""
    n = len(audio) // HOP
    fr = audio[: n * HOP].reshape(n, HOP)
    e = 10 * np.log10(np.mean(fr ** 2, axis=1) + 1e-12)
    floor, run = e[0], 0
    runs = np.zeros(n, np.int32)
    for i in range(n):
        floor = e[i] if e[i] < floor else floor + FLOOR_UP
        run = run + 1 if (e[i] > floor + GATE_DB and e[i] > -60) else 0
        runs[i] = run
    best = np.zeros(n, np.int32)
    from collections import deque
    dq = deque()
    for i in range(n):          # 滑動視窗最大值
        while dq and runs[dq[-1]] <= runs[i]:
            dq.pop()
        dq.append(i)
        if dq[0] <= i - GATE_WIN:
            dq.popleft()
        best[i] = runs[dq[0]]
    return best >= run_min


def gated_detect(scores, ends, thr, gate, k=3):
    ok = np.array([gate[min(len(gate) - 1, max(0, e // HOP - 1))] for e in ends])
    return detect(np.where(ok, scores, 0.0), ends, thr, k=k)


def positives(fe, scorer, paths, run_min, t_u8=204):
    import soundfile as sf
    from scipy.signal import resample_poly
    hit = hit_g = 0
    for p in paths:
        x, sr = sf.read(p, dtype="float32")
        if x.ndim > 1:
            x = x.mean(axis=1)
        if sr != SR:
            x = resample_poly(x, SR, sr).astype(np.float32)
        pad = rng.standard_normal(int(1.0 * SR)).astype(np.float32) * 10 ** (-55 / 20)
        a = np.concatenate([pad, x, pad, pad])
        feat = F.to_u16(fe.run(F.to_int16(a)))
        win, ends = stream_windows(feat)
        s = scorer(win)
        thr = (t_u8 - 0.5) / 255
        hit += bool(detect(s, ends, thr))
        hit_g += bool(gated_detect(s, ends, thr, gate_track(a, run_min)))
    return hit, hit_g, len(paths)


def main():
    model, minutes = sys.argv[1], float(sys.argv[2]) if len(sys.argv) > 2 else 10
    thrs = [int(t) for t in (sys.argv[3] if len(sys.argv) > 3 else "204,230").split(",")]
    import glob
    real = sorted(glob.glob("/data/real/dad/clips/*.wav"))
    synth = sorted(glob.glob("/data/synth/pos/*.wav"))[::4]
    scorer0 = TFLiteScorer(model)
    fe0 = F.Frontend()
    for t_u8 in thrs:
        h, hg, n = positives(fe0, scorer0, real, 15, t_u8)
        h2, hg2, n2 = positives(fe0, scorer0, synth, 15, t_u8)
        print(f"門檻 {t_u8}：真人 {h}/{n}（加 150 ms 檢查 {hg}/{n}）；合成 {h2}/{n2}（加檢查 {hg2}/{n2}）")
    scorer = TFLiteScorer(model)
    fe = F.Frontend()
    print(f"每一級合成 {minutes:.0f} 分鐘打字聲")
    for level, rt in ((-20, 0.0), (-12, 0.0), (-20, 0.4), (-12, 0.4), (-12, 0.8)):
        audio = typing(minutes, level)
        if rt:
            audio = np.clip(reverb(audio, rt), -1, 1)
        feat = F.to_u16(fe.run(F.to_int16(audio)))
        win, ends = stream_windows(feat)
        s = scorer(win)
        hours = len(audio) / SR / 3600
        row = []
        for t_u8 in thrs:
            thr = (t_u8 - 0.5) / 255
            for k in (3,):
                n = len(detect(s, ends, thr, k=k))
                row.append(f"{t_u8}:{n / hours:5.1f}")
                for run_min in (15,):
                    g = gate_track(audio, run_min)
                    ng = len(gated_detect(s, ends, thr, g, k=k))
                    row.append(f"加檢查{run_min * 10}ms:{ng / hours:5.1f}")
        u8 = np.round(s * 255).astype(int)
        print(f"音量 {level:+d} dBFS，回音 {rt} 秒：分數 p99={np.percentile(u8, 99):.0f} 最高={u8.max()}，超過 204 的視窗 {np.mean(u8 >= 204):.2%}")
        print("   每小時誤觸發（門檻/連續次數）：" + "  ".join(row))


main()
