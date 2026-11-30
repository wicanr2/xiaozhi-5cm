"""從亮亮的指令介面讀回螢幕畫面（screen.dump），存成 PNG 與動畫 GIF。由 tools/screenshot.sh 在容器內執行。

用法: screenshot.sh <輸出目錄> [--host 名稱.local 或 IP] [--keep-photo]
依序切到各個畫面截圖，最後切回待機。只在待機時執行（對話中畫面會被對話流程蓋掉）。

全家福預設遮掉：左半邊 64x64 換成「全家福（不公開）」的框，這樣截圖才能放進公開的 repo。
--keep-photo 保留原畫面，只給自己看，不要上傳。
"""
import argparse, base64, json, sys, time
from pathlib import Path

sys.path.insert(0, "/repo/tools")
import ctl  # noqa: E402

from PIL import Image, ImageDraw, ImageFont  # noqa: E402

W, H = 128, 64
SCALE = 5
FONT = "/opt/fusion-pixel-12px-monospaced-zh_tw.otf"
ON, OFF, BG = (205, 235, 255), (14, 18, 24), (0, 0, 0)

# (檔名, 畫面名稱, 動畫)
SHOTS = [
    ("hello", "hello", False),
    ("wifi", "wifi", False),
    ("standby", "standby", False),
    ("connecting", "connecting", False),
    ("listening", "listening", True),
    ("speaking", "speaking", True),
    ("searching", "searching", True),
    ("singing", "singing", True),
    ("error", "error", False),
]


def decode(fb_b64):
    """SSD1306 頁面排列：第 p 頁第 x 欄一個 byte，bit n 是 y = p*8+n"""
    fb = base64.b64decode(fb_b64)
    img = Image.new("1", (W, H), 0)
    px = img.load()
    for p in range(H // 8):
        for x in range(W):
            b = fb[p * W + x]
            for n in range(8):
                if b >> n & 1:
                    px[x, p * 8 + n] = 1
    return img


def has_photo(img):
    """待機畫面左半邊有大量點亮的像素才當作有全家福（沒有照片時是置中的太陽圖示）"""
    left = img.crop((0, 0, 64, 64))
    return sum(left.getdata()) > 400


def mask_photo(img):
    img = img.copy()
    d = ImageDraw.Draw(img)
    d.rectangle((0, 0, 63, 63), fill=0)
    d.rounded_rectangle((3, 3, 60, 60), radius=6, outline=1)
    font = ImageFont.truetype(FONT, 12)
    for text, y in (("全家福", 18), ("不公開", 34)):
        w = font.getlength(text)
        d.text(((64 - w) / 2, y), text, font=font, fill=1)
    return img


# 連線中與出錯畫面整頁顯示 AP、IP、MAC（rust/src/ui.rs draw_info），公開截圖換成示意值
NET_SCREENS = {"connecting": 17, "error": 26}
NET_PLACEHOLDER = ["AP 家裡的Wi-Fi", "IP 192.168.x.x", "MAC xx:xx:xx:xx:xx:xx"]


def mask_net(img, top):
    img = img.copy()
    d = ImageDraw.Draw(img)
    d.rectangle((0, top, 127, 63), fill=0)
    font = ImageFont.truetype(FONT, 12)
    step = 16 if top == 17 else 13
    for i, text in enumerate(NET_PLACEHOLDER):
        d.text((0, top + step * i - 1), text, font=font, fill=1)
    return img


def render(img):
    """放大成 OLED 的樣子：亮點偏藍白、暗點深灰，點與點之間留 1 px 縫"""
    out = Image.new("RGB", (W * SCALE + 40, H * SCALE + 40), BG)
    d = ImageDraw.Draw(out)
    px = img.load()
    for y in range(H):
        for x in range(W):
            x0, y0 = 20 + x * SCALE, 20 + y * SCALE
            d.rectangle((x0, y0, x0 + SCALE - 2, y0 + SCALE - 2), fill=ON if px[x, y] else OFF)
    return out


def main():
    env = ctl.load_env(ctl.ENV_PATH)
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("--host", default=env.get("MDNS_HOSTNAME", "liangliang") + ".local")
    ap.add_argument("--keep-photo", action="store_true")
    ap.add_argument("--anim", metavar="主題", help="請亮亮畫一段動畫，把各格存成 anim-<主題>.gif（全螢幕動畫，不含全家福）")
    ap.add_argument("--anim-file", metavar="JSON", help="播放存下來的動畫 JSON（不呼叫模型），存成 anim-<檔名>.gif")
    a = ap.parse_args()
    ip = ctl.mdns_resolve(a.host) if a.host.endswith(".local") else a.host
    c = ctl.Conn(ip, env["CONTROL_TOKEN"])
    if not c.call({"cmd": "status"}).get("standby"):
        sys.exit("亮亮正在對話，等回到待機再截圖")
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)

    def grab():
        return decode(c.call({"cmd": "screen.dump"})["fb"])

    if a.anim or a.anim_file:
        c.call({"cmd": "screen.show", "name": "standby"})
        time.sleep(0.5)
        base = grab().tobytes()
        if a.anim_file:
            c.call({"cmd": "anim.play", "anim": json.load(open(a.anim_file, encoding="utf-8"))})
        else:
            c.call({"cmd": "anim", "idea": a.anim})
        # 等模型編排（約 10 到 20 秒），畫面離開待機就開始收集不同的格
        t_end = time.time() + 60
        while time.time() < t_end and grab().tobytes() == base:
            time.sleep(0.3)
        # 模型一格一格寫、畫面一格一格出現，收完再完整播放：收集到連續 8 秒沒有新的一格為止
        frames, seen, t_new, t_end = [], set(), time.time(), time.time() + 90
        while time.time() < t_end and time.time() - t_new < 8:
            im = grab()
            k = im.tobytes()
            if k != base and k not in seen:
                seen.add(k)
                frames.append(im)
                t_new = time.time()
        if not frames:
            sys.exit("沒有收到動畫")
        imgs = [render(f) for f in frames]
        name = out / f"anim-{a.anim or Path(a.anim_file).stem}.gif"
        imgs[0].save(name, save_all=True, append_images=imgs[1:], duration=250, loop=0)
        print(f"{name.name}：{len(frames)} 格")
        return

    c.call({"cmd": "screen.show", "name": "standby"})
    time.sleep(0.5)
    photo = has_photo(grab())
    fix = (lambda im: im) if (a.keep_photo or not photo) else mask_photo
    print(f"全家福：{'有，' + ('保留' if a.keep_photo else '已遮掉') if photo else '沒有'}")

    for fname, screen, anim in SHOTS:
        c.call({"cmd": "screen.show", "name": screen})
        time.sleep(0.4)
        if not anim:
            im = fix(grab())
            if screen in NET_SCREENS:
                im = mask_net(im, NET_SCREENS[screen])
            render(im).save(out / f"{fname}.png")
            print(f"{fname}.png")
            continue
        # 動畫每 220 ms 換一張、4 張一輪（說話動畫第 2、4 張相同）。連續讀取記下每次換圖，
        # 取第一次換圖之後的 4 張；讀一次約幾十 ms，不會漏張
        changes, last, t_end = [], None, time.time() + 3
        while time.time() < t_end and len(changes) < 5:
            im = grab()
            if last is not None and im.tobytes() != last.tobytes():
                changes.append(im)
            last = im
        frames = [fix(im) for im in changes[:4]] or [fix(last)]
        imgs = [render(f) for f in frames]
        imgs[0].save(out / f"{fname}.gif", save_all=True, append_images=imgs[1:], duration=220, loop=0)
        imgs[0].save(out / f"{fname}.png")
        print(f"{fname}.gif（{len(frames)} 張）")
    c.call({"cmd": "screen.show", "name": "standby"})


main()
