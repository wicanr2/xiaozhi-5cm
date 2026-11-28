"""用 OpenAI TTS 產生本機提示音（24 kHz 16-bit 單聲道 raw PCM），給 Rust 版開機、喚醒、主動招呼用。
用法（容器內，需 OPENAI_API_KEY）: make_clip.py <voice> "<文字>" <輸出.pcm> [風格說明]"""
import json, os, sys, urllib.request
voice, text, out = sys.argv[1], sys.argv[2], sys.argv[3]
style = sys.argv[4] if len(sys.argv) > 4 else "用溫柔、活潑、台灣口音的語氣說，像小女孩在打招呼。"
body = json.dumps({"model": "gpt-4o-mini-tts", "voice": voice, "input": text,
                   "instructions": style, "response_format": "pcm"}).encode()
req = urllib.request.Request("https://api.openai.com/v1/audio/speech", data=body,
    headers={"Authorization": "Bearer " + os.environ["OPENAI_API_KEY"], "Content-Type": "application/json"})
data = urllib.request.urlopen(req, timeout=60).read()
open(out, "wb").write(data)
print(f"{out}: {len(data)} bytes, {len(data)/48000:.1f} s")
