"""產生喚醒詞「你好亮亮」的合成訓練資料，輸出 16 kHz 單聲道 wav。

類別：
  pos/     你好亮亮（正樣本）
  neg/     容易混淆的詞（你好、亮亮、你好小亮……）
  speech/  一般日常句子
來源：OpenAI TTS（gpt-4o-mini-tts，13 種聲線 × 多種語氣）與 Edge TTS（台灣、大陸中文聲線 × 語速、音高）。
已存在的檔案會略過，可以中斷後重跑。
用法（容器內，需 OPENAI_API_KEY 與網路）: synth.py <輸出目錄>
"""
import asyncio, hashlib, io, json, os, random, sys, urllib.request
from concurrent.futures import ThreadPoolExecutor

import numpy as np, soundfile as sf
from scipy.signal import resample_poly

OUT = sys.argv[1]
POS = ["你好亮亮", "你好，亮亮", "你好亮亮！"]
NEG = ["你好", "亮亮", "你好小亮", "你好亮", "好亮亮", "你好娘娘", "你好良良", "你好明明", "你好樂樂",
       "你好朋友", "你好小智", "你好老又", "你好嗎", "亮亮你好", "你好亮晶晶", "好漂亮", "你好涼",
       "你很亮", "你好啊", "晚安", "哈囉", "嘿亮亮", "天亮了", "月亮好亮", "你好棒", "李亮亮來了沒"]
SPEECH = [
    "今天天氣怎麼樣", "晚餐要吃什麼", "我們等一下去公園散步", "媽媽你看這個", "快去洗澡",
    "明天要上學記得早點睡", "電視聲音小一點", "冰箱裡還有牛奶嗎", "我的鉛筆不見了", "幫我拿一下遙控器",
    "爸爸回來了", "這個玩具好好玩", "今天學校老師說要交作業", "外面在下雨記得帶傘", "我肚子好餓",
    "可以再講一個故事嗎", "現在幾點了", "我們來畫畫好不好", "小心不要跌倒", "把碗拿到廚房",
    "週末要去阿嬤家", "這首歌好好聽", "你今天開心嗎", "我想喝水", "等一下要出門了",
    "妹妹在睡覺小聲一點", "這是什麼顏色", "我們一起來唱歌", "鞋子穿好了沒", "今天吃了什麼點心",
    "冷氣開太冷了", "我要看卡通", "手機借我一下", "電燈好亮喔", "晚上的月亮好圓",
    "你好我是新來的同學", "謝謝你幫我", "對不起我遲到了", "我們家的貓好可愛", "明天見",
]
OPENAI_VOICES = ["alloy", "echo", "fable", "onyx", "nova", "shimmer", "coral", "verse", "ballad", "ash", "sage", "marin", "cedar"]
STYLES_POS = ["正常語氣。", "像在叫小孩過來，親切地喊。", "很開心、有活力地說。", "小聲、輕輕地說。", "說得比較快。", "說得比較慢、清楚。", "像小女孩在說話。"]
STYLES_OTHER = ["正常語氣。", "很開心、有活力地說。", "說得比較快。"]

def save(path, x, sr):
    if sr != 16000:
        g = np.gcd(16000, sr)
        x = resample_poly(x, 16000 // g, sr // g)
    x = x / (np.max(np.abs(x)) + 1e-9) * 0.7
    os.makedirs(os.path.dirname(path), exist_ok=True)
    sf.write(path, x.astype(np.float32), 16000, subtype="PCM_16")

def name(kind, src, text, *variant):
    h = hashlib.sha1("|".join([text, *variant]).encode()).hexdigest()[:10]
    return os.path.join(OUT, kind, f"{src}-{h}.wav")

def openai_job(kind, text, voice, style):
    path = name(kind, "oai", text, voice, style)
    if os.path.exists(path):
        return 0
    body = json.dumps({"model": "gpt-4o-mini-tts", "voice": voice, "input": text,
                       "instructions": "用台灣口音的中文。" + style, "response_format": "pcm"}).encode()
    req = urllib.request.Request("https://api.openai.com/v1/audio/speech", data=body,
        headers={"Authorization": "Bearer " + os.environ["OPENAI_API_KEY"], "Content-Type": "application/json"})
    for attempt in range(3):
        try:
            pcm = urllib.request.urlopen(req, timeout=60).read()
            save(path, np.frombuffer(pcm, "<i2").astype(np.float32) / 32768, 24000)
            return 1
        except Exception as e:
            err = e
    print("OpenAI 失敗", voice, text, err, flush=True)
    return 0

async def edge_one(kind, text, voice, rate, pitch, sem):
    import edge_tts
    path = name(kind, "edge", text, voice, rate, pitch)
    if os.path.exists(path):
        return 0
    async with sem:
        for attempt in range(3):
            try:
                buf = io.BytesIO()
                async for chunk in edge_tts.Communicate(text, voice, rate=rate, pitch=pitch).stream():
                    if chunk["type"] == "audio":
                        buf.write(chunk["data"])
                buf.seek(0)
                x, sr = sf.read(buf, dtype="float32")
                if x.ndim > 1:
                    x = x.mean(axis=1)
                save(path, x, sr)
                return 1
            except Exception as e:
                err = e
                await asyncio.sleep(2)
    print("Edge 失敗", voice, text, err, flush=True)
    return 0

async def edge_all():
    import edge_tts
    voices = [v["ShortName"] for v in await edge_tts.list_voices() if v["Locale"] in ("zh-TW", "zh-CN")]
    print("Edge 中文聲線", len(voices), voices, flush=True)
    sem = asyncio.Semaphore(4)
    jobs = []
    rnd = random.Random(7)
    for v in voices:
        for t in POS:
            for rate in ("-20%", "+0%", "+20%"):
                for pitch in ("-8Hz", "+8Hz"):
                    jobs.append(edge_one("pos", t, v, rate, pitch, sem))
        for t in NEG:
            jobs.append(edge_one("neg", t, v, rnd.choice(["-10%", "+0%", "+10%"]), "+0Hz", sem))
        for t in rnd.sample(SPEECH, 12):
            jobs.append(edge_one("speech", t, v, "+0%", "+0Hz", sem))
    done = sum(await asyncio.gather(*jobs))
    print("Edge 完成", done, "/", len(jobs), flush=True)

def openai_all():
    jobs = []
    for v in OPENAI_VOICES:
        for t in POS:
            for st in STYLES_POS:
                jobs.append(("pos", t, v, st))
        for t in NEG:
            for st in STYLES_OTHER[:2]:
                jobs.append(("neg", t, v, st))
        for t in SPEECH:
            jobs.append(("speech", t, v, STYLES_OTHER[0]))
    with ThreadPoolExecutor(6) as ex:
        done = sum(ex.map(lambda j: openai_job(*j), jobs))
    print("OpenAI 完成", done, "/", len(jobs), flush=True)

if __name__ == "__main__":
    asyncio.run(edge_all())
    openai_all()
    for k in ("pos", "neg", "speech"):
        d = os.path.join(OUT, k)
        print(k, len(os.listdir(d)) if os.path.isdir(d) else 0, flush=True)
