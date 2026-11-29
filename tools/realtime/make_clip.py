"""產生本機提示音（24 kHz 16-bit 單聲道 raw PCM），給 Rust 版開機、喚醒、主動招呼與測試問句用。

用法（容器內，需 OPENAI_API_KEY）: make_clip.py <voice> "<文字>" <輸出.pcm> [風格說明]

用 gpt-audio-1.5（Chat Completions）照稿念。原本的 gpt-4o-mini-tts 在 2027-01-06 停用
（https://developers.openai.com/api/docs/deprecations）。台詞要包在引號裡並說明不要回答，
否則問句會被當成問題回答（實測）。
"""
import base64, json, os, sys, urllib.request

voice, text, out = sys.argv[1], sys.argv[2], sys.argv[3]
style = sys.argv[4] if len(sys.argv) > 4 else "用溫柔、活潑、台灣口音的語氣說，像小女孩在打招呼。"
body = json.dumps({
    "model": "gpt-audio-1.5",
    "modalities": ["text", "audio"],
    "audio": {"voice": voice, "format": "pcm16"},
    "messages": [
        {"role": "system", "content": f"你是語音播報器。{style}只念使用者給的台詞，一字不改，前後不要加任何話。"},
        {"role": "user", "content": f"請念出引號裡的台詞，不要回答它，也不要念引號：「{text}」"},
    ],
}).encode()
req = urllib.request.Request("https://api.openai.com/v1/chat/completions", data=body,
    headers={"Authorization": "Bearer " + os.environ["OPENAI_API_KEY"], "Content-Type": "application/json"})
msg = json.loads(urllib.request.urlopen(req, timeout=90).read())["choices"][0]["message"]["audio"]
data = base64.b64decode(msg["data"])
open(out, "wb").write(data)
print(f"{out}: {len(data)} bytes, {len(data)/48000:.1f} s，念出：{msg.get('transcript', '')}")
