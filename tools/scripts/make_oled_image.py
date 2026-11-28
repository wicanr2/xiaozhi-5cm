"""把圖片轉成 LVGL v9 的 1-bit 索引色（LV_COLOR_FORMAT_I1）C 陣列，給 SSD1306 OLED 用。

esp_lvgl_port 把亮的像素關掉、暗的像素點亮（esp_lvgl_port_disp.c 的 blue > 16 判斷），
所以照片亮處要對應 LVGL 黑色（會亮的點），否則 OLED 上會變負片。

用法:
  make_oled_image.py <輸入> <C 變數名> <寬> <高> <輸出.c> <預覽.png>
      [--crop x0,y0,x1,y1] [--contrast 1.4] [--mode dither|threshold] [--threshold 128]
      [--channel L|R|G|B] [--invert] [--raw out.raw]
  --raw：另外輸出逐列打包的 1-bit 點陣（MSB 在左，1 = 點亮），給 Rust 版用
  --channel B：用藍色通道取亮度。黃色背景的藍色分量低、膚色高，臉會比背景亮。
"""
import argparse
from PIL import Image, ImageEnhance, ImageOps

ap = argparse.ArgumentParser()
ap.add_argument("src"); ap.add_argument("name"); ap.add_argument("w", type=int); ap.add_argument("h", type=int)
ap.add_argument("out_c"); ap.add_argument("preview")
ap.add_argument("--crop"); ap.add_argument("--contrast", type=float, default=1.4)
ap.add_argument("--mode", default="dither"); ap.add_argument("--threshold", type=int, default=128)
ap.add_argument("--channel", default="L"); ap.add_argument("--invert", action="store_true")
ap.add_argument("--raw")
a = ap.parse_args()

img = Image.open(a.src).convert("RGBA").convert("RGB")
if a.crop:
    img = img.crop(tuple(int(v) for v in a.crop.split(",")))
img = ImageOps.fit(img, (a.w, a.h), Image.LANCZOS)
g = img.convert("L") if a.channel == "L" else img.getchannel(a.channel)
g = ImageOps.autocontrast(g, cutoff=1)
if a.invert:
    g = ImageOps.invert(g)
g = ImageEnhance.Contrast(g).enhance(a.contrast)
if a.mode == "dither":
    bw = g.convert("1", dither=Image.FLOYDSTEINBERG)
else:
    bw = g.point(lambda v: 255 if v >= a.threshold else 0, "1")

# lit[y][x] = True 表示 OLED 這一點要亮（原圖亮處）
px = bw.load()
lit = [[px[x, y] != 0 for x in range(a.w)] for y in range(a.h)]

stride = (a.w + 7) // 8
data = bytearray()
# 調色盤：index 0 = 白（OLED 熄滅），index 1 = 黑（OLED 點亮），ARGB8888 以 B,G,R,A 排列
data += bytes([0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0xFF])
for row in lit:
    for bx in range(stride):
        byte = 0
        for bit in range(8):
            x = bx * 8 + bit
            if x < a.w and row[x]:
                byte |= 0x80 >> bit
        data.append(byte)

lines = [", ".join(f"0x{b:02x}" for b in data[i:i + 16]) for i in range(0, len(data), 16)]
with open(a.out_c, "w", encoding="utf-8") as f:
    f.write(f"// 由 tools/scripts/make_oled_image.py 產生，勿手改。{a.w}x{a.h} LV_COLOR_FORMAT_I1\n")
    f.write('#include <lvgl.h>\n\n')
    f.write(f"static const uint8_t {a.name}_map[] = {{\n    " + ",\n    ".join(lines) + "\n};\n\n")
    f.write(f"const lv_image_dsc_t {a.name} = {{\n")
    f.write("    .header = {\n        .magic = LV_IMAGE_HEADER_MAGIC,\n        .cf = LV_COLOR_FORMAT_I1,\n")
    f.write(f"        .w = {a.w},\n        .h = {a.h},\n        .stride = {stride},\n    }},\n")
    f.write(f"    .data_size = sizeof({a.name}_map),\n    .data = {a.name}_map,\n}};\n")

if a.raw:
    raw = bytearray()
    for row in lit:
        for bx in range(stride):
            byte = 0
            for bit in range(8):
                x = bx * 8 + bit
                if x < a.w and row[x]:
                    byte |= 0x80 >> bit
            raw.append(byte)
    open(a.raw, "wb").write(raw)

# 預覽：模擬 OLED（黑底、亮點藍白），放大 4 倍
prev = Image.new("RGB", (a.w, a.h), (0, 0, 0))
pp = prev.load()
for y in range(a.h):
    for x in range(a.w):
        if lit[y][x]:
            pp[x, y] = (200, 230, 255)
prev.resize((a.w * 4, a.h * 4), Image.NEAREST).save(a.preview)
print(f"{a.name}: {a.w}x{a.h}, {len(data)} bytes")
