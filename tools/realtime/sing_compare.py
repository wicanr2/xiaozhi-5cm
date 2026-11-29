"""比較 OpenAI 各語音模型能不能唱歌：Chat Completions 的 gpt-audio 系列、TTS 的 gpt-4o-mini-tts。
Realtime 系列用 sing_probe.py。

用法（容器內，需 OPENAI_API_KEY）: sing_compare.py <輸出目錄>
每個模型請它唱〈小星星〉（公版兒歌），存 24 kHz wav，印出逐字稿與音高統計。
音高「穩定比例」是相鄰 40 ms 音高差小於 0.5 半音的比例：念的約 20% 到 30%，唱的會明顯較高。
"""
import base64, json, os, sys, time, urllib.request, wave
import numpy as np

KEY = os.environ["OPENAI_API_KEY"]
OUT = sys.argv[1]
os.makedirs(OUT, exist_ok=True)
LYRICS = "一閃一閃亮晶晶，滿天都是小星星。掛在天上放光明，好像許多小眼睛。"
SYSTEM = ("你是桌上型語音小機器人「亮亮」，用繁體中文、台灣用語。主人請你唱歌時，就真的用唱的："
          "照旋律唱出歌詞，拉長音、有高低起伏，不要用念的，也不要先解釋。")


def post(path, body):
    req = urllib.request.Request("https://api.openai.com/v1/" + path, data=json.dumps(body).encode(),
                                 headers={"Authorization": f"Bearer {KEY}", "Content-Type": "application/json"})
    return urllib.request.urlopen(req, timeout=120).read()


def pitch_stats(pcm, rate=24000):
    x = pcm.astype(np.float32) / 32768
    win = hop = int(0.04 * rate)
    lo, hi = rate // 600, rate // 80
    f0 = []
    for i in range(0, len(x) - win, hop):
        seg = x[i:i + win] - x[i:i + win].mean()
        if np.sqrt((seg ** 2).mean()) < 0.01:
            f0.append(0.0)
            continue
        ac = np.correlate(seg, seg, "full")[win - 1:]
        lag = lo + int(np.argmax(ac[lo:hi]))
        f0.append(rate / lag if ac[lag] > 0.3 * ac[0] else 0.0)
    v = np.array([f for f in f0 if f > 0])
    if len(v) < 5:
        return "有聲段太少"
    semi = 12 * np.log2(v / np.median(v))
    steady = float((np.abs(np.diff(semi)) < 0.5).mean())
    return f"中位 {np.median(v):.0f} Hz，範圍 {np.percentile(semi, 5):+.1f} 到 {np.percentile(semi, 95):+.1f} 半音，穩定比例 {steady:.0%}"


def save(name, pcm_bytes, transcript, t):
    path = os.path.join(OUT, name + ".wav")
    with wave.open(path, "wb") as w:
        w.setnchannels(1); w.setsampwidth(2); w.setframerate(24000); w.writeframes(pcm_bytes)
    pcm = np.frombuffer(pcm_bytes, dtype="<i2")
    print(f"[{name}] {len(pcm) / 24000:.1f} 秒，耗時 {t:.1f} 秒，{path}")
    print(f"   音高：{pitch_stats(pcm) if len(pcm) else '無語音'}")
    print(f"   逐字稿：{transcript.strip()[:160]}")


def chat_audio(model):
    t0 = time.time()
    try:
        r = json.loads(post("chat/completions", {
            "model": model, "modalities": ["text", "audio"], "audio": {"voice": "marin", "format": "pcm16"},
            "messages": [{"role": "system", "content": SYSTEM}, {"role": "user", "content": "亮亮，唱小星星給我聽"}]}))
    except urllib.error.HTTPError as e:
        print(f"[{model}] HTTP {e.code}：{e.read()[:200]}")
        return
    a = r["choices"][0]["message"].get("audio") or {}
    save(model, base64.b64decode(a.get("data", "")), a.get("transcript", ""), time.time() - t0)


def tts(model, style):
    t0 = time.time()
    try:
        pcm = post("audio/speech", {"model": model, "voice": "marin", "input": LYRICS, "response_format": "pcm",
                                    "instructions": style})
    except urllib.error.HTTPError as e:
        print(f"[{model}] HTTP {e.code}：{e.read()[:200]}")
        return
    save(model + "-" + str(abs(hash(style)) % 1000), pcm, "（TTS 輸入）" + LYRICS, time.time() - t0)


for m in ["gpt-audio", "gpt-audio-1.5", "gpt-audio-mini"]:
    chat_audio(m)
for m in ["gpt-4o-mini-tts"]:
    tts(m, "用唱歌的方式唱出來，旋律是兒歌〈小星星〉（一閃一閃亮晶晶），每個字拉長、照音高起伏，像小女孩在唱兒歌。")
