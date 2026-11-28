"""產生 docs/img/integration.svg：韌體與 bridge 的組裝流程。用法: gen_integration.py <輸出.svg>"""
import html, sys
W, H = 1240, 560
F = "'Noto Sans CJK TC','PingFang TC','Microsoft JhengHei',sans-serif"
o = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}" font-family="{F}">',
     '<defs><marker id="a" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0,0 L10,5 L0,10 z" fill="#444"/></marker>'
     '<marker id="o" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0,0 L10,5 L0,10 z" fill="#E8710A"/></marker></defs>',
     f'<rect width="{W}" height="{H}" fill="#fff"/>']
STY = {"up": ("#F4F4F4", "#999"), "repo": ("#FFFFFF", "#4A6FA5"), "run": ("#EEF3FB", "#4A6FA5"),
       "dev": ("#FFF4E8", "#E8710A"), "secret": ("#FFF0F0", "#C0504D")}
def box(x, y, w, h, title, lines=(), sty="repo", dash=False):
    f, s = STY[sty]
    d = ' stroke-dasharray="5 4"' if dash else ""
    o.append(f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="9" fill="{f}" stroke="{s}" stroke-width="1.6"{d}/>')
    ty = y + 24 if lines else y + h / 2 + 5
    o.append(f'<text x="{x+w/2}" y="{ty}" text-anchor="middle" font-size="14" font-weight="bold" fill="#222">{html.escape(title)}</text>')
    for i, t in enumerate(lines):
        o.append(f'<text x="{x+w/2}" y="{y+44+i*18}" text-anchor="middle" font-size="12" fill="#555">{html.escape(t)}</text>')
def arrow(pts, label=None, lx=None, ly=None, hot=False, dash=False):
    col = "#E8710A" if hot else "#444"
    d = ' stroke-dasharray="6 4"' if dash else ""
    p = " ".join(f"{x},{y}" for x, y in pts)
    o.append(f'<polyline points="{p}" fill="none" stroke="{col}" stroke-width="{2.2 if hot else 1.5}"{d} marker-end="url(#{"o" if hot else "a"})"/>')
    if label:
        o.append(f'<text x="{lx}" y="{ly}" text-anchor="middle" font-size="12" fill="#333">{html.escape(label)}</text>')
def lane(y, h, title):
    o.append(f'<rect x="8" y="{y}" width="{W-16}" height="{h}" rx="12" fill="none" stroke="#E0E0E0"/>')
    o.append(f'<text x="22" y="{y+22}" font-size="15" font-weight="bold" fill="#4A6FA5">{html.escape(title)}</text>')

lane(14, 250, "韌體：編譯、燒錄、配網")
box(24, 74, 150, 74, "上游韌體", ["78/xiaozhi-esp32", "v2.5.2"], "up")
box(204, 44, 240, 196, "firmware/build.sh", ["複製上游到 build/fw-src", "4 MB 分割表（同出廠）", "OTA URL 指向筆電 bridge", "介面語言 zh-TW", "套 patches/0001 相框與圖示", "產生 OLED 圖片 C 陣列"])
box(474, 74, 170, 74, "ESP-IDF v6.1 容器", ["merged-binary.bin"], "run")
box(674, 74, 170, 74, "firmware/flash.sh", ["esptool 容器，經 USB"], "run")
box(874, 74, 130, 74, "ESP32-C3", ["寫進 flash"], "dev")
box(1034, 74, 190, 74, "provision-wifi.sh", ["暫連 Xiaozhi-XXXX 熱點", "送 Wi-Fi 帳密"])
box(24, 172, 150, 60, "assets/private/", ["全家福（不進版控）"], "secret", dash=True)
arrow([(174, 111), (202, 111)])
arrow([(174, 202), (202, 202)])
arrow([(444, 111), (472, 111)])
arrow([(644, 111), (672, 111)])
arrow([(844, 111), (872, 111)], hot=True)
arrow([(1034, 111), (1006, 111)])
o.append('<text x="1110" y="170" text-anchor="middle" font-size="12" fill="#C0504D">燒錄會清掉 NVS，要重新配網</text>')

lane(282, 264, "Bridge：設定、啟動")
box(24, 330, 170, 62, "server/.env", ["API key、模型、Wi-Fi"], "secret")
box(24, 420, 170, 62, "config.template.yaml", ["prompt、模組選擇"])
box(234, 375, 170, 62, "render-config.sh", ["envsubst 代入"], "run")
box(444, 330, 200, 62, "data/.config.yaml", ["權限 600，不進版控"], "secret")
box(444, 420, 200, 80, "server/patches/", ["openai_responses.py", "helloHandle.py"])
box(694, 360, 220, 100, "docker compose up", ["官方映像 server_0.9.8", "掛載 .config.yaml 與 patches", "（唯讀）"], "run")
box(964, 360, 220, 100, "xz5cm-server", [":8003 OTA 介面", ":8000 WebSocket", "連 OpenAI、Edge TTS"], "run")
arrow([(194, 361), (214, 361), (214, 400), (232, 400)])
arrow([(194, 451), (214, 451), (214, 412), (232, 412)])
arrow([(404, 406), (424, 406), (424, 361), (442, 361)])
arrow([(644, 361), (670, 361), (670, 392), (692, 392)])
arrow([(644, 460), (670, 460), (670, 428), (692, 428)])
arrow([(914, 410), (962, 410)], hot=True)

# 兩條流程的接點
arrow([(900, 148), (900, 250), (1074, 250), (1074, 358)], "開機打 OTA URL，拿到 WebSocket 位址", 780, 214, hot=True, dash=True)
o.append("</svg>")
open(sys.argv[1], "w", encoding="utf-8").write("\n".join(o))
