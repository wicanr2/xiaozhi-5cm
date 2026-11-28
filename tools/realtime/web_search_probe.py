"""驗證 Responses API 的 web_search 工具：回應大小、延遲、output_text 位置。用法: web_search_probe.py <model> "<問題>" """
import json, os, sys, time, urllib.request
model, q = sys.argv[1], sys.argv[2]
body = {
    "model": model,
    "tools": [{"type": "web_search"}],
    "instructions": "你是語音助理的查詢工具。用繁體中文、台灣用語，三句以內摘要重點與日期，不要網址、不要 Markdown，適合直接念出來。",
    "input": q,
}
req = urllib.request.Request("https://api.openai.com/v1/responses", data=json.dumps(body).encode(),
    headers={"Authorization": "Bearer " + os.environ["OPENAI_API_KEY"], "Content-Type": "application/json"})
t0 = time.time()
try:
    raw = urllib.request.urlopen(req, timeout=60).read()
except urllib.error.HTTPError as e:
    print("HTTP", e.code, e.read().decode()[:300]); sys.exit(1)
dt = time.time() - t0
r = json.loads(raw)
texts = [c["text"] for o in r.get("output", []) if o.get("type") == "message" for c in o.get("content", []) if c.get("type") == "output_text"]
print(f"{model}: {dt:.1f}s, 回應 {len(raw)} bytes, output 類型 {[o.get('type') for o in r.get('output', [])]}")
print("output_text:", " / ".join(texts)[:400])
