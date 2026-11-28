"""在主機上模擬 ESP32 直連 OpenAI Realtime（WebSocket + G.711 μ-law 8 kHz），驗證協定與量測封包大小。

用法（容器內，需 OPENAI_API_KEY）:
  rt_probe.py [--model gpt-realtime-2.1] [--say "你現在連的是哪一個 Wi-Fi？"]
流程：用 OpenAI TTS 產生問句（24 kHz PCM）→ 降到 8 kHz → μ-law → 以 20 ms 為單位
送 input_audio_buffer.append，靠 server VAD 判定講完；回應若呼叫工具就回填假狀態。
"""
import argparse, asyncio, audioop, base64, json, os, time, urllib.request
import websockets

ap = argparse.ArgumentParser()
ap.add_argument("--model", default="gpt-realtime-2.1")
ap.add_argument("--say", default="你現在連的是哪一個 Wi-Fi？")
ap.add_argument("--voice", default="marin")
ap.add_argument("--out-format", default="audio/pcmu", help="audio/pcmu 或 audio/pcm（24 kHz）")
ap.add_argument("--transcribe-prompt", default="以下是台灣繁體中文的對話。")
a = ap.parse_args()
KEY = os.environ["OPENAI_API_KEY"]

def tts_ulaw8k(text):
    body = json.dumps({"model": "gpt-4o-mini-tts", "voice": "alloy", "input": text, "response_format": "pcm"}).encode()
    req = urllib.request.Request("https://api.openai.com/v1/audio/speech", data=body,
        headers={"Authorization": f"Bearer {KEY}", "Content-Type": "application/json"})
    pcm24 = urllib.request.urlopen(req, timeout=60).read()
    pcm8, _ = audioop.ratecv(pcm24, 2, 1, 24000, 8000, None)
    return audioop.lin2ulaw(pcm8, 2)

TOOLS = [{"type": "function", "name": "self_get_device_status",
          "description": "取得裝置即時狀態：喇叭音量、螢幕、電量、網路（Wi-Fi SSID 與訊號）",
          "parameters": {"type": "object", "properties": {}}}]

async def main():
    ulaw = tts_ulaw8k(a.say)
    print(f"問句音訊 {len(ulaw)} bytes（{len(ulaw)/8000:.1f} 秒）")
    url = f"wss://api.openai.com/v1/realtime?model={a.model}"
    t0 = time.time()
    async with websockets.connect(url, additional_headers={"Authorization": f"Bearer {KEY}"}, max_size=None) as ws:
        print(f"連線完成 {time.time()-t0:.2f}s")
        await ws.send(json.dumps({"type": "session.update", "session": {
            "type": "realtime",
            "instructions": "你是桌上型語音機器人「小又」。用繁體中文、台灣用語，口語化，一到三句。問到 Wi-Fi、音量、電量時先呼叫 self_get_device_status。",
            "audio": {
                "input": {"format": {"type": "audio/pcmu"},
                          "transcription": {"model": "gpt-4o-mini-transcribe", "language": "zh", "prompt": a.transcribe_prompt},
                          "turn_detection": {"type": "server_vad", "silence_duration_ms": 500}},
                "output": {"format": {"type": a.out_format, **({"rate": 24000} if a.out_format == "audio/pcm" else {})}, "voice": a.voice}},
            "tools": TOOLS, "tool_choice": "auto"}}))
        sent_audio_at = None
        async def sender():
            nonlocal sent_audio_at
            for i in range(0, len(ulaw), 160):   # 20 ms
                await ws.send(json.dumps({"type": "input_audio_buffer.append", "audio": base64.b64encode(ulaw[i:i+160]).decode()}))
                await asyncio.sleep(0.02)
            silence = bytes([0xFF]) * 160         # μ-law 靜音
            for _ in range(50):
                await ws.send(json.dumps({"type": "input_audio_buffer.append", "audio": base64.b64encode(silence).decode()}))
                await asyncio.sleep(0.02)
            sent_audio_at = time.time()
        stask = asyncio.create_task(sender())
        types, max_msg, max_delta, out_bytes = {}, 0, 0, 0
        first_audio, transcript, user_text = None, "", ""
        responses = 0
        while True:
            raw = await asyncio.wait_for(ws.recv(), timeout=60)
            max_msg = max(max_msg, len(raw))
            ev = json.loads(raw); t = ev["type"]
            types[t] = types.get(t, 0) + 1
            if t == "error":
                print("ERROR", json.dumps(ev, ensure_ascii=False)[:400]); break
            if t == "input_audio_buffer.speech_stopped":
                print(f"[{time.time()-t0:5.2f}s] VAD 判定講完")
            if t == "conversation.item.input_audio_transcription.completed":
                user_text = ev.get("transcript", "")
                print(f"[{time.time()-t0:5.2f}s] 使用者: {user_text}")
            if t == "response.output_audio.delta":
                n = len(ev["delta"]); max_delta = max(max_delta, n); out_bytes += len(base64.b64decode(ev["delta"]))
                if first_audio is None:
                    first_audio = time.time(); print(f"[{first_audio-t0:5.2f}s] 第一段語音")
            if t == "response.output_audio_transcript.delta":
                transcript += ev["delta"]
            if t == "response.function_call_arguments.done":
                print(f"[{time.time()-t0:5.2f}s] 工具呼叫 {ev.get('name')} call_id={ev['call_id']}")
                await ws.send(json.dumps({"type": "conversation.item.create", "item": {
                    "type": "function_call_output", "call_id": ev["call_id"],
                    "output": json.dumps({"network": {"type": "wifi", "ssid": " asus-1066f", "signal": "strong"}, "audio_speaker": {"volume": 70}}, ensure_ascii=False)}}))
                await ws.send(json.dumps({"type": "response.create"}))
            if t == "response.done":
                responses += 1
                st = ev["response"].get("status")
                outs = [o.get("type") for o in ev["response"].get("output", [])]
                print(f"[{time.time()-t0:5.2f}s] response.done status={st} outputs={outs}")
                if "function_call" not in outs:
                    break
        await stask
        print(f"小又: {transcript}")
        rate_bps = 48000 if a.out_format == "audio/pcm" else 8000
        print(f"下行語音 {out_bytes} bytes（{out_bytes/rate_bps:.1f} 秒）；單則訊息最大 {max_msg} bytes；單個 audio delta 最大 {max_delta} 字元（base64）")
        print("事件統計:", json.dumps(types, ensure_ascii=False))

asyncio.run(main())
