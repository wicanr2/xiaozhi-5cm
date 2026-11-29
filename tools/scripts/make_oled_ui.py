"""產生 OLED 介面用的點陣：中文字形表與聆聽、說話動畫。

用法（xz5cm-fontgen 容器內）:
  make_oled_ui.py --font <otf> --text <ui.rs> --out <目錄>
輸出：
  glyphs.raw  每字 30 bytes：Unicode 碼位（u32 LE）、寬度（u8）、保留（u8）、12 列 × 2 bytes（MSB 在左，1 = 點亮）
              收錄 <ui.rs> 雙引號字串裡出現的字，加上可列印 ASCII
  ear.raw     聆聽動畫，ANIM_W x ANIM_H，ANIM_FRAMES 張，逐列打包 1-bit（同 make_oled_image.py --raw）
  talk.raw    說話動畫，格式同上
  note.raw    唱歌動畫，格式同上
  preview.png 所有字與動畫放大 4 倍的預覽
"""
import argparse, re, struct
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

ANIM_W, ANIM_H, ANIM_FRAMES = 48, 34, 4
SS = 4  # 動畫先放大 4 倍畫，再縮小取門檻，弧線比較平順

ap = argparse.ArgumentParser()
ap.add_argument("--font", required=True)
ap.add_argument("--text", required=True)
ap.add_argument("--out", required=True)
a = ap.parse_args()
out = Path(a.out)


def pack(img):
    """1-bit 影像逐列打包，MSB 在左"""
    w, h = img.size
    px = img.load()
    stride = (w + 7) // 8
    buf = bytearray(stride * h)
    for y in range(h):
        for x in range(w):
            if px[x, y]:
                buf[y * stride + x // 8] |= 0x80 >> (x % 8)
    return bytes(buf)


# ---- 字形 ----
src = Path(a.text).read_text(encoding="utf-8")
chars = {chr(c) for c in range(0x20, 0x7F)}
for lit in re.findall(r'"((?:[^"\\]|\\.)*)"', src):
    chars |= set(lit)
font = ImageFont.truetype(a.font, 12)
glyphs = bytearray()
previews = []
for ch in sorted(chars):
    w = round(font.getlength(ch))
    if w <= 0 or w > 16:
        continue
    img = Image.new("1", (16, 12), 0)
    d = ImageDraw.Draw(img)
    d.fontmode = "1"
    d.text((0, 0), ch, font=font, fill=1)
    glyphs += struct.pack("<IBB", ord(ch), w, 0) + pack(img)
    previews.append(img.crop((0, 0, w, 12)))
(out / "glyphs.raw").write_bytes(glyphs)


# ---- 動畫 ----
def canvas():
    img = Image.new("L", (ANIM_W * SS, ANIM_H * SS), 0)
    return img, ImageDraw.Draw(img)


def finish(img):
    return img.resize((ANIM_W, ANIM_H), Image.LANCZOS).point(lambda v: 255 if v >= 110 else 0).convert("1")


def s(*v):
    return [x * SS for x in v]


def waves(d, cx, cy, radii):
    """以 (cx, cy) 為圓心、開口朝右的聲波弧線"""
    for r in radii:
        d.arc(s(cx - r, cy - r, cx + r, cy + r), -42, 42, fill=255, width=2 * SS)


def smooth(points, n=8):
    """Catmull-Rom 曲線，把控制點連成平滑折線"""
    out = []
    pts = [points[0]] + points + [points[-1]]
    for i in range(1, len(pts) - 2):
        p0, p1, p2, p3 = pts[i - 1], pts[i], pts[i + 1], pts[i + 2]
        for k in range(n):
            t = k / n
            out.append(tuple(0.5 * ((2 * p1[j]) + (-p0[j] + p2[j]) * t + (2 * p0[j] - 5 * p1[j] + 4 * p2[j] - p3[j]) * t * t
                                    + (-p0[j] + 3 * p1[j] - 3 * p2[j] + p3[j]) * t ** 3) * SS for j in range(2)))
    out.append(tuple(v * SS for v in points[-1]))
    return out


# 耳朵側面（開口朝右）：外耳輪由耳垂往上繞到頂端再往右下，內側耳輪與耳屏
EAR_OUTER = [(15, 31), (10, 30), (6, 25), (4, 17), (5, 9), (9, 3), (15, 1), (20, 3), (23, 8), (22, 14), (19, 19), (17, 23), (17, 27), (15, 31)]
EAR_INNER = [(10, 20), (9, 14), (11, 8), (15, 6), (18, 9), (17, 13), (14, 15)]


def ear(frame):
    img, d = canvas()
    d.line(smooth(EAR_OUTER), fill=255, width=2 * SS, joint="curve")
    d.line(smooth(EAR_INNER), fill=255, width=2 * SS, joint="curve")
    d.ellipse(s(12, 17, 15, 20), fill=255)
    # 聲波由外往內傳進耳朵：0 到 3 道
    waves(d, 22, 16, [22, 16, 10][:frame])
    return finish(img)


def talk(frame):
    img, d = canvas()
    # 嘴巴：閉、半開、全開、半開，聲波由嘴巴往右傳出
    h = [0, 4, 8, 4][frame]
    cx, cy = 13, 17
    if h == 0:
        d.arc(s(2, 6, 24, 20), 25, 155, fill=255, width=2 * SS)    # 微笑
    else:
        d.ellipse(s(cx - 11, cy - h, cx + 11, cy + h), outline=255, width=2 * SS)
        d.chord(s(cx - 6, cy + h - 6, cx + 6, cy + h), 180, 360, fill=255)  # 舌頭
    waves(d, 22, 17, [9, 15, 21][:[1, 2, 3, 2][frame]])
    return finish(img)


def eighth(d, x, y, flag=True):
    """八分音符：符頭左下、符桿往上、右側一條符尾"""
    d.ellipse(s(x, y + 9, x + 7, y + 14), fill=255)
    d.line(s(x + 6, y + 11, x + 6, y), fill=255, width=2 * SS)
    if flag:
        d.line(s(x + 6, y, x + 11, y + 5), fill=255, width=2 * SS)


def note(frame):
    img, d = canvas()
    # 兩個音符輪流上下跳，中間一組連桿音符
    bob = [0, -3, 0, 3][frame]
    eighth(d, 3, 10 + bob)
    d.ellipse(s(18, 17 - bob, 25, 22 - bob), fill=255)            # 連桿音符：兩個符頭
    d.ellipse(s(30, 15 - bob, 37, 20 - bob), fill=255)
    d.line(s(24, 19 - bob, 24, 6 - bob), fill=255, width=2 * SS)
    d.line(s(36, 17 - bob, 36, 4 - bob), fill=255, width=2 * SS)
    d.line(s(24, 6 - bob, 36, 4 - bob), fill=255, width=3 * SS)     # 符槓
    eighth(d, 38, 14 + bob, flag=frame % 2 == 0)
    return finish(img)


for name, fn in (("ear", ear), ("talk", talk), ("note", note)):
    frames = [fn(i) for i in range(ANIM_FRAMES)]
    (out / f"{name}.raw").write_bytes(b"".join(pack(f) for f in frames))
    previews += frames

# ---- 預覽 ----
W = 400
rows, x, y, rh = [], 0, 0, 0
sheet = Image.new("1", (W, 200), 0)
for p in previews:
    if x + p.width > W:
        x, y, rh = 0, y + rh + 2, 0
    sheet.paste(p, (x, y))
    x += p.width + 2
    rh = max(rh, p.height)
sheet = sheet.crop((0, 0, W, y + rh)).resize((W * 4, (y + rh) * 4), Image.NEAREST)
sheet.save(out / "preview.png")
print(f"{len(glyphs) // 30} 字，glyphs.raw {len(glyphs)} bytes；動畫 {ANIM_W}x{ANIM_H} x {ANIM_FRAMES}")
