"""實測 Realtime 模型能不能唱歌：用文字送出請求，收 24 kHz 語音存成 wav，並估計音高起伏。

用法（容器內，需 OPENAI_API_KEY）:
  sing_probe.py --instructions firmware/instructions.txt --out <目錄> [--extra "附加指示"] "請唱小星星" ...
每個請求開一個新 session，輸出 <目錄>/<序號>.wav 與逐字稿。
音高用自相關法每 40 ms 估一次（80 到 600 Hz），列出有聲比例、音高範圍（半音）與相鄰音高跳動，
清唱時音高範圍通常比說話寬、且會停在固定音高上。
"""
import argparse, asyncio, base64, json, os, time, wave
import numpy as np
import websockets

ap = argparse.ArgumentParser()
ap.add_argument("--model", default="gpt-realtime-2.1")
ap.add_argument("--voice", default="marin")
ap.add_argument("--instructions", required=True)
ap.add_argument("--extra", default="")
ap.add_argument("--out", required=True)
ap.add_argument("requests", nargs="+")
a = ap.parse_args()
KEY = os.environ["OPENAI_API_KEY"]
INSTR = open(a.instructions, encoding="utf-8").read().strip().replace("{MODEL}", a.model)
if a.extra:
    INSTR += "\n" + a.extra


def pitch_stats(pcm, rate=24000):
    x = pcm.astype(np.float32) / 32768
    win, hop = int(0.04 * rate), int(0.04 * rate)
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
    f0 = np.array(f0)
    v = f0[f0 > 0]
    if len(v) < 5:
        return "有聲段太少"
    semi = 12 * np.log2(v / np.median(v))
    jumps = np.abs(np.diff(semi))
    # 音高穩定段：相鄰兩點差小於 0.5 半音的比例（唱歌時會拉長音）
    steady = float((jumps < 0.5).mean())
    return (f"有聲 {len(v) / len(f0):.0%}，中位 {np.median(v):.0f} Hz，"
            f"範圍 {np.percentile(semi, 5):+.1f} 到 {np.percentile(semi, 95):+.1f} 半音，穩定比例 {steady:.0%}")


async def one(idx, text):
    url = f"wss://api.openai.com/v1/realtime?model={a.model}"
    async with websockets.connect(url, additional_headers={"Authorization": f"Bearer {KEY}"}, max_size=None) as ws:
        await ws.send(json.dumps({"type": "session.update", "session": {
            "type": "realtime", "instructions": INSTR, "output_modalities": ["audio"],
            "audio": {"output": {"format": {"type": "audio/pcm", "rate": 24000}, "voice": a.voice}}}}))
        await ws.send(json.dumps({"type": "conversation.item.create", "item": {
            "type": "message", "role": "user", "content": [{"type": "input_text", "text": text}]}}))
        await ws.send(json.dumps({"type": "response.create"}))
        audio, transcript, status = bytearray(), "", "?"
        t0 = time.time()
        while True:
            ev = json.loads(await asyncio.wait_for(ws.recv(), timeout=90))
            t = ev["type"]
            if t == "response.output_audio.delta":
                audio += base64.b64decode(ev["delta"])
            elif t == "response.output_audio_transcript.delta":
                transcript += ev["delta"]
            elif t == "error":
                print("ERROR", json.dumps(ev, ensure_ascii=False)[:300])
                break
            elif t == "response.done":
                status = ev["response"].get("status")
                break
    path = os.path.join(a.out, f"{idx:02d}.wav")
    with wave.open(path, "wb") as w:
        w.setnchannels(1); w.setsampwidth(2); w.setframerate(24000); w.writeframes(bytes(audio))
    pcm = np.frombuffer(bytes(audio), dtype="<i2")
    print(f"[{idx:02d}] 請求：{text}")
    print(f"     狀態 {status}，{len(pcm) / 24000:.1f} 秒，耗時 {time.time() - t0:.1f} 秒，{path}")
    print(f"     音高：{pitch_stats(pcm) if len(pcm) else '無語音'}")
    print(f"     逐字稿：{transcript}")


async def main():
    os.makedirs(a.out, exist_ok=True)
    for i, r in enumerate(a.requests, 1):
        await one(i, r)

asyncio.run(main())
