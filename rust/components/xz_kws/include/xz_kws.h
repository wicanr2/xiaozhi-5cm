// 亮亮：喚醒詞偵測（TFLite Micro audio frontend + TFLite Micro 推論）的 C 介面，給 Rust 呼叫。
// 特徵設定必須與訓練端 pymicro-features 2.0.2 完全相同（見 docs/06-wake-word-plan.md）。
#pragma once
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/// 載入模型並配置 tensor arena。window_frames 為模型輸入幀數，stride_frames 為每隔幾幀推論一次。成功回 0。
int xz_kws_init(const uint8_t *model, size_t model_len, size_t arena_bytes, int window_frames, int stride_frames);
/// 餵 16 kHz 16-bit 單聲道 PCM。這次呼叫中若有推論，回傳最後一次的喚醒機率 0 到 255，否則回 -1。
int xz_kws_feed(const int16_t *pcm16k, int samples);
/// 清空特徵緩衝與 frontend 狀態（對話結束回到待機時呼叫）。
void xz_kws_reset(void);
/// 實際用掉的 arena bytes（init 後才有意義）。
size_t xz_kws_arena_used(void);
/// 對話中暫停偵測：釋放直譯器與 tensor arena，把記憶體讓給對話。成功回 0。
int xz_kws_suspend(void);
/// 回到待機時恢復偵測：重新配置 arena 並清空狀態。成功回 0。
int xz_kws_resume(void);

#ifdef __cplusplus
}
#endif
