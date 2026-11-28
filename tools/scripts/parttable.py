"""列出映像檔 0x8000 的 ESP 分割表。用法: parttable.py <image.bin>"""
import struct, sys
data = open(sys.argv[1], "rb").read()[0x8000:0x9000]
for i in range(0, len(data), 32):
    e = data[i:i+32]
    if e[:2] != b"\xaa\x50":
        break
    _, typ, sub, off, size, name, flags = struct.unpack("<2sBBII16sI", e)
    print(f"{name.rstrip(b'\0').decode():<12} type={typ:#04x} sub={sub:#04x} off={off:#08x} size={size:#08x}")
