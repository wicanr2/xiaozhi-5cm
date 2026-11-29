"""比對 HEAP_WALK=1 韌體在序列埠印出的 heap 區塊清單，找出跨輪一直留著的新區塊。

用法: heapwalk_diff.py <序列埠 log>
log 裡每次走訪以「[walk] <標籤> 開始」起頭，接著是「W <位址> <大小> <開頭 8 bytes>」。
對每一次走訪 k，列出「在 k 出現、k-1 沒有、之後每一次都還在」的區塊：這些是洩漏嫌疑。
"""
import re, sys
from collections import Counter

dumps, cur = [], None
for line in open(sys.argv[1], encoding="utf-8", errors="replace"):
    m = re.search(r"\[walk\] (.+) 開始", line)
    if m:
        cur = {"tag": m.group(1), "blocks": {}}
        dumps.append(cur)
        continue
    if "[walk]" in line and "結束" in line:
        cur = None
        continue
    m = re.match(r"W ([0-9a-f]{8})\s+(\d+) ([0-9a-f]{16})", line.strip())
    if m and cur is not None:
        cur["blocks"][(m.group(1), int(m.group(2)))] = m.group(3)

def text(h):
    b = bytes.fromhex(h)
    return "".join(chr(c) if 32 <= c < 127 else "." for c in b)

print(f"{len(dumps)} 次走訪")
for d in dumps:
    print(f"  {d['tag']}: {len(d['blocks'])} 塊，{sum(s for _, s in d['blocks'])} bytes")
for k in range(1, len(dumps)):
    prev, now = dumps[k - 1]["blocks"], dumps[k]["blocks"]
    later = [dumps[j]["blocks"] for j in range(k + 1, len(dumps))]
    new = [key for key in now if key not in prev]
    stay = [key for key in new if all(key in l for l in later)]
    gone = [key for key in prev if key not in now]
    print(f"\n== {dumps[k]['tag']}：新增 {len(new)} 塊 {sum(s for _, s in new)} bytes，"
          f"消失 {len(gone)} 塊 {sum(s for _, s in gone)} bytes，新增且之後都在 {len(stay)} 塊 {sum(s for _, s in stay)} bytes")
    for addr, size in sorted(stay, key=lambda x: -x[1]):
        h = now[(addr, size)]
        print(f"   {addr} {size:5}  {h}  {text(h)}")
    sizes = Counter(s for _, s in new)
    print("   新增大小分布：", ", ".join(f"{s}x{c}" for s, c in sizes.most_common(12)))
