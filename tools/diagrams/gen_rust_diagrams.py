"""產生 Rust 版的三張圖：模組與資訊流（docs/img/rust-architecture.svg）、一輪對話的通訊時序（docs/img/rust-conversation.svg）、
動態繪圖的通訊時序（docs/img/rust-drawing.svg）。

用法（容器內，只用標準函式庫）: gen_rust_diagrams.py <輸出目錄>
版面座標寫死在本檔；改模組或連線時改這裡再重新產生。
"""
import sys
from pathlib import Path

FONT = "Noto Sans TC, Noto Sans CJK TC, PingFang TC, Microsoft JhengHei, sans-serif"
INK, SUB = "#111111", "#4b4a46"
FILL = {
    "yellow": "#fbf5a6",   # 對話、網路與系統服務
    "purple": "#f5cdf3",   # 即時音訊路徑
    "green": "#d4efd0",    # 畫面
    "gray": "#ececec",     # 資料、設定與診斷
    "teal": "#bfe3e6",     # 硬體
    "pink": "#f6cfcf",     # 雲端與主人
    "blue": "#dbe7fb",     # 筆電
}
PILL_FILL = {"thread": "#dbe7fb", "note": "#fbe9d8"}


def esc(s):
    return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def text_w(s, size):
    return sum(size if ord(c) > 0x2E80 else size * 0.56 for c in s)


def text(x, y, s, size=13.5, weight="normal", anchor="start", fill=INK, halo=False):
    extra = ' stroke="#ffffff" stroke-width="5" paint-order="stroke" stroke-linejoin="round"' if halo else ""
    return (f'<text x="{x}" y="{y}" font-size="{size}" fill="{fill}" text-anchor="{anchor}" '
            f'font-weight="{weight}"{extra}>{esc(s)}</text>')


class Box:
    def __init__(self, x, y, w, h, title, sub="", desc="", pill="", kind="yellow", pill_kind="note"):
        self.x, self.y, self.w, self.h = x, y, w, h
        self.title, self.sub, self.desc, self.pill = title, sub, desc, pill
        self.kind, self.pill_kind = kind, pill_kind

    def svg(self):
        cx = self.x + self.w / 2
        out = [f'<rect x="{self.x}" y="{self.y}" width="{self.w}" height="{self.h}" rx="14" '
               f'fill="{FILL[self.kind]}" stroke="{INK}" stroke-width="2.4"/>']
        out.append(text(cx, self.y + 25, self.title, 16.5, "bold", "middle"))
        if self.sub:
            out.append(text(cx, self.y + 45, self.sub, 13.5, anchor="middle", fill=SUB))
        if self.desc:
            out.append(text(cx, self.y + 64, self.desc, 13, anchor="middle"))
        if self.pill:
            pw = text_w(self.pill, 13) + 22
            py = self.y + self.h - 28
            out.append(f'<rect x="{cx - pw / 2:.1f}" y="{py}" width="{pw:.1f}" height="21" rx="10.5" '
                       f'fill="{PILL_FILL[self.pill_kind]}" stroke="{SUB}" stroke-width="1"/>')
            out.append(text(cx, py + 15.5, self.pill, 13, anchor="middle"))
        return "\n".join(out)


def markers():
    return ('<defs><marker id="ae" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="8" markerHeight="8" '
            f'orient="auto"><path d="M0 0 L10 5 L0 10 Z" fill="{INK}"/></marker></defs>')


def path_with_hops(pts, verticals, r=6):
    """折線；水平段穿過其他連線的垂直段時畫半圓跨線"""
    d = f"M{pts[0][0]} {pts[0][1]}"
    for (x1, y1), (x2, y2) in zip(pts, pts[1:]):
        if y1 == y2 and x1 != x2:
            step = 1 if x2 > x1 else -1
            xs = sorted((vx for vx, vy1, vy2 in verticals
                         if min(x1, x2) + r < vx < max(x1, x2) - r and min(vy1, vy2) < y1 < max(vy1, vy2)),
                        reverse=step < 0)
            for vx in xs:
                sweep = 1 if step > 0 else 0
                d += f" L{vx - step * r} {y1} A{r} {r} 0 0 {sweep} {vx + step * r} {y1}"
        d += f" L{x2} {y2}"
    return d


def edges_svg(edges):
    segs = []
    for i, (pts, _) in enumerate(edges):
        for (x1, y1), (x2, y2) in zip(pts, pts[1:]):
            if x1 == x2:
                segs.append((i, x1, y1, y2))
    out = []
    for i, (pts, labels) in enumerate(edges):
        verts = [(x, a, b) for j, x, a, b in segs if j != i]
        out.append(f'<path d="{path_with_hops(pts, verts)}" fill="none" stroke="{INK}" '
                   f'stroke-width="2.2" marker-end="url(#ae)"/>')
    for pts, labels in edges:
        for (s, x, y, anchor) in labels:
            out.append(text(x, y, s, 13.5, anchor=anchor, halo=True))
    return "\n".join(out)


def architecture():
    W, H = 2040, 1640
    b = {}
    b["laptop"] = Box(86, 28, 272, 76, "筆電：開發與管理", "tools/ctl.sh、錄音、序列埠 log", kind="blue")
    b["rtc"] = Box(790, 28, 380, 76, "OpenAI Realtime API", "gpt-realtime-2.1，聲線 marin", kind="pink")
    b["gas"] = Box(1215, 28, 330, 76, "Google Apps Script", "雲端個性與記憶（試算表）", kind="pink")
    b["resp"] = Box(1600, 28, 300, 76, "OpenAI Responses、gpt-audio", "查詢 gpt-5.5、清唱 gpt-audio-1.5", kind="pink")
    y1 = [420, 530, 640, 750, 860, 970]
    col1 = [
        ("ctl", "Wi-Fi 指令介面", "ctl.rs、mDNS liangliang.local", "執行緒 ctl・5 KB", "yellow", "thread"),
        ("rec", "錄音埠", "record.rs，TCP 9000", "RECORD_PORT=1 才開・4 KB", "gray", "thread"),
        ("wifi", "Wi-Fi 連線", "wifi.rs，清單在 NVS 與 device.env", "開機時挑訊號最強", "yellow", "note"),
        ("log", "紀錄輸出", "EspLogger、log_heap", "序列埠 115200", "yellow", "note"),
        ("hw", "heap 診斷", "heapwalk.rs", "HEAP_WALK=1 才執行", "gray", "note"),
        ("cfg", "編譯時設定", "build.rs 產生 config.rs", "device.env、instructions.txt", "gray", "note"),
    ]
    for (k, t, s, p, kind, pk), y in zip(col1, y1):
        b[k] = Box(86, y, 272, 100, t, s, pill=p, kind=kind, pill_kind=pk)
    A, B, C, D, E, R = 190, 390, 590, 790, 990, 110
    b["sm"] = Box(440, B, 270, R, "開機與待機狀態機", "main.rs", "待機、觸發、輪替招呼台詞", "主執行緒・5.5 KB", pill_kind="thread")
    b["kws"] = Box(440, C, 270, R, "喚醒詞「你好亮亮」", "kws.rs、xz_kws（TFLite Micro）", "每 100 ms 推論一次",
                   "arena 23 KB，對話前釋放", "purple")
    b["rs"] = Box(440, D, 270, R, "24→16 kHz 重取樣", "resample.rs", "36 階 FIR", "待機或錄音時", "purple")
    b["mic"] = Box(440, E, 270, R, "麥克風處理", "main.rs spawn_mic", "每 60 ms 讀 1440 點", "執行緒 mic・4.5 KB",
                   "purple", "thread")
    b["rt"] = Box(790, A, 380, R, "Realtime 連線", "realtime.rs", "WebSocket over TLS，語音 delta 邊收邊解碼",
                  "esp_websocket task（C）・8 KB", pill_kind="thread")
    b["ses"] = Box(790, B, 380, R, "對話流程", "session.rs", "聆聽與說話切換，閒置 15 秒或道別就結束",
                   "主執行緒", pill_kind="thread")
    b["g711"] = Box(790, E, 380, R, "24→8 kHz μ-law", "g711.rs", "[1 2 2 1]/6 低通後取樣", "聆聽中才上傳", "purple")
    b["tools"] = Box(1250, B, 280, R, "本機工具", "tools.rs", "裝置狀態、音量、結束對話", "立即回填")
    b["player"] = Box(1250, C, 280, R, "播放", "player.rs", "提示音與下行語音", "執行緒 player・3 KB", "purple", "thread")
    b["search"] = Box(1600, A, 300, R, "網路執行緒", "web.rs、voice.rs", "查詢、清唱、台詞、動畫、記憶",
                      "執行緒 net・7 KB", pill_kind="thread")
    b["music"] = Box(1600, B, 300, R, "音樂盒", "music.rs", "五首兒歌旋律，整數即時合成", "在主執行緒播放")
    b["ui"] = Box(1600, C, 300, R, "畫面", "ui.rs、display.rs", "中文字形、聆聽與說話動畫", "執行緒 ui・3.5 KB",
                  "green", "thread")
    b["drv"] = Box(790, 1180, 740, 100, "音訊驅動", "audio.rs、xz_audio（C）", "", "ES8311 codec，I2S 全雙工 24 kHz")
    b["usb"] = Box(86, 1380, 272, 76, "USB 序列埠", "log 送到筆電", kind="teal")
    b["mic_hw"] = Box(830, 1380, 220, 76, "麥克風", "ES8311 ADC", kind="teal")
    b["spk"] = Box(1270, 1380, 220, 76, "喇叭", "ES8311 DAC、功放", kind="teal")
    b["oled"] = Box(1620, 1380, 260, 76, "OLED 128×64", "SSD1306，I2C", kind="teal")
    b["person"] = Box(990, 1500, 320, 66, "主人", "說話、聽回答", kind="pink")

    E_ = [
        ([(112, 104), (112, 420)], [("JSON 指令", 120, 250, "start")]),
        ([(326, 420), (326, 104)], [("回應", 334, 300, "start")]),
        ([(358, 580), (400, 580), (400, 122), (348, 122), (348, 104)], [("16 kHz PCM", 408, 330, "start")]),
        ([(440, 830), (415, 830), (415, 610), (358, 610)], []),
        ([(86, 800), (78, 800), (78, 1364), (120, 1364), (120, 1380)], []),
        ([(940, 1380), (940, 1280)], [("I2S 輸入", 948, 1336, "start")]),
        ([(1380, 1280), (1380, 1380)], [("I2S 輸出", 1388, 1336, "start")]),
        ([(1030, 1500), (1030, 1456)], [("說話", 1038, 1484, "start")]),
        ([(1285, 1456), (1285, 1500)], [("聽", 1293, 1484, "start")]),
        ([(830, 1180), (830, 1140), (575, 1140), (575, 1100)], [("24 kHz PCM", 700, 1132, "middle")]),
        ([(575, 990), (575, 900)], [("24 kHz", 583, 950, "start")]),
        ([(575, 790), (575, 700)], [("16 kHz", 583, 750, "start")]),
        ([(500, 590), (500, 500)], [("喚醒", 508, 548, "start")]),
        ([(640, 500), (640, 590)], [("釋放／恢復 arena", 648, 538, "start")]),
        ([(710, 1045), (790, 1045)], [("聆聽中", 750, 1036, "middle")]),
        ([(1170, 1045), (1205, 1045), (1205, 245), (1170, 245)], [("μ-law 上傳", 1213, 745, "start")]),
        ([(900, 190), (900, 104)], [("session.update、音訊上傳", 892, 126, "end")]),
        ([(1060, 104), (1060, 190)], [("事件、語音 delta", 1068, 126, "start")]),
        ([(930, 300), (930, 390)], [("事件", 922, 350, "end")]),
        ([(1080, 390), (1080, 300)], [("工具結果、清空輸入", 1072, 350, "end")]),
        ([(1170, 215), (1225, 215), (1225, 560), (1390, 560), (1390, 590)], [("語音區塊（try_send）", 1310, 552, "middle")]),
        ([(1170, 425), (1250, 425)], [("呼叫", 1212, 417, "middle")]),
        ([(1250, 470), (1170, 470)], [("結果", 1212, 462, "middle")]),
        ([(1140, 390), (1140, 340), (1650, 340), (1650, 300)], [("NetJob：查詢、清唱、記憶", 1430, 332, "middle")]),
        ([(1700, 190), (1700, 104)], [("HTTPS 請求", 1692, 126, "end")]),
        ([(1800, 104), (1800, 190)], [("SSE 文字或語音", 1808, 126, "start")]),
        ([(1600, 275), (1170, 275)], [("查詢結果、清唱語音、記憶寫入結果", 1400, 267, "middle")]),
        ([(1625, 190), (1625, 160), (1330, 160), (1330, 104)], [("讀取、寫入記憶", 1480, 152, "middle")]),
        ([(1430, 104), (1430, 132), (1645, 132), (1645, 190)], [("個性與記憶（存 flash）", 1540, 126, "middle")]),
        ([(1530, 445), (1600, 445)], [("music_box", 1565, 437, "middle")]),
        ([(1900, 445), (1938, 445), (1938, 1230), (1530, 1230)], [("合成 PCM", 1930, 880, "end")]),
        ([(1390, 700), (1390, 1180)], [("24 kHz PCM", 1398, 940, "start")]),
        ([(690, 500), (690, 575), (1300, 575), (1300, 590)], [("Job::Clip（提示音）", 1000, 567, "middle")]),
        ([(1150, 500), (1150, 525), (1570, 525), (1570, 645), (1600, 645)], [("Ui::show（聆聽、說話、唱歌）", 1400, 517, "middle")]),
        ([(1750, 700), (1750, 1380)], [("I2C，每張 1 KB", 1758, 1000, "start")]),
        ([(710, 430), (790, 430)], [("開始", 750, 422, "middle")]),
        ([(790, 472), (710, 472)], [("結束原因", 750, 464, "middle")]),
    ]

    out = [f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" width="{W}" height="{H}" role="img" '
           f'aria-label="亮亮 Rust 韌體模組與資訊流" font-family="{FONT}">',
           "<title>亮亮 Rust 韌體模組與資訊流</title>",
           "<desc>ESP32-C3 上的 Rust 韌體：麥克風經重取樣進喚醒詞模型，觸發後對話流程經 WebSocket 連 OpenAI Realtime，"
           "下行語音由播放執行緒寫進音訊驅動；網路查詢由常駐執行緒呼叫 Responses API；畫面、Wi-Fi 指令介面與錄音埠各自常駐。"
           "每個模組標出所在執行緒與 stack 大小。</desc>",
           markers(), f'<rect width="{W}" height="{H}" fill="#ffffff"/>',
           '<rect x="60" y="140" width="1925" height="1190" fill="none" stroke="#a3a03f" stroke-width="3" stroke-dasharray="26 14"/>',
           text(440, 182, "亮亮韌體", 25, "bold", fill="#a3a03f"),
           text(440, 208, "ESP32-C3，Rust std、ESP-IDF v6.1", 16, "bold", fill="#a3a03f"),
           '<rect x="72" y="380" width="300" height="704" fill="none" stroke="#a3a03f" stroke-width="2.4" stroke-dasharray="10 7"/>',
           text(222, 405, "系統服務（開機時建立）", 15, "bold", "middle")]
    out += [bx.svg() for bx in b.values()]
    out.append(edges_svg(E_))
    # 圖例
    lx, ly = 86, 1600
    items = [("yellow", "對話、網路、系統服務"), ("purple", "即時音訊路徑"), ("green", "畫面"), ("gray", "設定與診斷"),
             ("teal", "硬體"), ("pink", "雲端與主人"), ("blue", "筆電")]
    for kind, label in items:
        out.append(f'<rect x="{lx}" y="{ly - 15}" width="26" height="18" rx="4" fill="{FILL[kind]}" stroke="{INK}" stroke-width="1.4"/>')
        out.append(text(lx + 34, ly, label, 14))
        lx += 34 + text_w(label, 14) + 34
    out.append(f'<rect x="{lx}" y="{ly - 15}" width="44" height="18" rx="9" fill="{PILL_FILL["thread"]}" stroke="{SUB}" stroke-width="1"/>')
    out.append(text(lx + 52, ly, "所在執行緒與 stack；所有執行緒開機時建立，對話中不新建", 14))
    out.append("</svg>")
    return "\n".join(out)


def conversation():
    lanes = [
        ("主人", "", "pink"),
        ("麥克風執行緒", "mic・4.5 KB", "purple"),
        ("播放執行緒", "player・3 KB", "purple"),
        ("主執行緒", "狀態機、對話流程", "yellow"),
        ("網路執行緒", "net・7 KB", "yellow"),
        ("WebSocket task", "esp_websocket（C）", "yellow"),
        ("OpenAI Realtime", "gpt-realtime-2.1", "pink"),
        ("其他雲端服務", "Responses、gpt-audio、Apps Script", "pink"),
    ]
    X = [120, 365, 610, 860, 1110, 1360, 1620, 1890]
    idx = {name: i for i, (name, _, _) in enumerate(lanes)}
    P, M, PL, MAIN, S, WS, RT, RS = range(8)
    phases = [
        ("待機與喚醒", [
            (P, M, "「你好亮亮」"),
            (M, MAIN, "喚醒詞連續 3 次超過門檻"),
            (MAIN, PL, "Job::Clip：播放喚醒提示音"),
            (MAIN, M, "standby=false：釋放喚醒詞 arena"),
            (MAIN, WS, "建立 WebSocket（TLS，約 3.5 秒）"),
            (WS, RT, "session.update：指示、聲線、工具，加上 flash 快取的個性與記憶"),
            (RT, MAIN, "session.updated → 畫面「聆聽中」"),
        ]),
        ("一問一答", [
            (P, M, "問句"),
            (M, RT, "input_audio_buffer.append：8 kHz μ-law，每 60 ms（經 WebSocket）"),
            (RT, MAIN, "轉錄、response.created → 畫面「說話中」"),
            (RT, WS, "response.output_audio.delta，一則約 25 KB"),
            (WS, PL, "邊收邊解碼，每 60 ms 一塊（try_send，滿了就等）"),
            (PL, P, "喇叭播放"),
            (RT, MAIN, "response.done；播完 0.5 秒後回到聆聽"),
            (RT, MAIN, "主人說出喜好：function_call memory（add、patch、remove）"),
            (MAIN, S, "NetJob::Memory → Apps Script 套用，超過上限回錯誤讓模型整理"),
        ]),
        ("網路查詢", [
            (RT, MAIN, "「我查一下」+ function_call web_search"),
            (MAIN, S, "NetJob::Search"),
            (S, RS, "POST /v1/responses（stream，web search）"),
            (RS, S, "output_text.delta，約 6 到 10 秒"),
            (S, RT, "function_call_output + response.create（經 WebSocket）"),
            (RT, PL, "回答語音（經 WebSocket task）"),
        ]),
        ("唱歌", [
            (RT, MAIN, "「我來唱小星星給你聽」+ function_call sing"),
            (MAIN, S, "NetJob::Sing（帶同一條語音佇列）"),
            (S, RS, "POST /v1/chat/completions（gpt-audio-1.5，stream）"),
            (RS, S, "清唱語音串流，約 1 秒後開始"),
            (S, PL, "邊收邊解碼，接在「我來唱…」後面"),
            (PL, P, "喇叭播出清唱，約 20 秒"),
            (S, RT, "function_call_output → 模型問主人喜不喜歡"),
        ]),
        ("結束", [
            (RT, MAIN, "主人道別：function_call end_conversation（或閒置 15 秒）"),
            (MAIN, WS, "關閉連線，釋放 TLS 與緩衝"),
            (MAIN, M, "standby=true：配置回喚醒詞 arena → 全家福待機"),
            (MAIN, S, "這次寫過記憶：NetJob::RefreshProfile"),
            (S, RS, "Apps Script 讀個性與記憶（約 9 秒），內容有變才寫進 flash"),
        ]),
    ]
    return sequence(lanes, X, phases, 2040, "亮亮一輪對話的通訊時序",
                    "從喚醒詞觸發、連上 OpenAI Realtime、一問一答、網路查詢、唱歌到結束對話，"
                    "各執行緒與雲端服務之間傳遞的訊息與順序。")


def sequence(lanes, X, phases, W, title, desc):
    """時序圖：上方一排泳道，依階段由上往下畫訊息箭頭；同一泳道的訊息畫成回到自己的折線"""
    STEP, HEAD = 46, 44
    n_steps = sum(len(s) for _, s in phases)
    H = 150 + len(phases) * HEAD + n_steps * STEP + 50
    out = [f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" width="{W}" height="{H}" role="img" '
           f'aria-label="{esc(title)}" font-family="{FONT}">',
           f"<title>{esc(title)}</title>",
           f"<desc>{esc(desc)}</desc>",
           markers(), f'<rect width="{W}" height="{H}" fill="#ffffff"/>']
    # 階段底色先畫，生命線畫在上面
    y = 150
    bands = []
    for title, steps in phases:
        h = HEAD + len(steps) * STEP
        bands.append((y, h, title))
        y += h
    for i, (by, bh, title) in enumerate(bands):
        fill = "#f7f7f2" if i % 2 == 0 else "#ffffff"
        out.append(f'<rect x="20" y="{by}" width="{W - 40}" height="{bh}" fill="{fill}" stroke="#d8d6c8" stroke-width="1"/>')
    for (name, sub, kind), x in zip(lanes, X):
        out.append(f'<line x1="{x}" y1="104" x2="{x}" y2="{H - 30}" stroke="#9a9890" stroke-width="1.6" stroke-dasharray="7 6"/>')
        out.append(Box(x - 108, 30, 216, 74, name, sub, kind=kind).svg())
    for i, (by, bh, title) in enumerate(bands):
        out.append(text(36, by + 28, f"{i + 1}. {title}", 17, "bold", fill="#7a7830", halo=True))
    n = 0
    for (by, bh, _), (_, steps) in zip(bands, phases):
        y = by + HEAD + STEP * 0.62
        for a, c, label in steps:
            n += 1
            xa, xc = X[a], X[c]
            if a == c:
                out.append(f'<path d="M{xa} {y - 8} L{xa + 60} {y - 8} L{xa + 60} {y + 14} L{xa + 4} {y + 14}" '
                           f'fill="none" stroke="{INK}" stroke-width="2" marker-end="url(#ae)"/>')
                tx, anchor = xa + 72, "start"
                ty = y + 8
            else:
                out.append(f'<line x1="{xa}" y1="{y}" x2="{xc - (6 if xc > xa else -6)}" y2="{y}" stroke="{INK}" '
                           f'stroke-width="2" marker-end="url(#ae)"/>')
                tx, anchor = (xa + xc) / 2, "middle"
                ty = y - 8
            label_txt = f"{n}  {label}"
            out.append(text(tx, ty, label_txt, 14, anchor=anchor, halo=True))
            y += STEP
    out.append("</svg>")
    return "\n".join(out)




def drawing():
    lanes = [
        ("主人", "", "pink"),
        ("主執行緒", "對話流程", "yellow"),
        ("網路執行緒", "net・7 KB", "yellow"),
        ("畫面執行緒", "ui・3.5 KB", "green"),
        ("OLED", "128×64 單色", "teal"),
        ("OpenAI Realtime", "gpt-realtime-2.1", "pink"),
        ("OpenAI Responses", "gpt-5.5", "pink"),
    ]
    X = [110, 330, 560, 800, 1030, 1260, 1500]
    P, MAIN, S, UI, OLED, RT, RS = range(7)
    phases = [
        ("主人要求", [
            (P, RT, "「畫一隻跳舞的貓」（麥克風 → WebSocket）"),
            (RT, MAIN, "「我來畫，你看螢幕喔」+ function_call draw_animation {idea}"),
            (MAIN, S, "NetJob::Anim（主題、Ui）"),
        ]),
        ("LLM 編排，邊收邊畫", [
            (S, RS, "POST /v1/responses：繪圖規則 + 主題 + JSON schema（strict），stream"),
            (RS, S, "output_text.delta：{\"title\":…,\"ms\":350,\"loops\":2,\"frames\":[[\"C 64 30 12 1\",…],"),
            (S, S, "FrameScanner 找出寫完的一格 → 解析成圖形，裁切座標"),
            (S, UI, "第一格到了：Ui::play_live（約 7 秒）"),
            (UI, OLED, "清空 1 KB 畫面緩衝，embedded-graphics 畫圖形，I2C 送出"),
            (RS, S, "下一格、再下一格……（實測約 1.8 秒一格）"),
            (UI, OLED, "收到一格畫一格；還沒到就停在目前這格"),
        ]),
        ("收完，完整播放", [
            (RS, S, "response.completed（10 到 12 格，ESP32 上共約 25 秒）"),
            (S, S, "完整 JSON 重新解析一次，存起來給重播"),
            (UI, OLED, "用正常速度從頭播 loops 次，最多 30 秒"),
            (S, RT, "function_call_output {ok, title, frames, seconds}"),
            (RT, P, "「我畫好了，小貓在轉圈圈耶」（經播放執行緒）"),
        ]),
        ("沒看到，再看一次", [
            (RT, MAIN, "function_call draw_animation {replay: true}"),
            (MAIN, UI, "上一段的 JSON 重新解析，Ui::play：不連網，立刻播"),
        ]),
    ]
    return sequence(lanes, X, phases, 1640, "亮亮動態繪圖的通訊時序",
                    "主人要求畫圖後，Realtime 模型呼叫 draw_animation，網路執行緒請 gpt-5.5 串流編排動畫，"
                    "每收完一格就交給畫面執行緒畫在 OLED，收完後完整播放並回填結果。")


def main():
    out = Path(sys.argv[1])
    (out / "rust-architecture.svg").write_text(architecture(), encoding="utf-8")
    (out / "rust-conversation.svg").write_text(conversation(), encoding="utf-8")
    (out / "rust-drawing.svg").write_text(drawing(), encoding="utf-8")
    print("rust-architecture.svg、rust-conversation.svg、rust-drawing.svg")


main()
