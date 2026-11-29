# OLED 中文點陣產生器：Pillow + 縫合像素字型（Fusion Pixel Font 12px 等寬，台灣字形，SIL OFL 1.1）。
# 字型只在建置時用來產生點陣，韌體內只有用到的字。
FROM python:3.12-slim
RUN pip install --no-cache-dir pillow==11.3.0
ARG FONT_URL=https://github.com/TakWolf/fusion-pixel-font/releases/download/2026.11.10/fusion-pixel-font-12px-monospaced-otf-v2026.11.10.zip
ARG FONT_SHA256=92aa7958879fb9bbf0f8518184a9641b83dd9543397bdf5d1c53cb6cd75c111a
RUN python -I -c "import hashlib,io,urllib.request,zipfile; \
d=urllib.request.urlopen('$FONT_URL',timeout=300).read(); \
assert hashlib.sha256(d).hexdigest()=='$FONT_SHA256','sha256 不符'; \
z=zipfile.ZipFile(io.BytesIO(d)); \
open('/opt/fusion-pixel-12px-monospaced-zh_tw.otf','wb').write(z.read('fusion-pixel-12px-monospaced-zh_tw.otf')); \
open('/opt/OFL.txt','wb').write(z.read('OFL.txt'))"
WORKDIR /work
