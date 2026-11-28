"""特徵：pymicro-features 2.0.2（TFLite Micro audio microfrontend）。

規格寫死在該套件的 src/micro_features.cpp（init_cfg）：
  16 kHz、30 ms 窗、10 ms 步長、40 維、125 到 7500 Hz、
  noise reduction（smoothing_bits 10、even 0.025、odd 0.06、min_signal_remaining 0.05）、
  PCAN（strength 0.95、offset 80、gain_bits 21）、log scale（scale_shift 6）。
process_samples 每次只吃 160 樣本（10 ms，16-bit LE），回傳 0 或 40 個 float
（= uint16 輸出 × 0.0390625）。前兩次呼叫填窗不出幀，之後每次一幀。
第 k 幀（0 起算）涵蓋樣本 [160k, 160k + 480)。
裝置端用同一份 C 程式碼連續跑，所以這裡不做任何正規化。
"""
import numpy as np
from pymicro_features import MicroFrontend

SR = 16000
HOP = 160            # 10 ms
WIN = 480            # 30 ms
N_MEL = 40
N_FRAMES = 120       # 模型視窗 1.2 秒
FLOAT_SCALE = 0.0390625


def to_int16(x):
    """float（約 -1..1）轉 int16，超出範圍直接截斷（模擬 ADC 飽和）。"""
    return np.clip(np.round(x * 32767.0), -32768, 32767).astype("<i2")


class Frontend:
    def __init__(self):
        self.fe = MicroFrontend()

    def run(self, pcm16, reset=True):
        """pcm16: int16 陣列。回傳 [幀數, 40] float32。
        不足 160 的尾巴捨棄（裝置也是湊滿 10 ms 才送）。"""
        if reset:
            self.fe.reset()
        b = np.ascontiguousarray(pcm16, dtype="<i2").tobytes()
        n = len(b) // (HOP * 2)
        out = []
        for i in range(n):
            r = self.fe.process_samples(b[i * HOP * 2:(i + 1) * HOP * 2])
            if r.samples_read != HOP:
                raise RuntimeError(f"samples_read={r.samples_read}")
            if r.features:
                out.append(r.features)
        if not out:
            return np.zeros((0, N_MEL), np.float32)
        return np.asarray(out, np.float32)


def frame_end_sample(k):
    """第 k 幀最後一個樣本之後的位置（exclusive）。"""
    return HOP * k + WIN


def frames_covering(n_samples):
    """n_samples 長的音訊會產生幾幀。"""
    calls = n_samples // HOP
    return max(0, calls - 2)


def to_u16(feat):
    """float 特徵轉回 frontend 的原始 uint16（無損，用來省記憶體存快取）。"""
    return np.round(feat / FLOAT_SCALE).astype(np.uint16)


def from_u16(u):
    return u.astype(np.float32) * FLOAT_SCALE
