"""畫 32x32 的笑臉太陽圖示（白底黑線，黑色在 OLED 上會亮）。用法: make_sun_icon.py <輸出.png>"""
import math, sys
from PIL import Image, ImageDraw

S = 32
img = Image.new("L", (S, S), 255)
d = ImageDraw.Draw(img)
c = (S - 1) / 2
# 光芒：8 道短線
for k in range(8):
    t = k * math.pi / 4
    r0, r1 = 11.5, 15
    d.line([(c + r0 * math.cos(t), c + r0 * math.sin(t)), (c + r1 * math.cos(t), c + r1 * math.sin(t))], fill=0, width=2)
# 臉
d.ellipse([c - 9, c - 9, c + 9, c + 9], fill=0)
d.ellipse([c - 7, c - 7, c + 7, c + 7], fill=255)
# 眼睛
d.rectangle([c - 4.5, c - 3.5, c - 2.5, c - 1], fill=0)
d.rectangle([c + 2.5, c - 3.5, c + 4.5, c - 1], fill=0)
# 微笑
d.arc([c - 4.5, c - 2, c + 4.5, c + 4.5], start=20, end=160, fill=0, width=2)
img.save(sys.argv[1])
