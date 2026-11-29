"""訓練喚醒詞「你好亮亮」模型，輸出 int8 TFLite 與 model.json。

容器內執行（見 run.sh）：
  python train.py --synth /data/synth --real /data/real --synth-py /src/synth.py \
      --synth-log /src/build-kws-synth.log --out /out [--quick]
步驟：掃描資料並依聲線切分 → 平行產生增強後的 120×40 視窗特徵（快取）→ 訓練 Keras
→ float 評估 → full-integer int8 量化 → int8 評估 → 寫 model.json。
TensorFlow 只在產生特徵之後才 import（避免 fork 後的 TF 執行緒問題）。
"""
import argparse, hashlib, json, os, sys, time
from multiprocessing import Pool

import numpy as np

import dataset as D
import features as F

G = {}   # fork 後子行程共用的資料


def _init_worker():
    G["fe"] = F.Frontend()


def _job(args):
    kind, idx, seed, split = args
    rng = np.random.RandomState(seed)
    pools = G["pools"][split]
    if kind == "pos":
        x = D.example_pos(G["clips"][idx], rng, pools, pools["speech"], "tail")
    elif kind == "posmid":
        x = D.example_pos(G["clips"][idx], rng, pools, pools["speech"], "mid")
    elif kind == "posclean":
        x = D.example_pos(G["clips"][idx], rng, pools, pools["speech"], "tail", clean=True)
    elif kind == "trunc":
        x = D.example_trunc(G["clips"][idx], rng, pools)
    elif kind == "neg":
        x = D.example_neg(G["clips"][idx], rng, pools)
    elif kind == "negclean":
        x = D.example_neg(G["clips"][idx], rng, pools, clean=True)
    elif kind == "speech":
        x = D.example_speech(pools["speech"], rng, pools)
    elif kind == "speechclean":
        x = D.example_speech(pools["speech"], rng, pools, clean=True)
    elif kind == "bg":
        x = D.example_bg(rng, pools)
    else:
        raise ValueError(kind)
    feat = G["fe"].run(F.to_int16(x))
    assert feat.shape[0] >= F.N_FRAMES, feat.shape
    return F.to_u16(feat[-F.N_FRAMES:])


def _stream_job(args):
    split, which, seed, bg = args
    rng = np.random.RandomState(seed)
    pools = G["pools"][split]
    items = list(pools[which])
    rng.shuffle(items)
    gap = (1.5, 3.0) if which.startswith("pos") else (0.3, 1.5)
    audio, marks, kind = D.build_stream(items, rng, pools, kind_bg=bg, gap=gap)
    feat = G["fe"].run(F.to_int16(audio))
    return F.to_u16(feat), marks, len(audio), kind


def _train_stream_job(args):
    """訓練用連續串流：train 的一般語句、易混淆詞、正樣本混在一起，frontend 連續跑（和裝置一樣不 reset），
    每 10 幀取一個視窗（起點相位隨機）。視窗結尾在關鍵詞結尾後 -0.02 到 0.5 秒標 1；
    -0.35 到 -0.02 秒與 0.5 到 0.9 秒是模糊區不取；其餘標 0，負視窗只保留 neg_keep 比例。"""
    seed, bg, real_mult, neg_keep = args
    rng = np.random.RandomState(seed)
    pools = G["pools"]["train"]
    items = list(pools["speech"]) + list(pools["neg"]) + list(pools["pos_synth"]) + list(pools["pos_real"]) * real_mult
    rng.shuffle(items)
    audio, marks, kind = D.build_stream(items, rng, pools, kind_bg=bg, gap=(0.3, 1.5))
    feat = G["fe"].run(F.to_int16(audio))
    phase = rng.randint(10)
    idx = np.arange(F.N_FRAMES + phase, len(feat) + 1, 10)
    ends = F.HOP * (idx - 1) + F.WIN
    kw = np.array([e for k, _, e in marks if k == "pos"])
    real_kw = np.array([e for (k, _, e), c in zip(marks, items) if k == "pos" and c.voice.startswith("real:")])
    out, ys, reals = [], [], []
    for i, e in zip(idx, ends):
        d = (e - kw) / F.SR if len(kw) else np.array([9.0])
        if np.any((d >= -0.02) & (d <= 0.5)):
            y = 1
        elif np.any(((d > -0.35) & (d < -0.02)) | ((d > 0.5) & (d < 0.9))):
            continue
        else:
            y = 0
            if rng.rand() > neg_keep:
                continue
        out.append(F.to_u16(feat[i - F.N_FRAMES:i])); ys.append(y)
        reals.append(bool(y and len(real_kw) and np.any(np.abs((e - real_kw) / F.SR - 0.24) <= 0.27)))
    return np.stack(out), np.array(ys), np.array(reals), len(audio)


LABEL = {"pos": 1, "posmid": 1, "posclean": 1, "trunc": 0, "neg": 0, "negclean": 0,
         "speech": 0, "speechclean": 0, "bg": 0}


def plan(clips, split, rep, seed, real_mult=1):
    """rep: 每種樣本的倍數。回傳 [(kind, clip_idx, seed, split, group_text, is_real)]。"""
    jobs = []
    r = np.random.RandomState(seed)
    for i, c in enumerate(clips):
        if c.split != split:
            continue
        if c.kind == "pos":
            real = c.voice.startswith("real:")
            m = real_mult if real else 1      # 真人錄音珍貴：多次增強等於加權
            for k in ("pos", "posmid", "posclean", "trunc"):
                jobs += [(k, i, int(r.randint(2**31)), split, c.text, real)
                         for _ in range(rep.get(k, 0) * m)]
        elif c.kind == "neg":
            for k in ("neg", "negclean"):
                jobs += [(k, i, int(r.randint(2**31)), split, c.text, False) for _ in range(rep.get(k, 0))]
    n_speech = sum(1 for c in clips if c.split == split and c.kind == "speech")
    for k in ("speech", "speechclean"):
        jobs += [(k, -1, int(r.randint(2**31)), split, "", False) for _ in range(int(n_speech * rep.get(k, 0)))]
    jobs += [("bg", -1, int(r.randint(2**31)), split, "", False) for _ in range(rep.get("bg", 0))]
    return jobs


def generate(pool, jobs, desc):
    t = time.time()
    feats = pool.map(_job, [j[:4] for j in jobs], chunksize=32)
    print(f"  {desc}: {len(jobs)} 筆，{time.time() - t:.0f} 秒", flush=True)

    meta = {"kind": np.array([j[0] for j in jobs]), "text": np.array([j[4] for j in jobs]),
            "real": np.array([j[5] for j in jobs]), "y": np.array([LABEL[j[0]] for j in jobs], np.float32)}
    return np.stack(feats), meta


# ---------------------------------------------------------------- 模型

def build_model(width=(12, 24, 32, 32, 48), batch_size=None):
    import keras
    from keras import layers
    inp = keras.Input((F.N_FRAMES, F.N_MEL, 1), batch_size=batch_size, name="features")
    x = layers.Conv2D(width[0], 3, strides=2, padding="same", use_bias=False)(inp)
    x = layers.BatchNormalization()(x)
    x = layers.ReLU()(x)
    for c, s in zip(width[1:], (2, 2, 1, 2)):
        x = layers.DepthwiseConv2D(3, strides=s, padding="same", use_bias=False)(x)
        x = layers.BatchNormalization()(x)
        x = layers.ReLU()(x)
        x = layers.Conv2D(c, 1, use_bias=False)(x)
        x = layers.BatchNormalization()(x)
        x = layers.ReLU()(x)
    x = layers.Flatten()(x)
    x = layers.Dropout(0.3)(x)
    out = layers.Dense(1, activation="sigmoid", name="wake")(x)
    return keras.Model(inp, out)


def count_macs(model):
    from keras import layers
    total, rows = 0, []
    for l in model.layers:
        if isinstance(l, layers.DepthwiseConv2D):
            _, h, w, c = l.output.shape
            m = h * w * l.kernel_size[0] * l.kernel_size[1] * c
        elif isinstance(l, layers.Conv2D):
            _, h, w, c = l.output.shape
            m = h * w * l.kernel_size[0] * l.kernel_size[1] * l.input.shape[-1] * c
        elif isinstance(l, layers.Dense):
            m = l.input.shape[-1] * l.units
        else:
            continue
        total += m
        rows.append((l.name, tuple(l.output.shape[1:]), int(m)))
    return int(total), rows


# ---------------------------------------------------------------- 評分

class KerasScorer:
    def __init__(self, model):
        self.m = model

    def __call__(self, x):
        out = []
        for i in range(0, len(x), 2048):
            out.append(self.m(x[i:i + 2048, ..., None], training=False).numpy()[:, 0])
        return np.concatenate(out) if out else np.zeros(0)


class TFLiteScorer:
    def __init__(self, path):
        import tensorflow as tf
        # 不套 XNNPACK 等預設 delegate，用內建參考 kernel，比較接近 TFLM
        self.it = tf.lite.Interpreter(model_path=path, experimental_op_resolver_type=tf.lite.experimental.OpResolverType.BUILTIN_WITHOUT_DEFAULT_DELEGATES)
        self.it.allocate_tensors()
        self.i = self.it.get_input_details()[0]
        self.o = self.it.get_output_details()[0]
        self.isc, self.izp = self.i["quantization"]
        self.osc, self.ozp = self.o["quantization"]

    def quant_in(self, x):
        return np.clip(np.round(x / self.isc) + self.izp, -128, 127).astype(np.int8)

    def __call__(self, x):
        out = np.zeros(len(x), np.float32)
        q = self.quant_in(x)
        for k in range(len(x)):
            self.it.set_tensor(self.i["index"], q[k][None, :, :, None])
            self.it.invoke()
            out[k] = (int(self.it.get_tensor(self.o["index"])[0, 0]) - self.ozp) * self.osc
        return out


def u8_of(thr):
    """機率門檻 (T - 0.5) / 255 轉回裝置端 0..255 的 T。"""
    return int(round(thr * 255 + 0.5))


def stream_windows(feat_u16, stride=10):
    f = F.from_u16(feat_u16)
    idx = np.arange(F.N_FRAMES, len(f) + 1, stride)
    win = np.stack([f[i - F.N_FRAMES:i] for i in idx]) if len(idx) else np.zeros((0, F.N_FRAMES, F.N_MEL), np.float32)
    ends = F.HOP * (idx - 1) + F.WIN          # 視窗最後一個樣本之後的位置
    return win, ends


def detect(scores, ends, thr, k=3, refractory=2.0):
    """連續 k 次 ≥ thr 觸發一次，觸發後 refractory 秒內不再計。回傳觸發位置（樣本）。"""
    out, run, block = [], 0, -1
    for s, e in zip(scores, ends):
        if e < block:
            run = 0
            continue
        run = run + 1 if s >= thr else 0
        if run >= k:
            out.append(int(e)); run = 0; block = e + int(refractory * F.SR)
    return out


def stream_eval(streams, scorer, thresholds):
    """streams: [(feat_u16, marks, n_samples, bg_kind, tag)]。
    tag = fa_speech / fa_neg：整條都算誤報；tag = recall_*：只有關鍵詞結尾附近的觸發算命中。"""
    scored = []
    for feat, marks, n, kind, tag in streams:
        win, ends = stream_windows(feat)
        scored.append((scorer(win), ends, marks, n, tag))
    res = {}
    for thr in thresholds:
        r = {}
        for s, ends, marks, n, tag in scored:
            trig = detect(s, ends, thr)
            d = r.setdefault(tag, {"hours": 0.0, "events": 0, "n_kw": 0, "hit": 0, "fa_utts": {}})
            d["hours"] += n / F.SR / 3600
            if tag.startswith("fa_"):
                d["events"] += len(trig)
                if tag == "fa_neg":
                    for t in trig:     # 歸因到結尾在觸發點之前 1.5 秒內最近的易混淆詞
                        cand = [(t - e, txt) for _, txt, e in marks if 0 <= t - e <= 1.5 * F.SR]
                        txt = min(cand)[1] if cand else "(背景)"
                        d["fa_utts"][txt] = d["fa_utts"].get(txt, 0) + 1
            else:
                kw = [e for k, _, e in marks if k == "pos"]
                d["n_kw"] += len(kw)
                used = set()
                for e in kw:
                    hit = [t for t in trig if e - 0.1 * F.SR <= t <= e + 1.0 * F.SR]
                    if hit:
                        d["hit"] += 1; used.update(hit)
                d["events"] += len([t for t in trig if t not in used])
        for tag, d in r.items():
            d["fa_per_hour"] = d["events"] / max(d["hours"], 1e-9)
            if d["n_kw"]:
                d["recall"] = d["hit"] / d["n_kw"]
        res[round(float(thr), 6)] = r
    return res


def window_metrics(scores, meta, thr):
    y = meta["y"]; kind = meta["kind"]
    out = {}
    def rate(mask, pos):
        n = int(mask.sum())
        if n == 0:
            return None
        hit = (scores[mask] >= thr) if pos else (scores[mask] >= thr)
        return {"n": n, "rate": float(hit.mean())}
    out["pos_recall_tail"] = rate((kind == "pos") & ~meta["real"], True)
    out["pos_recall_mid"] = rate((kind == "posmid") & ~meta["real"], True)
    out["pos_recall_clean"] = rate((kind == "posclean") & ~meta["real"], True)
    out["real_pos_recall"] = rate(np.isin(kind, ["pos", "posclean"]) & meta["real"], True)
    out["neg_fpr"] = rate(kind == "neg", False)
    out["neg_fpr_clean"] = rate(kind == "negclean", False)
    out["speech_fpr"] = rate(kind == "speech", False)
    out["speech_fpr_clean"] = rate(kind == "speechclean", False)
    out["trunc_fpr"] = rate(kind == "trunc", False)
    out["bg_fpr"] = rate(kind == "bg", False)
    per = {}
    for t in sorted(set(meta["text"][np.isin(kind, ["neg", "negclean"])])):
        m = np.isin(kind, ["neg", "negclean"]) & (meta["text"] == t)
        per[t] = float((scores[m] >= thr).mean())
    out["neg_fpr_by_text"] = dict(sorted(per.items(), key=lambda kv: -kv[1]))
    return out


def auc(scores, y):
    order = np.argsort(scores)
    r = np.empty(len(scores)); r[order] = np.arange(1, len(scores) + 1)
    npos = y.sum(); nneg = len(y) - npos
    return float((r[y == 1].sum() - npos * (npos + 1) / 2) / max(npos * nneg, 1))


def choose_threshold(val_stream, fa_speech_max=0.5, neg_rate_max=0.05):
    """在 val 串流上挑門檻：一般語音誤喚醒 ≤ fa_speech_max 次/時、易混淆詞每句觸發率 ≤ neg_rate_max，
    其中召回率最高（門檻最低）者。"""
    rows = []
    for thr, r in sorted(val_stream.items()):
        sp = r["fa_speech"]["fa_per_hour"]
        ng = r["fa_neg"]["events"] / max(1, r["fa_neg"]["n_utts"])
        rec = r["recall_synth"]["recall"]
        rows.append((thr, sp, ng, rec))
    for nm in (neg_rate_max, neg_rate_max * 2, 1.0):
        ok = [row for row in rows if row[1] <= fa_speech_max and row[2] <= nm]
        if ok:
            return min(ok, key=lambda row: row[0])[0], rows
    return rows[-1][0], rows


# ---------------------------------------------------------------- 主程式

def tensor_arena_estimate(tfl_path):
    """以 tflite 圖的張量存活區間估算啟用值峰值（TFLM arena 的下限，不含 kernel scratch 與 persistent 結構）。"""
    import tensorflow as tf
    it = tf.lite.Interpreter(model_path=tfl_path, experimental_op_resolver_type=tf.lite.experimental.OpResolverType.BUILTIN_WITHOUT_DEFAULT_DELEGATES)
    it.allocate_tensors()
    ops = it._get_ops_details()
    det = {t["index"]: t for t in it.get_tensor_details()}
    size = lambda i: int(np.prod(det[i]["shape"])) * np.dtype(det[i]["dtype"]).itemsize
    produced = {o: k for k, op in enumerate(ops) for o in op["outputs"]}
    graph_in = [d["index"] for d in it.get_input_details()]
    graph_out = [d["index"] for d in it.get_output_details()]
    life = {}
    for i in graph_in:
        life[i] = [0, 0]
    for k, op in enumerate(ops):
        for o in op["outputs"]:
            life[o] = [k, k]
        for i in op["inputs"]:
            if i in life:
                life[i][1] = max(life[i][1], k)
    for o in graph_out:
        life[o][1] = len(ops) - 1
    peak = max(sum(size(t) for t, (a, b) in life.items() if a <= k <= b) for k in range(len(ops)))
    ch = 0
    for op in ops:
        if op["op_name"] in ("CONV_2D", "DEPTHWISE_CONV_2D", "FULLY_CONNECTED"):
            ch += int(det[op["outputs"][0]]["shape"][-1])
    return {"activation_peak_bytes": int(peak), "per_channel_quant_bytes": ch * 8,
            "ops": [op["op_name"] for op in ops]}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--synth", required=True)
    ap.add_argument("--real", required=True)
    ap.add_argument("--synth-py", required=True)
    ap.add_argument("--synth-log", default="")
    ap.add_argument("--out", required=True)
    ap.add_argument("--cache", default="")
    ap.add_argument("--workers", type=int, default=8)
    ap.add_argument("--epochs", type=int, default=30)
    ap.add_argument("--quick", action="store_true", help="小規模試跑")
    ap.add_argument("--real-split", default="auto", choices=["auto", "person", "time"])
    ap.add_argument("--real-mult", type=int, default=4, help="真人正樣本的增強倍數（相對合成）")
    ap.add_argument("--noise-rec", action="append", default=[], help="機器人麥克風長錄音，取無語音空檔當底噪")
    ap.add_argument("--noise-file", action="append", default=[], help="純底噪檔（給 val/test）")
    ap.add_argument("--seed", type=int, default=1234)
    a = ap.parse_args()
    os.makedirs(a.out, exist_ok=True)
    np.random.seed(a.seed)

    print("== 掃描資料", flush=True)
    clips, info = D.scan(a.synth, a.real, a.synth_py, a.synth_log, a.real_split, a.seed)
    counts = {}
    for c in clips:
        src = "real" if c.voice.startswith("real:") else "synth"
        counts.setdefault(c.split, {}).setdefault(f"{src}_{c.kind}", 0)
        counts[c.split][f"{src}_{c.kind}"] += 1
    voices = {s: sorted({c.voice for c in clips if c.split == s}) for s in ("train", "val", "test")}
    pos_dur = np.array([(c.off - c.on) / F.SR for c in clips if c.kind == "pos"])
    print(json.dumps(counts, ensure_ascii=False), info, flush=True)
    print("正樣本語音長度（秒）: min %.2f p50 %.2f p90 %.2f max %.2f；> 1.2 秒 %d 段" % (
        pos_dur.min(), np.median(pos_dur), np.percentile(pos_dur, 90), pos_dur.max(), (pos_dur > 1.2).sum()), flush=True)

    G["clips"] = clips
    G["pools"] = {s: {"speech": [c for c in clips if c.split == s and c.kind == "speech"],
                      "neg": [c for c in clips if c.split == s and c.kind == "neg"],
                      "pos_synth": [c for c in clips if c.split == s and c.kind == "pos" and not c.voice.startswith("real:")],
                      "pos_real": [c for c in clips if c.split == s and c.kind == "pos" and c.voice.startswith("real:")]}
                  for s in ("train", "val", "test")}
    noise, noise_info = D.load_noise(a.noise_rec, a.noise_file)
    info["real_noise"] = noise_info
    print("真實底噪:", noise_info, flush=True)
    for s in G["pools"]:
        G["pools"][s]["babble"] = G["pools"][s]["speech"]
        G["pools"][s]["noise"] = noise["train" if s == "train" else "eval"] or noise["train"]

    q = a.quick
    rep_train = {"pos": 4 if q else 24, "posmid": 1 if q else 8, "trunc": 1 if q else 5,
                 "neg": 2 if q else 10, "speech": 2 if q else 16, "bg": 300 if q else 5000}
    rep_eval = {"pos": 2 if q else 6, "posmid": 1 if q else 2, "posclean": 1 if q else 2, "trunc": 1 if q else 2,
                "neg": 1 if q else 4, "negclean": 1 if q else 1, "speech": 1 if q else 4,
                "speechclean": 1 if q else 1, "bg": 100 if q else 800}
    stream_cfg = {"val": {"fa_speech": 3 if q else 14, "fa_neg": 1 if q else 6, "recall": 1 if q else 4},
                  "test": {"fa_speech": 3 if q else 20, "fa_neg": 1 if q else 8, "recall": 1 if q else 6}}

    src_hash = hashlib.sha1(open(D.__file__, "rb").read() + open(F.__file__, "rb").read()).hexdigest()
    key = hashlib.sha1(json.dumps([sorted(os.path.basename(c.path) + c.split for c in clips),
                                   rep_train, rep_eval, stream_cfg, a.seed, src_hash, a.real_mult, a.noise_rec, a.noise_file]).encode()).hexdigest()[:12]
    cache = os.path.join(a.cache or a.out, f"cache-{key}.npz")
    if os.path.exists(cache):
        print("== 讀快取", cache, flush=True)
        z = np.load(cache, allow_pickle=True)
        data = z["data"].item()
    else:
        print("== 產生特徵", flush=True)
        data = {}
        bgs = ["real", "babble", "pink", "realmix", "white", "brown", "mix", "silence"]
        with Pool(a.workers, initializer=_init_worker) as pool:
            for s, rep, seed in (("train", rep_train, a.seed), ("val", rep_eval, a.seed + 1), ("test", rep_eval, a.seed + 2)):
                X, M = generate(pool, plan(clips, s, rep, seed, a.real_mult if s == "train" else 1), s)
                data[s] = (X, M)
            for s in ("val", "test"):
                jobs, tags = [], []
                r = np.random.RandomState(a.seed + 10 + (s == "test"))
                for tag, which in (("fa_speech", "speech"), ("fa_neg", "neg"), ("recall_synth", "pos_synth"), ("recall_real", "pos_real")):
                    if not G["pools"][s][which]:
                        continue
                    n = stream_cfg[s]["recall" if tag.startswith("recall") else tag]
                    for p in range(n):
                        jobs.append((s, which, int(r.randint(2**31)), bgs[p % len(bgs)])); tags.append(tag)
                t = time.time()
                res = pool.map(_stream_job, jobs, chunksize=1)
                data[s + "_stream"] = [(f, m, n, k, tag) for (f, m, n, k), tag in zip(res, tags)]
                hrs = {}
                for (f, m, n, k), tag in zip(res, tags):
                    hrs[tag] = hrs.get(tag, 0) + n / F.SR / 3600
                print(f"  {s} 串流: " + "，".join(f"{k} {v:.2f} 小時" for k, v in hrs.items()) + f"（{time.time() - t:.0f} 秒）", flush=True)
            # 訓練用連續串流視窗（frontend 長時間連續狀態，與裝置一致）
            t = time.time()
            r = np.random.RandomState(a.seed + 20)
            sj = [(int(r.randint(2**31)), bgs[p % len(bgs)], 2, 0.2) for p in range(1 if q else 5)]
            res = pool.map(_train_stream_job, sj, chunksize=1)
            Xs = np.concatenate([x for x, _, _, _ in res]); ys = np.concatenate([y for _, y, _, _ in res])
            rs = np.concatenate([rr for _, _, rr, _ in res])
            hrs = sum(n for *_, n in res) / F.SR / 3600
            print(f"  train 串流視窗: {len(ys)} 筆（正 {int(ys.sum())}），{hrs:.2f} 小時，{time.time() - t:.0f} 秒", flush=True)
            X, M = data["train"]
            M = {"kind": np.concatenate([M["kind"], np.where(ys > 0, "spos", "sneg")]),
                 "text": np.concatenate([M["text"], np.array([""] * len(ys))]),
                 "real": np.concatenate([M["real"], rs]), "y": np.concatenate([M["y"], ys.astype(np.float32)])}
            data["train"] = (np.concatenate([X, Xs]), M)
        np.savez(cache, data=np.array(data, dtype=object))

    print("== 訓練", flush=True)
    import tensorflow as tf
    import keras
    tf.random.set_seed(a.seed)
    keras.utils.set_random_seed(a.seed)
    Xtr, Mtr = data["train"]; Xva, Mva = data["val"]; Xte, Mte = data["test"]
    xtr = F.from_u16(Xtr)[..., None]; ytr = Mtr["y"]
    xva = F.from_u16(Xva)[..., None]; yva = Mva["y"]
    print(f"  train {len(ytr)}（正 {int(ytr.sum())}）val {len(yva)}（正 {int(yva.sum())}）test {len(Mte['y'])}", flush=True)
    print(f"  特徵值範圍 train: min {xtr.min():.2f} p50 {np.median(xtr):.2f} p99 {np.percentile(xtr, 99):.2f} max {xtr.max():.2f}", flush=True)

    model = build_model()
    macs, mac_rows = count_macs(model)
    print(f"  參數 {model.count_params()}，MAC {macs}", flush=True)
    npos = ytr.sum(); nneg = len(ytr) - npos
    cw = {0: 1.0, 1: float(nneg / max(npos, 1)) * 0.5}
    model.compile(optimizer=keras.optimizers.AdamW(3e-3, weight_decay=5e-4), loss="binary_crossentropy",
                  metrics=[keras.metrics.AUC(name="auc")])
    ckpt = os.path.join(a.out, "best.keras")
    cb = [keras.callbacks.ModelCheckpoint(ckpt, monitor="val_loss", save_best_only=True, verbose=0),
          keras.callbacks.ReduceLROnPlateau(monitor="val_loss", factor=0.5, patience=4, min_lr=1e-5),
          keras.callbacks.EarlyStopping(monitor="val_loss", patience=8, restore_best_weights=True)]
    def specaug(x, y):
        """特徵域遮罩：一半樣本遮 0 到 4 個頻帶與 0 到 12 幀（填 0，frontend 安靜時本來就輸出 0）。"""
        b = tf.shape(x)[0]
        f0 = tf.random.uniform([b, 1, 1, 1], 0, F.N_MEL, tf.int32); fw = tf.random.uniform([b, 1, 1, 1], 0, 5, tf.int32)
        t0 = tf.random.uniform([b, 1, 1, 1], 0, F.N_FRAMES, tf.int32); tw = tf.random.uniform([b, 1, 1, 1], 0, 13, tf.int32)
        fr = tf.range(F.N_MEL)[None, None, :, None]; tr = tf.range(F.N_FRAMES)[None, :, None, None]
        m = ((fr >= f0) & (fr < f0 + fw)) | ((tr >= t0) & (tr < t0 + tw))
        m = m & (tf.random.uniform([b, 1, 1, 1]) < 0.5)
        return tf.where(m, tf.zeros_like(x), x), y

    ds = (tf.data.Dataset.from_tensor_slices((xtr, ytr)).shuffle(len(ytr), seed=a.seed, reshuffle_each_iteration=True)
          .batch(256).map(specaug, num_parallel_calls=4).prefetch(4))
    hist = model.fit(ds, epochs=3 if q else a.epochs, validation_data=(xva, yva), batch_size=256,
                     class_weight=cw, callbacks=cb, verbose=2)
    model = keras.models.load_model(ckpt)
    os.remove(ckpt)

    # 門檻以裝置端的 0..255 表示：rust/components/xz_kws/xz_kws.cc 算 v = lroundf(p × 255)，
    # rust/src/kws.rs 判 v >= T。等價於 p >= (T - 0.5) / 255。掃 T = 12, 15, ..., 252（含 204）
    thresholds = np.round((np.arange(12, 255, 3) - 0.5) / 255.0, 6)
    report = {}

    def evaluate(scorer, name):
        print(f"== 評估 {name}", flush=True)
        r = {}
        sva = scorer(F.from_u16(Xva)); ste = scorer(F.from_u16(Xte))
        r["val_auc"] = auc(sva, Mva["y"]); r["test_auc"] = auc(ste, Mte["y"])
        vs = stream_eval(data["val_stream"], scorer, thresholds)
        ts = stream_eval(data["test_stream"], scorer, thresholds)
        for res, st in ((vs, data["val_stream"]), (ts, data["test_stream"])):
            n_neg_utts = sum(len(m) for f, m, n, k, tag in st if tag == "fa_neg")
            for thr in res:
                if "fa_neg" in res[thr]:
                    res[thr]["fa_neg"]["n_utts"] = n_neg_utts
        return r, sva, ste, vs, ts

    r_f, sva_f, ste_f, vs_f, ts_f = evaluate(KerasScorer(model), "float")
    thr, rows = choose_threshold(vs_f)
    print(f"  建議門檻（val 串流）: {thr}", flush=True)

    def summarize(r, sva, ste, vs, ts, thr):
        out = dict(r)
        out["threshold"] = thr
        out["val_window"] = window_metrics(sva, Mva, thr)
        out["test_window"] = window_metrics(ste, Mte, thr)
        out["val_stream"] = vs[thr]
        out["test_stream"] = ts[thr]
        out["test_stream_sweep"] = {t: {k: {kk: (round(vv, 4) if isinstance(vv, float) else vv)
                                            for kk, vv in d.items() if kk in ("fa_per_hour", "recall", "events")}
                                        for k, d in ts[t].items()} for t in sorted(ts) if u8_of(t) % 12 == 0}
        out["threshold_u8"] = u8_of(thr)
        d204 = round((204 - 0.5) / 255.0, 6)
        out["test_stream_at_u8_204"] = {k: {kk: (round(vv, 4) if isinstance(vv, float) else vv) for kk, vv in d.items()
                                            if kk in ("fa_per_hour", "recall", "events", "hit", "n_kw", "hours", "fa_utts")}
                                        for k, d in ts[round(d204, 6)].items()}
        out["test_window_at_u8_204"] = window_metrics(ste, Mte, d204)
        return out

    report["float"] = summarize(r_f, sva_f, ste_f, vs_f, ts_f, thr)

    print("== int8 量化", flush=True)
    rep_idx = np.random.RandomState(0).choice(len(xtr), min(1000, len(xtr)), replace=False)

    def rep_data():
        for i in rep_idx:
            yield [xtr[i:i + 1]]

    # 匯出用固定 batch 1 的同構模型，Flatten 才會變成靜態 RESHAPE（不產生 SHAPE/STRIDED_SLICE/PACK）
    export_model = build_model(batch_size=1)
    export_model.set_weights(model.get_weights())
    conv = tf.lite.TFLiteConverter.from_keras_model(export_model)
    conv.optimizations = [tf.lite.Optimize.DEFAULT]
    conv.representative_dataset = rep_data
    conv.target_spec.supported_ops = [tf.lite.OpsSet.TFLITE_BUILTINS_INT8]
    conv.inference_input_type = tf.int8
    conv.inference_output_type = tf.int8
    tfl = conv.convert()
    tfl_path = os.path.join(a.out, "nihao_liangliang.tflite")
    open(tfl_path, "wb").write(tfl)
    model.save(os.path.join(a.out, "nihao_liangliang.keras"))
    sc = TFLiteScorer(tfl_path)
    arena = tensor_arena_estimate(tfl_path)
    print(f"  tflite {len(tfl)} bytes，輸入 scale {sc.isc} zp {sc.izp}，輸出 scale {sc.osc} zp {sc.ozp}", flush=True)
    print(f"  ops {arena['ops']}，啟用值峰值 {arena['activation_peak_bytes']} bytes", flush=True)

    r_q, sva_q, ste_q, vs_q, ts_q = evaluate(sc, "int8")
    thr_q, rows_q = choose_threshold(vs_q)
    report["int8_at_float_threshold"] = summarize(r_q, sva_q, ste_q, vs_q, ts_q, thr)
    report["int8_threshold_from_val"] = thr_q
    final_thr = thr_q
    report["int8"] = summarize(r_q, sva_q, ste_q, vs_q, ts_q, final_thr)
    # 幾個常用門檻在 test 串流上的結果，給 device.env 的 KWS_THRESHOLD 參考
    def option(res, T):
        d = res[round((T - 0.5) / 255.0, 6)]
        return {k: {kk: (round(vv, 4) if isinstance(vv, float) else vv) for kk, vv in v.items()
                    if kk in ("recall", "fa_per_hour", "events", "hours")} for k, v in d.items()}
    options = {str(T): option(ts_q, T) for T in sorted({u8_of(final_thr), 204, 240})}
    q_thr = int(np.ceil(final_thr / sc.osc + sc.ozp - 1e-9))

    meta = {
        "model": "nihao_liangliang.tflite",
        "wake_word": "你好亮亮",
        "input": {"shape": [1, F.N_FRAMES, F.N_MEL, 1], "dtype": "int8", "scale": float(sc.isc), "zero_point": int(sc.izp),
                  "quantize": "q = clamp(round(f / scale) + zero_point, -128, 127)，f = frontend uint16 輸出 × 0.0390625"},
        "output": {"shape": [1, 1], "dtype": "int8", "scale": float(sc.osc), "zero_point": int(sc.ozp),
                   "meaning": "sigmoid 喚醒機率 p = (q - zero_point) × scale"},
        "window_frames": F.N_FRAMES,
        "features": {"package": "pymicro-features==2.0.2", "sample_rate": F.SR, "window_ms": 30, "step_ms": 10,
                     "channels": F.N_MEL, "band_hz": [125, 7500], "noise_reduction": {"smoothing_bits": 10, "even": 0.025, "odd": 0.06, "min_signal_remaining": 0.05},
                     "pcan": {"strength": 0.95, "offset": 80, "gain_bits": 21}, "log_scale_shift": 6,
                     "float_scale": F.FLOAT_SCALE, "normalization": "none"},
        "detection": {"infer_every_frames": 10, "consecutive": 3, "refractory_s": 2.0,
                      "threshold": final_thr, "threshold_int8": q_thr, "threshold_u8": u8_of(final_thr),
                      "threshold_u8_note": "裝置端 v = lroundf(p × 255)，v >= threshold_u8 計一次命中（xz_kws.cc、kws.rs）；等價 p >= (T - 0.5) / 255；threshold_int8 是同一門檻在 int8 輸出上的值",
                      "threshold_selection": "val 串流：一般語音誤喚醒 ≤ 0.5 次/時，易混淆詞每句觸發率 ≤ 5%，取最低門檻",
                      "threshold_u8_options_test_int8": options},
        "model_info": {"params": int(model.count_params()), "macs": macs, "mac_by_layer": mac_rows,
                       "tflite_bytes": len(tfl), "arena_estimate": arena},
        "data": {"clips": counts, "voices": voices, "scan_info": info, "windows": {s: int(len(data[s][1]["y"])) for s in ("train", "val", "test")},
                 "windows_positive": {s: int(data[s][1]["y"].sum()) for s in ("train", "val", "test")},
                 "rep_train": rep_train, "rep_eval": rep_eval, "streams": stream_cfg},
        "train": {"epochs_run": len(hist.history["loss"]), "best_val_loss": float(min(hist.history["val_loss"])), "class_weight": cw},
        "metrics": report,
        "versions": {"tensorflow": tf.__version__, "keras": keras.__version__, "numpy": np.__version__},
        "quick": bool(q),
    }
    json.dump(meta, open(os.path.join(a.out, "model.json"), "w"), ensure_ascii=False, indent=1,
              default=lambda o: o.item() if hasattr(o, "item") else str(o))
    print(json.dumps({k: report[k] for k in ("float", "int8")}, ensure_ascii=False, indent=1, default=str)[:6000])
    print("完成", tfl_path)


if __name__ == "__main__":
    main()
