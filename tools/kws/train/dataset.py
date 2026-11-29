"""資料：掃描合成與真人錄音、依聲線切分、資料增強、產生訓練視窗與串流測試音訊。

合成檔名是 synth.py 的 `{src}-{sha1(text|variant...)[:10]}.wav`，不含聲線。
這裡用 synth.py 的同一組清單把所有組合重算一次雜湊，反查每個檔案的聲線與文字，
才能依聲線切分 train/val/test，並統計每個易混淆詞的誤報。
"""
import ast, glob, hashlib, os, re
from dataclasses import dataclass

import numpy as np
import soundfile as sf
from scipy.signal import butter, fftconvolve, resample_poly, sosfilt

from features import HOP, N_FRAMES, SR, WIN

# 視窗涵蓋的樣本數：120 幀，最後一幀結束在音訊結尾
WINDOW_SAMPLES = HOP * (N_FRAMES - 1) + WIN          # 19520（1.22 秒）

# Edge 聲線清單沒寫在 synth.py 內（執行時向 Edge 查），取自 build-kws-synth.log 第一行
EDGE_VOICES_DEFAULT = ['zh-CN-XiaoxiaoNeural', 'zh-CN-XiaoyiNeural', 'zh-CN-YunjianNeural',
                       'zh-CN-YunxiNeural', 'zh-CN-YunxiaNeural', 'zh-CN-YunyangNeural',
                       'zh-TW-HsiaoChenNeural', 'zh-TW-YunJheNeural', 'zh-TW-HsiaoYuNeural']

# 依聲線切分（男女、台灣/大陸口音都分散到各組）
TEST_VOICES = {"edge:zh-TW-HsiaoYuNeural", "edge:zh-CN-YunjianNeural",
               "oai:nova", "oai:onyx", "oai:coral"}
VAL_VOICES = {"edge:zh-CN-XiaoyiNeural", "edge:zh-CN-YunyangNeural",
              "oai:shimmer", "oai:ash"}


@dataclass
class Clip:
    path: str
    kind: str        # pos / neg / speech
    voice: str       # edge:<v> / oai:<v> / real:<人> / unknown:<檔名>
    text: str
    split: str = ""
    audio: np.ndarray = None
    on: int = 0      # 語音起點（樣本）
    off: int = 0     # 語音終點（樣本，exclusive）


def synth_lists(synth_py):
    """用 ast 讀 synth.py 的常數清單（不執行它）。"""
    tree = ast.parse(open(synth_py, encoding="utf-8").read())
    out = {}
    for node in tree.body:
        if isinstance(node, ast.Assign) and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name):
            try:
                out[node.targets[0].id] = ast.literal_eval(node.value)
            except Exception:
                pass
    return out


def edge_voices_from_log(log_path):
    if log_path and os.path.exists(log_path):
        for line in open(log_path, encoding="utf-8", errors="replace"):
            m = re.match(r"Edge 中文聲線 \d+ (\[.*\])", line)
            if m:
                return ast.literal_eval(m.group(1))
    return EDGE_VOICES_DEFAULT


def _h(text, *variant):
    return hashlib.sha1("|".join([text, *variant]).encode()).hexdigest()[:10]


def hash_table(lists, edge_voices):
    texts = lists["POS"] + lists["NEG"] + lists["SPEECH"]
    styles = list(dict.fromkeys(lists["STYLES_POS"] + lists["STYLES_OTHER"]))
    rates = ["-20%", "-10%", "+0%", "+10%", "+20%"]
    pitches = ["-8Hz", "+0Hz", "+8Hz"]
    tab = {}
    for t in texts:
        for v in edge_voices:
            for r in rates:
                for p in pitches:
                    tab["edge-" + _h(t, v, r, p)] = ("edge:" + v, t)
        for v in lists["OPENAI_VOICES"]:
            for s in styles:
                tab["oai-" + _h(t, v, s)] = ("oai:" + v, t)
    return tab


def load_wav(path):
    x, sr = sf.read(path, dtype="float32", always_2d=True)
    x = x.mean(axis=1)
    if sr != SR:
        g = np.gcd(SR, sr)
        x = resample_poly(x, SR // g, sr // g).astype(np.float32)
    return x


def speech_bounds(x):
    """10 ms 幀能量，門檻 = max(峰值 - 35 dB, 底噪 + 10 dB)。"""
    n = len(x) // HOP
    if n < 3:
        return 0, len(x)
    e = 10 * np.log10(np.mean(x[:n * HOP].reshape(n, HOP) ** 2, axis=1) + 1e-10)
    thr = max(e.max() - 35, np.percentile(e, 10) + 10)
    idx = np.where(e > thr)[0]
    if len(idx) == 0:
        return 0, len(x)
    return int(idx[0] * HOP), int(min(len(x), (idx[-1] + 1) * HOP))


def scan(synth_dir, real_dir, synth_py, synth_log, real_split="auto", seed=1234):
    lists = synth_lists(synth_py)
    tab = hash_table(lists, edge_voices_from_log(synth_log))
    clips, unknown = [], 0
    for kind in ("pos", "neg", "speech"):
        for p in sorted(glob.glob(os.path.join(synth_dir, kind, "*.wav"))):
            stem = os.path.splitext(os.path.basename(p))[0]
            voice, text = tab.get(stem, (None, None))
            if voice is None:
                unknown += 1
                voice, text = "unknown:" + stem, "?"
            clips.append(Clip(p, kind, voice, text))
    for c in clips:
        if c.voice in TEST_VOICES:
            c.split = "test"
        elif c.voice in VAL_VOICES:
            c.split = "val"
        elif c.voice.startswith("unknown:"):
            # 反查不到（理論上不會發生）：用檔名雜湊固定分到某組
            r = int(hashlib.sha1(c.voice.encode()).hexdigest(), 16) % 10
            c.split = "test" if r < 2 else "val" if r < 4 else "train"
        else:
            c.split = "train"

    # 真人錄音：assets/private/kws/real/<人>/clips/*.wav，全部當正樣本
    real = {}
    for p in sorted(glob.glob(os.path.join(real_dir, "*", "clips", "*.wav"))):
        person = p.split(os.sep)[-3]
        real.setdefault(person, []).append(p)
    persons = sorted(real)
    mode = real_split
    if mode == "auto":
        mode = "person" if len(persons) >= 3 else "time"
    rng = np.random.RandomState(seed)
    if mode == "person" and persons:
        order = list(persons)
        rng.shuffle(order)
        n_test = max(1, len(order) // 5)
        n_val = max(1, len(order) // 5)
        pmap = {p: ("test" if i < n_test else "val" if i < n_test + n_val else "train")
                for i, p in enumerate(order)}
    for person in persons:
        files = real[person]
        if mode == "person":
            splits = [pmap[person]] * len(files)
        else:
            # 只有一兩個人時無法依人切分：同一人的片段依時間順序（檔名序）切，後 20% 當 test，其餘 train
            n_test = int(round(len(files) * 0.2))
            splits = ["train"] * (len(files) - n_test) + ["test"] * n_test
        for p, s in zip(files, splits):
            clips.append(Clip(p, "pos", "real:" + person, lists["POS"][0], s))

    for c in clips:
        c.audio = load_wav(c.path)
        c.on, c.off = speech_bounds(c.audio)
    info = {"unknown_voice_files": unknown, "real_split_mode": mode if persons else "none",
            "real_persons": {p: len(v) for p, v in real.items()}}
    return clips, info


# ---------------------------------------------------------------- 增強

def colored_noise(n, kind, rng):
    w = rng.randn(n)
    if kind == "white":
        return w
    spec = np.fft.rfft(w)
    f = np.arange(len(spec), dtype=np.float64)
    f[0] = 1.0
    spec = spec / (np.sqrt(f) if kind == "pink" else f)
    y = np.fft.irfft(spec, n)
    return y / (np.std(y) + 1e-9)


def _click(rng, hf):
    """一下敲擊：高頻短脈衝（按鍵、滑鼠）或低頻撞擊（鍵帽觸底、敲桌子）"""
    m = int(0.04 * SR)
    t = np.arange(m) / SR
    if hf:
        sos = butter(4, [rng.uniform(800, 1500), rng.uniform(4000, 7000)], btype="band", fs=SR, output="sos")
        x = sosfilt(sos, rng.randn(m)) * np.exp(-t / rng.uniform(0.004, 0.015))
    else:
        x = np.sin(2 * np.pi * rng.uniform(120, 400) * t) * np.exp(-t / rng.uniform(0.01, 0.03))
    return x / (np.max(np.abs(x)) + 1e-9)


def click_noise(n, rng):
    """敲擊聲背景：打字、敲桌子、滑鼠點擊，六成加房間回音。回傳 RMS 正規化的音訊。
    第一版模型沒看過敲擊聲，實測鍵盤聲每小時誤觸發數百次（tools/kws/train/noise_probe.py）。"""
    out = np.zeros(n, np.float64)
    style = rng.choice(["typing", "tap", "mouse"], p=[0.6, 0.25, 0.15])
    t = rng.uniform(0, 0.3)
    while t < n / SR:
        for _ in range(rng.randint(3, 14) if style == "typing" else rng.randint(1, 5)):
            parts = ((0.0, True, 1.0), (0.0, False, 0.5), (rng.uniform(0.04, 0.09), True, 0.6))
            if style == "tap":
                parts = ((0.0, rng.rand() < 0.3, 1.0),)
            for dt, hf, g in parts:
                k = _click(rng, hf) * g * 10 ** (rng.uniform(-4, 4) / 20)
                place(out, k, int((t + dt) * SR))
            t += rng.uniform(0.08, 0.3) if style == "typing" else rng.uniform(0.15, 0.6)
        t += rng.uniform(0.3, 2.0)
    if rng.rand() < 0.6:
        out = fftconvolve(out, random_rir(rng))[:n]
    return (out / (rms(out) + 1e-9)).astype(np.float32)


def rms(x):
    return float(np.sqrt(np.mean(x.astype(np.float64) ** 2) + 1e-12))


def time_stretch(x, rate, n_fft=512, hop=128):
    """相位聲碼器變速不變調。rate > 1 變快。"""
    if abs(rate - 1) < 1e-3 or len(x) < n_fft * 2:
        return x
    win = np.hanning(n_fft)
    pad = np.pad(x, (n_fft, n_fft))
    nfr = 1 + (len(pad) - n_fft) // hop
    fr = np.lib.stride_tricks.as_strided(pad, (nfr, n_fft), (pad.strides[0] * hop, pad.strides[0]))
    S = np.fft.rfft(fr * win, axis=1)
    steps = np.arange(0, nfr - 1, rate)
    omega = 2 * np.pi * hop * np.arange(S.shape[1]) / n_fft
    phase = np.angle(S[0])
    out = np.zeros(len(steps) * hop + n_fft)
    norm = np.zeros_like(out)
    for j, t in enumerate(steps):
        i = int(t); fr_ = t - i
        mag = (1 - fr_) * np.abs(S[i]) + fr_ * np.abs(S[i + 1])
        y = np.fft.irfft(mag * np.exp(1j * phase), n_fft) * win
        out[j * hop:j * hop + n_fft] += y
        norm[j * hop:j * hop + n_fft] += win ** 2
        dphi = np.angle(S[i + 1]) - np.angle(S[i]) - omega
        dphi -= 2 * np.pi * np.round(dphi / (2 * np.pi))
        phase = phase + omega + dphi
    out = out / np.maximum(norm, 1e-3)
    return out[n_fft:len(out) - n_fft].astype(np.float32)


def resample_factor(x, f):
    """以 f 倍速播放（長度 / f，音高 × f）。"""
    up, down = int(round(1000 / f)), 1000
    g = np.gcd(up, down)
    return resample_poly(x, up // g, down // g).astype(np.float32)


def random_rir(rng):
    rt60 = rng.uniform(0.15, 0.7)
    n = int(rt60 * SR)
    t = np.arange(n) / SR
    h = rng.randn(n) * np.exp(-6.9 * t / rt60)
    h[:int(0.002 * SR)] = 0
    h = h / (np.sqrt(np.sum(h ** 2)) + 1e-9) * rng.uniform(0.3, 1.0)
    h[0] = 1.0
    return h


def shrink_pauses(x, on, off, rng, max_gap=0.12):
    """把語音段內超過 max_gap 秒的停頓（如「你好，亮亮」的逗號）縮成 40 到 90 ms。"""
    n = len(x) // HOP
    e = 10 * np.log10(np.mean(x[:n * HOP].reshape(n, HOP) ** 2, axis=1) + 1e-10)
    thr = e[on // HOP:max(on // HOP + 1, off // HOP)].max() - 30
    low = e < thr
    keep = np.ones(len(x), bool)
    i, f0, f1 = on // HOP, on // HOP, off // HOP
    removed = 0
    while i < f1:
        if low[i]:
            j = i
            while j < f1 and low[j]:
                j += 1
            if (j - i) * HOP > max_gap * SR:
                target = int(rng.uniform(0.04, 0.09) * SR)
                mid = (i * HOP + j * HOP) // 2
                cut = (j - i) * HOP - target
                keep[mid - cut // 2:mid - cut // 2 + cut] = False
                removed += cut
            i = j
        else:
            i += 1
    return x[keep], on, off - removed


def fit_keyword(x, on, off, rng, max_rate=1.7):
    """正樣本必須整段放進 1.2 秒視窗：先縮停頓，仍超過 0.95 到 1.15 秒就變速壓短（不變調）。"""
    x, on, off = shrink_pauses(x, on, off, rng)
    dur = (off - on) / SR
    target = rng.uniform(0.95, 1.15)
    if dur > target:
        rate = min(max_rate, dur / target)
        n0 = len(x)
        x = time_stretch(x, rate)
        r = len(x) / n0
        on, off = int(on * r), min(len(x), int(off * r))
    return x, on, off


def augment_clip(c, rng, strength=1.0):
    """對單一語音片段做語速、音高、殘響。正樣本另外確保長度放得進視窗。回傳 (audio, on, off)。"""
    x = c.audio
    on, off = c.on, c.off
    # 先切掉多餘的前後靜音，保留 0.1 秒
    a = max(0, on - int(0.1 * SR)); b = min(len(x), off + int(0.1 * SR))
    x = x[a:b]; on -= a; off -= a
    n0 = len(x)
    if strength > 0:
        u = rng.rand()
        if u < 0.4:                                      # 語速（連帶音高），0.9 到 1.1 倍
            x = resample_factor(x, rng.uniform(0.9, 1.1))
        elif u < 0.6:                                    # 只變語速
            x = time_stretch(x, rng.uniform(0.9, 1.1))
        if rng.rand() < 0.3:                             # 音高 ±1.5 半音，長度不變
            f = 2 ** (rng.uniform(-1.5, 1.5) / 12)
            y = resample_factor(x, f)
            x = time_stretch(y, len(y) / max(1, len(x)))
        r = len(x) / n0
        on, off = int(on * r), int(off * r)
    if c.kind == "pos":
        x, on, off = fit_keyword(x, on, off, rng)
    if strength > 0:
        if rng.rand() < (0.1 if is_real(c) else 0.35):  # 殘響（真人錄音本身已有房間聲學，少加）
            x = fftconvolve(x, random_rir(rng))[:len(x) + int(0.15 * SR)].astype(np.float32)
    off = min(off, len(x))
    return x.astype(np.float32), on, off


def place(dst, src, pos):
    """把 src 疊到 dst 的 pos（可為負或超出），超出部分截掉。"""
    a = max(0, pos); b = min(len(dst), pos + len(src))
    if b > a:
        dst[a:b] += src[a - pos:b - pos]


def real_noise(n, rng, pieces):
    """從真實底噪片段隨機取段接成長 n（保留原始音量），接縫各做 10 ms 淡入淡出。"""
    out = np.zeros(n, np.float32)
    t, fade = 0, int(0.01 * SR)
    ramp = np.linspace(0, 1, fade, dtype=np.float32)
    while t < n:
        p = pieces[rng.randint(len(pieces))]
        a = rng.randint(0, max(1, len(p) - int(0.15 * SR)))
        seg = p[a:a + rng.randint(int(0.15 * SR), int(3 * SR))].copy()
        if len(seg) > 2 * fade:
            seg[:fade] *= ramp; seg[-fade:] *= ramp[::-1]
        place(out, seg, t)
        t += max(1, len(seg) - fade)
    return out


def make_background(n, rng, bgsrc, kind=None):
    """bgsrc: {"babble": [Clip], "noise": [真實底噪 ndarray]}。回傳 (bg, kind, native)。
    native=True 表示 bg 是真實底噪的原始音量（不做 RMS 正規化）。"""
    babble, noise = bgsrc.get("babble") or [], bgsrc.get("noise") or []
    if kind is None:
        if noise:
            kind = rng.choice(["white", "pink", "brown", "babble", "silence", "mix", "real", "realmix",
                               "clicks", "realclicks"],
                              p=[0.07, 0.1, 0.07, 0.15, 0.04, 0.08, 0.25, 0.08, 0.08, 0.08])
        else:
            kind = rng.choice(["white", "pink", "brown", "babble", "silence", "mix", "clicks"],
                              p=[0.13, 0.17, 0.13, 0.22, 0.08, 0.13, 0.14])
    if kind == "realclicks" and not noise:
        kind = "clicks"
    if kind == "clicks":
        return click_noise(n, rng), kind, False
    if kind == "realclicks":   # 真實底噪（原音量）+ 敲擊聲（比底噪高 6 到 30 dB）
        r = real_noise(n, rng, noise)
        return (r + click_noise(n, rng) * rms(r) * 10 ** (rng.uniform(6, 30) / 20)).astype(np.float32), kind, True
    if kind in ("real", "realmix") and not noise:
        kind = "pink"
    if kind == "silence":
        return np.zeros(n, np.float32), kind, False
    if kind in ("babble", "mix", "realmix") and babble:
        y = np.zeros(n, np.float32)
        for _ in range(rng.randint(1, 4)):
            pos = rng.randint(-SR, max(1, n))
            while pos < n:
                c = babble[rng.randint(len(babble))]
                s = c.audio[c.on:c.off] * rng.uniform(0.5, 1.0)
                place(y, s, pos)
                pos += len(s) + rng.randint(int(0.05 * SR), int(0.6 * SR))
        y = y / (rms(y) + 1e-9)
        if kind == "mix":
            y = y + colored_noise(n, rng.choice(["white", "pink", "brown"]), rng) * rng.uniform(0.2, 1.0)
            return (y / (rms(y) + 1e-9)).astype(np.float32), kind, False
        if kind == "realmix":   # 真實底噪（原音量）+ 遠處人聲（比底噪高 0 到 20 dB）
            r = real_noise(n, rng, noise)
            return (r + y * rms(r) * 10 ** (rng.uniform(0, 20) / 20)).astype(np.float32), kind, True
        return y.astype(np.float32), kind, False
    if kind in ("babble", "mix", "realmix"):
        kind = "pink"
    if kind == "real":
        return real_noise(n, rng, noise), kind, True
    return colored_noise(n, kind, rng).astype(np.float32), kind, False


def mic_chain(x, rng, p_band=0.8):
    """小喇叭小麥克風：高通約 150 Hz、低通 6 到 7.5 kHz。"""
    if rng.rand() < p_band:
        hp = butter(2, rng.uniform(120, 200), "highpass", fs=SR, output="sos")
        lp = butter(4, rng.uniform(6000, 7500), "lowpass", fs=SR, output="sos")
        x = sosfilt(lp, sosfilt(hp, x))
    return x.astype(np.float32)


def mix_window(fg_list, n, rng, bgsrc, clean=False, p_band=0.8):
    """組一段長 n 的音訊：背景 + 數個前景 (audio, pos, speech_rms[, gain])。
    前景音量 -38 到 -10 dBFS（以語音段 RMS 計）；給了 gain 就直接乘 gain（真人錄音保留原始音量用）。
    合成背景依 SNR 0 到 30 dB；真實底噪保留原始音量再乘 -6 到 +15 dB。最後過麥克風頻寬。"""
    out = np.zeros(n, np.float32)
    level = 10 ** (rng.uniform(-38, -10) / 20)
    for fg in fg_list:
        audio, pos, srms = fg[:3]
        gain = fg[3] if len(fg) > 3 and fg[3] is not None else (level / max(srms, 1e-6)) * rng.uniform(0.8, 1.2)
        place(out, audio * gain, pos)
    if clean:
        floor = colored_noise(n, "pink", rng) * 10 ** (-70 / 20)
        return np.clip(out + floor, -1, 1).astype(np.float32)
    bg, kind, native = make_background(n, rng, bgsrc)
    if kind != "silence":
        if native:
            bg_level = 10 ** (rng.uniform(-6, 15) / 20)
        elif fg_list:
            snr = rng.uniform(0, 30) if rng.rand() < 0.8 else rng.uniform(30, 50)
            bg_level = level / (10 ** (snr / 20))
        else:
            bg_level = 10 ** (rng.uniform(-60, -15) / 20)
        out += bg * bg_level
    out += colored_noise(n, "white", rng) * 10 ** (rng.uniform(-80, -60) / 20)   # 麥克風底噪
    out = mic_chain(out, rng, p_band)
    return np.clip(out, -1, 1).astype(np.float32)


def is_real(c):
    return c.voice.startswith("real:")


def real_gain(rng):
    """真人錄音（機器人麥克風）保留原始音量，再 -4 到 +8 dB（偏大時會削波，模擬近講）。"""
    return 10 ** (rng.uniform(-4, 8) / 20)


def gaps_from_recording(x, margin=0.15, min_len=0.15):
    """segment.py 的反向：20 ms 一幀算 RMS，門檻 = 第 20 百分位 + 12 dB；
    凡超過門檻的幀（不論長短，比 segment 只認 ≥ 0.35 秒的段更嚴）前後各擴 margin 秒（同 segment 切段留的 0.15 秒）排除，
    剩下長度 ≥ min_len 秒的空檔當底噪。robot-pos-1.wav 實測：margin 0.15 到 0.4 秒時空檔 RMS 都在 -55 dBFS，
    沒有語音漏進來。回傳 [(start, end)]（樣本）。"""
    hop = int(SR * 0.02)
    n = len(x) // hop
    db = 20 * np.log10(np.sqrt(np.mean(x[:n * hop].reshape(n, hop) ** 2, axis=1) + 1e-12))
    active = db > np.percentile(db, 20) + 12
    m = int(round(margin / 0.02))
    ext = np.convolve(active.astype(int), np.ones(2 * m + 1, int), "same") > 0
    out, start = [], None
    for i, a in enumerate(np.append(ext, True)):
        if not a and start is None:
            start = i
        elif a and start is not None:
            if (i - start) * 0.02 >= min_len:
                out.append((start * hop, i * hop))
            start = None
    return out


def load_noise(rec_paths, file_paths, eval_frac=0.2):
    """真實底噪：長錄音取空檔（依時間前 80% 給 train、後 20% 給 val/test），純底噪檔整段給 val/test。"""
    pools = {"train": [], "eval": []}
    info = {}
    for p in rec_paths:
        x = load_wav(p)
        gaps = gaps_from_recording(x)
        cut = int(len(x) * (1 - eval_frac))
        sec = {"train": 0.0, "eval": 0.0}
        for a, b in gaps:
            for s, (lo, hi) in (("train", (a, min(b, cut))), ("eval", (max(a, cut), b))):
                if hi - lo >= int(0.15 * SR):
                    pools[s].append(x[lo:hi].copy()); sec[s] += (hi - lo) / SR
        info[os.path.basename(p)] = {"gaps": len(gaps), "seconds": {k: round(v, 1) for k, v in sec.items()},
                                     "gap_rms_dbfs": round(20 * np.log10(rms(np.concatenate([x[a:b] for a, b in gaps])) + 1e-12), 1) if gaps else None}
    for p in file_paths:
        x = load_wav(p)
        pools["eval"].append(x)
        info[os.path.basename(p)] = {"seconds": {"eval": round(len(x) / SR, 1)}, "rms_dbfs": round(20 * np.log10(rms(x)), 1)}
    return pools, info


def seg_rms(x, on, off):
    return rms(x[on:max(off, on + 1)])


# ---------------------------------------------------------------- 視窗樣本

def preroll(rng):
    return int(rng.uniform(0.5, 1.0) * SR) // HOP * HOP


def example_pos(c, rng, bgsrc, speech_pool, mode="tail", clean=False):
    """正樣本：關鍵詞結尾在視窗最後 0 到 200 ms（tail），或在視窗中段（mid，200 到 600 ms）。"""
    x, on, off = augment_clip(c, rng, 0 if clean else 1)
    dur = off - on
    pre = preroll(rng)
    n = pre + WINDOW_SAMPLES
    if mode == "tail":
        end_off = rng.uniform(0, 0.2)
    else:
        hi = max(0.25, min(0.6, (WINDOW_SAMPLES - dur) / SR - 0.02))
        end_off = rng.uniform(0.2, hi)
    end = n - int(end_off * SR)
    real = is_real(c)
    gain = real_gain(rng) if real and not clean and rng.rand() < 0.4 else None
    fg = [(x, end - off, seg_rms(x, on, off), gain)]
    if not clean and speech_pool and rng.rand() < 0.2:        # 前面先有一句話
        s = speech_pool[rng.randint(len(speech_pool))]
        tail = s.audio[s.on:s.off]
        start = end - dur - rng.randint(int(0.1 * SR), int(0.5 * SR)) - len(tail)
        fg.append((tail, start, rms(tail) * rng.uniform(0.7, 1.3)))
    # 真人錄音已經過機器人麥克風，頻寬限制只偶爾再套
    return mix_window(fg, n, rng, bgsrc, clean, p_band=0.2 if real else 0.8)


def example_trunc(c, rng, bgsrc):
    """截斷的正樣本（視窗結束時最後一個「亮」還沒說完）當負樣本。"""
    x, on, off = augment_clip(c, rng)
    dur = off - on
    pre = preroll(rng)
    n = pre + WINDOW_SAMPLES
    cut = rng.uniform(0.38, max(0.4, dur / SR - 0.15))
    end = n + int(cut * SR)
    real = is_real(c)
    gain = real_gain(rng) if real and rng.rand() < 0.4 else None
    return mix_window([(x[:max(on + 1, off - int(cut * SR))], end - off, seg_rms(x, on, off), gain)], n, rng, bgsrc,
                      p_band=0.2 if real else 0.8)


def example_neg(c, rng, bgsrc, clean=False):
    """易混淆詞：多數結尾放在視窗後段（模型最可能觸發的位置）。"""
    x, on, off = augment_clip(c, rng, 0 if clean else 1)
    pre = preroll(rng)
    n = pre + WINDOW_SAMPLES
    if rng.rand() < 0.7:
        end = n - int(rng.uniform(0, 0.5) * SR)
    else:
        end = n - int(rng.uniform(0, 1.1) * SR)
    return mix_window([(x, end - off, seg_rms(x, on, off))], n, rng, bgsrc, clean)


def example_speech(pool, rng, bgsrc, clean=False):
    """一般語句：1 到 3 句接起來，隨機裁一段。"""
    pre = preroll(rng)
    n = pre + WINDOW_SAMPLES
    fg, pos = [], n - int(rng.uniform(0, 2.5) * SR)
    for _ in range(rng.randint(1, 4)):
        c = pool[rng.randint(len(pool))]
        x, on, off = augment_clip(c, rng, 0 if clean else 1)
        fg.append((x, pos - off, seg_rms(x, on, off)))
        pos = pos - (off - on) - rng.randint(int(0.05 * SR), int(0.5 * SR))
    return mix_window(fg, n, rng, bgsrc, clean)


def example_bg(rng, bgsrc):
    pre = preroll(rng)
    return mix_window([], pre + WINDOW_SAMPLES, rng, bgsrc)


# ---------------------------------------------------------------- 串流音訊

def build_stream(items, rng, bgsrc, kind_bg=None, snr_range=(5, 25), gap=(0.3, 1.5)):
    """把多個語音片段接成一條長音訊，背景連續，回傳 (audio, [(kind, text, end_sample)])。
    items: [Clip]。每段各自增強與音量變化；背景類型整條固定。"""
    pieces, marks, t = [], [], int(1.5 * SR)
    for c in items:
        x, on, off = augment_clip(c, rng)
        t += int(rng.uniform(*gap) * SR)
        pieces.append((x, t - on, seg_rms(x, on, off), is_real(c) and rng.rand() < 0.5))
        marks.append((c.kind, c.text, t - on + off))
        t += (off - on) + int(0.1 * SR)
    n = (t + 2 * SR) // HOP * HOP
    out = np.zeros(n, np.float32)
    level = 10 ** (rng.uniform(-32, -14) / 20)
    for x, pos, srms, native in pieces:
        g = real_gain(rng) if native else level / max(srms, 1e-6) * 10 ** (rng.uniform(-6, 6) / 20)
        place(out, x * g, pos)
    bg, kind, native = make_background(n, rng, bgsrc, kind_bg)
    if kind != "silence":
        out += bg * (10 ** (rng.uniform(-6, 10) / 20) if native else level / 10 ** (rng.uniform(*snr_range) / 20))
    out += colored_noise(n, "white", rng) * 10 ** (-70 / 20)
    real_only = all(c.voice.startswith("real:") for c in items)
    out = mic_chain(out, rng, p_band=0.2 if real_only else 1.0)
    return np.clip(out, -1, 1).astype(np.float32), marks, kind
