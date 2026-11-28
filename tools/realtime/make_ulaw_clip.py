"""用 OpenAI TTS 產生一段問句，轉成 8 kHz μ-law，給 Rust 版 R1 測試用（代替麥克風）。
用法（容器內，需 OPENAI_API_KEY）: make_ulaw_clip.py "<文字>" <輸出.ulaw>"""
import audioop, json, os, sys, urllib.request
text, out = sys.argv[1], sys.argv[2]
body = json.dumps({"model": "gpt-4o-mini-tts", "voice": "alloy", "input": text, "response_format": "pcm"}).encode()
req = urllib.request.Request("https://api.openai.com/v1/audio/speech", data=body,
    headers={"Authorization": "Bearer " + os.environ["OPENAI_API_KEY"], "Content-Type": "application/json"})
pcm24 = urllib.request.urlopen(req, timeout=60).read()
pcm8, _ = audioop.ratecv(pcm24, 2, 1, 24000, 8000, None)
data = audioop.lin2ulaw(pcm8, 2)
open(out, "wb").write(data)
print(f"{out}: {len(data)} bytes, {len(data)/8000:.1f} s")
