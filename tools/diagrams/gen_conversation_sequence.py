import html
W, H = 1200, 770
lanes = [("使用者", 80), ("ESP32-C3 小智", 260), ("Bridge（筆電）", 520), ("OpenAI 語音轉文字", 760), ("OpenAI Responses", 930), ("Edge TTS", 1100)]
X = {n: x for n, x in lanes}
F = "'Noto Sans CJK TC','PingFang TC','Microsoft JhengHei',sans-serif"
o = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}" font-family="{F}">',
     '<defs><marker id="a" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0,0 L10,5 L0,10 z" fill="#444"/></marker>'
     '<marker id="o" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0,0 L10,5 L0,10 z" fill="#E8710A"/></marker></defs>',
     f'<rect width="{W}" height="{H}" fill="#fff"/>']
fills = {"使用者": ("#FFFFFF", "#888"), "ESP32-C3 小智": ("#FFF4E8", "#E8710A"), "Bridge（筆電）": ("#EEF3FB", "#4A6FA5")}
for n, x in lanes:
    f, s = fills.get(n, ("#F4F4F4", "#888"))
    o.append(f'<rect x="{x-78}" y="20" width="156" height="42" rx="8" fill="{f}" stroke="{s}" stroke-width="1.6"/>')
    o.append(f'<text x="{x}" y="47" text-anchor="middle" font-size="14" font-weight="bold" fill="#222">{html.escape(n)}</text>')
    o.append(f'<line x1="{x}" y1="62" x2="{x}" y2="{H-20}" stroke="#BBB" stroke-dasharray="4 4"/>')
def msg(y, a, b, text, ret=False, hot=False):
    x1, x2 = X[a], X[b]
    d = 1 if x2 > x1 else -1
    col = "#E8710A" if hot else "#444"
    dash = ' stroke-dasharray="6 4"' if ret else ""
    o.append(f'<line x1="{x1}" y1="{y}" x2="{x2 - 4*d}" y2="{y}" stroke="{col}" stroke-width="{2.2 if hot else 1.5}"{dash} marker-end="url(#{"o" if hot else "a"})"/>')
    o.append(f'<text x="{(x1+x2)/2}" y="{y-6}" text-anchor="middle" font-size="12" fill="#222">{html.escape(text)}</text>')
def note(y, lane, text, w=220):
    x = X[lane]
    o.append(f'<rect x="{x-w/2}" y="{y-14}" width="{w}" height="22" rx="5" fill="#FFFBE6" stroke="#D9C27A"/>')
    o.append(f'<text x="{x}" y="{y+2}" text-anchor="middle" font-size="12" fill="#5A4A00">{html.escape(text)}</text>')
def phase(y, text):
    o.append(f'<line x1="10" y1="{y}" x2="{W-10}" y2="{y}" stroke="#E2E2E2"/>')
    o.append(f'<text x="14" y="{y+16}" font-size="12" font-weight="bold" fill="#4A6FA5">{html.escape(text)}</text>')

phase(78, "開機（每次上電一次）")
msg(118, "ESP32-C3 小智", "Bridge（筆電）", "HTTP GET :8003/xiaozhi/ota/（帶 Device-Id）")
msg(144, "Bridge（筆電）", "ESP32-C3 小智", "回傳 ws://<筆電 IP>:8000/xiaozhi/v1/", ret=True)
phase(160, "喚醒")
msg(196, "使用者", "ESP32-C3 小智", "「你好小智」")
note(222, "ESP32-C3 小智", "裝置本機偵測喚醒詞，相框收起", 230)
msg(254, "ESP32-C3 小智", "Bridge（筆電）", "連 WebSocket，送 hello（Opus 16 kHz）")
msg(280, "Bridge（筆電）", "ESP32-C3 小智", "播放喚醒回覆「我在喔，請說。」", ret=True)
phase(296, "一問一答（以「你現在連哪個 Wi-Fi？」為例，時間為實測）")
msg(342, "使用者", "ESP32-C3 小智", "說出問題")
msg(366, "ESP32-C3 小智", "Bridge（筆電）", "Opus 音訊串流，60 ms 一幀", hot=True)
note(390, "Bridge（筆電）", "VAD：靜音 200 ms 判定講完", 220)
msg(416, "Bridge（筆電）", "OpenAI 語音轉文字", "整段 wav")
msg(442, "OpenAI 語音轉文字", "Bridge（筆電）", "文字（約 2 秒）", ret=True)
msg(478, "Bridge（筆電）", "OpenAI Responses", "system prompt + 對話歷史 + 工具清單")
msg(504, "OpenAI Responses", "Bridge（筆電）", "呼叫 self_get_device_status（約 2.5 秒）", ret=True)
msg(540, "Bridge（筆電）", "ESP32-C3 小智", "MCP tools/call（走同一條 WebSocket）")
msg(566, "ESP32-C3 小智", "Bridge（筆電）", "{ssid, signal, volume, battery…}", ret=True)
msg(602, "Bridge（筆電）", "OpenAI Responses", "回填工具結果")
msg(628, "OpenAI Responses", "Bridge（筆電）", "回覆文字串流（約 2 秒）", ret=True)
msg(664, "Bridge（筆電）", "Edge TTS", "逐句送出文字")
msg(690, "Edge TTS", "Bridge（筆電）", "語音（mp3）", ret=True)
msg(720, "Bridge（筆電）", "ESP32-C3 小智", "Opus 語音 + 字幕", hot=True)
msg(746, "ESP32-C3 小智", "使用者", "播放並顯示字幕")
o.append("</svg>")
open("/out/conversation-sequence.svg", "w", encoding="utf-8").write("\n".join(o))
