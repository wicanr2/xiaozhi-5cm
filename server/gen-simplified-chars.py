# 建置映像時執行：從 OpenCC 的 STCharacters 字典找出「只出現在簡體」的字，寫成一行一字的清單。
# 判斷方式：STCharacters 每列是「簡體字<TAB>繁體候選...」。候選裡不含該字本身，
# 代表它在繁體文字裡不會出現（例如 这 -> 這）。「台 -> 臺 檯 颱 台」這類候選含自己的字，
# 繁體文字也會用到，不列入。patches/zhtw.py 用這份清單判斷一段文字是否需要轉換。
import sys

src, dst = sys.argv[1], sys.argv[2]
chars = []
with open(src, encoding="utf-8") as f:
    for line in f:
        parts = line.rstrip("\n").split("\t")
        if len(parts) != 2:
            continue
        key, cands = parts[0], parts[1].split(" ")
        if len(key) == 1 and key not in cands:
            chars.append(key)
with open(dst, "w", encoding="utf-8") as f:
    f.write("\n".join(sorted(chars)) + "\n")
print(f"simplified-only chars: {len(chars)}")
