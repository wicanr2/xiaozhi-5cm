// 小又：ES8311 + I2S 全雙工的薄 C 包裝，給 Rust 透過 bindgen 呼叫。
// 移植自 xiaozhi-esp32 v2.5.2 的 Es8311AudioCodec 與 xmini-c3-v3 板子的 I2C 初始化（MIT）。
#pragma once
#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/// 初始化 I2C、I2S 與 ES8311。sample_rate 為 codec 的收放取樣率（xmini-c3-v3 用 24000）。成功回 0。
int xz_audio_init(int sample_rate, int volume, float input_gain_db);
/// 讀麥克風：單聲道 16-bit，阻塞直到讀滿 samples 個樣本。成功回 0。
int xz_audio_read(int16_t *buf, int samples);
/// 播放：單聲道 16-bit，阻塞直到寫完。成功回 0。
int xz_audio_write(const int16_t *buf, int samples);
/// 喇叭音量 0 到 100。
int xz_audio_set_volume(int volume);
/// 功放開關（不播放時關掉可省電、減少底噪）。
void xz_audio_enable_pa(bool on);
/// 共用的 I2C master bus（i2c_master_bus_handle_t），SSD1306 螢幕也掛在這條匯流排上。
void *xz_audio_i2c_bus(void);

#ifdef __cplusplus
}
#endif
