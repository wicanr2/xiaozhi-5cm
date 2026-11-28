"""端對端測試：用筆電喇叭播語音給亮亮聽，從序列埠 log 等它的反應。
每輪：喚醒詞 → 等連上 OpenAI → 問問題 → 等回覆播完 → 說拜拜 → 等對話結束。
用法（容器內，需 PulseAudio）: e2e_speaker.py <序列埠 log> <音檔目錄> <輪數>
音檔為 24 kHz 16-bit 單聲道 raw PCM：wake_*.pcm、q_*.pcm、bye.pcm。"""
import glob, os, re, subprocess, sys, time

LOG, CLIPS, ROUNDS = sys.argv[1], sys.argv[2], int(sys.argv[3])
wakes = sorted(glob.glob(f"{CLIPS}/wake_*.pcm"))
questions = sorted(glob.glob(f"{CLIPS}/q_*.pcm"))

f = open(LOG, encoding="utf-8", errors="replace")
f.seek(0, os.SEEK_END)
T0 = time.time()

def say(msg):
    print(f"[{time.time() - T0:6.1f}s] {msg}", flush=True)

def play(path):
    say(f"播放 {os.path.basename(path)}")
    subprocess.run(["paplay", "--raw", "--format=s16le", "--rate=24000", "--channels=1",
                    "--volume=65536", path], check=False)

FATAL = re.compile(r"abort\(\)|Guru|panic|alloc.*failed|rst:0x")
def wait(pattern, timeout):
    """等 log 出現 pattern；途中把重要的行印出來。回傳符合的行或 None。"""
    rx = re.compile(pattern)
    end = time.time() + timeout
    while time.time() < end:
        line = f.readline()
        if not line:
            time.sleep(0.1)
            continue
        line = line.rstrip()
        if re.search(r"喚醒詞「|OpenAI 就緒|>>|<<|工具|查詢完成|查詢失敗|對話結束|對話失敗|大訊息|回覆狀態|逾時|\[heap\]|OpenAI error|解析失敗|解碼失敗", line) or FATAL.search(line):
            say("  裝置 " + re.sub(r"^I \(\d+\) xiaoyou(::\w+)?: ", "", line))
        if FATAL.search(line):
            raise SystemExit("裝置當機或重開機")
        if rx.search(line):
            return line
    return None

ok = 0
for r in range(1, ROUNDS + 1):
    say(f"=== 第 {r} 輪 ===")
    woke = False
    for w in wakes[r % len(wakes):] + wakes[: r % len(wakes)]:
        play(w)
        if wait(r"喚醒詞「", 5):
            woke = True
            break
    if not woke:
        say("喚醒失敗（所有聲線都沒觸發）")
        time.sleep(5)
        continue
    if not wait(r"OpenAI 就緒", 25):
        say("連線逾時"); continue
    time.sleep(1.5)
    play(questions[(r - 1) % len(questions)])
    if not wait(r">> ", 12):
        say("沒有聽到問題（無轉錄）")
    if not wait(r"\[heap\] 回覆完成", 60):
        say("回覆逾時"); continue
    time.sleep(1.5)
    play(f"{CLIPS}/bye.pcm")
    if wait(r"對話結束", 40) and wait(r"\[heap\] 回到待機", 10):
        ok += 1
    time.sleep(4)
say(f"完成 {ok}/{ROUNDS} 輪")
