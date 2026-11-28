# [xiaozhi-5cm] 新增檔案，掛載到 core/utils/zhtw.py。
# 把 bridge 送往裝置（字幕）與送往 TTS（語音）的文字轉成台灣繁體用字與用詞。
#
# 規則：
# 1. 文字裡有「只出現在簡體」的字才轉換。LLM 依 prompt 多半已輸出繁體，這類文字原樣送出。
#    s2twp 對繁體輸入也會套台灣 IT 詞彙，例如 打開 -> 開啟、類型 -> 型別、支持 -> 支援，
#    所以不對繁體文字做轉換。字表由 server/Dockerfile 建置時從 OpenCC 字典產生。
# 2. 需要轉換時用 OpenCC 的 s2twp：簡轉繁，再套台灣字形與慣用詞（例如 软件 -> 軟體）。
# 3. 少數日常用語會被 s2twp 當成 IT 詞彙改掉，列在 _KEEP_PHRASES，只做字形轉換。
# 缺套件、缺字表或轉換失敗時，原文照送或退回一律轉換，不中斷對話。
import threading

# 直接用 loguru 的全域 logger。服務啟動時 config.logger.setup_logging 已設定好它的格式；
# 不呼叫 setup_logging 是為了讓本模組不依賴設定檔，單獨 import 也能測試。
from loguru import logger

TAG = __name__

_CONFIG = "s2twp"
_SIMPLIFIED_CHARS_FILE = "/opt/xz5cm/simplified_chars.txt"

# 簡體寫法 -> 保留的繁體寫法。s2twp 會把它們改成右側註解的 IT 詞彙，對語音助理的日常對話不合適。
_KEEP_PHRASES = {
    "类型": "類型",  # 型別
    "打开": "打開",  # 開啟
    "支持": "支持",  # 支援
    "对象": "對象",  # 物件
    "菜单": "菜單",  # 選單
    "窗口": "窗口",  # 視窗
}
# 簡繁混雜的句子也會整句轉換，所以繁體寫法同樣要保護
_KEEP_PHRASES.update({keep: keep for keep in list(_KEEP_PHRASES.values())})
# 轉換前先把保留詞換成私用區字元，OpenCC 不會動它們，轉完再換回保留的寫法
_PLACEHOLDER_BASE = 0xF0000

_converter = None
_simplified_chars = None
_loaded = False
_lock = threading.Lock()


def _load():
    global _converter, _simplified_chars, _loaded
    if _loaded:
        return
    with _lock:
        if _loaded:
            return
        try:
            import opencc

            _converter = opencc.OpenCC(_CONFIG)
            logger.bind(tag=TAG).info(f"OpenCC 已載入，轉換設定 {_CONFIG}")
        except Exception as e:
            logger.bind(tag=TAG).error(f"OpenCC 載入失敗，文字不做簡繁轉換: {e}")
        try:
            with open(_SIMPLIFIED_CHARS_FILE, encoding="utf-8") as f:
                _simplified_chars = frozenset(line.strip() for line in f if line.strip())
            logger.bind(tag=TAG).info(f"簡體字表 {len(_simplified_chars)} 字")
        except Exception as e:
            logger.bind(tag=TAG).warning(f"讀不到簡體字表，所有文字都轉換: {e}")
        _loaded = True


def has_simplified(text):
    """文字裡有只出現在簡體的字就回傳 True。沒有字表時一律回傳 True。"""
    _load()
    if _simplified_chars is None:
        return True
    return any(ch in _simplified_chars for ch in text)


def to_tw(text):
    """簡體轉台灣繁體。非字串、空字串或已是繁體的文字原樣回傳。"""
    if not isinstance(text, str) or not text:
        return text
    _load()
    if _converter is None or not has_simplified(text):
        return text
    try:
        marked = text
        restore = {}
        for i, (src, keep) in enumerate(_KEEP_PHRASES.items()):
            if src in marked:
                mark = chr(_PLACEHOLDER_BASE + i)
                marked = marked.replace(src, mark)
                restore[mark] = keep
        with _lock:
            out = _converter.convert(marked)
        for mark, keep in restore.items():
            out = out.replace(mark, keep)
        return out
    except Exception as e:
        logger.bind(tag=TAG).warning(f"簡繁轉換失敗，原文照送: {e}")
        return text
