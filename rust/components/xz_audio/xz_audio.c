// 小又：ES8311 + I2S 全雙工。移植自 xiaozhi-esp32 v2.5.2 main/audio/codecs/es8311_audio_codec.cc
// 與 main/boards/xmini/c3-v3/xmini_c3_board.cc（MIT）。腳位見 xmini/c3-v3/config.h。
#include "xz_audio.h"

#include <driver/gpio.h>
#include <driver/i2c_master.h>
#include <driver/i2s_std.h>
#include <esp_codec_dev.h>
#include <esp_codec_dev_defaults.h>
#include <esp_log.h>
#include <freertos/FreeRTOS.h>
#include <freertos/task.h>

#define TAG "xz_audio"

#define PIN_MCLK GPIO_NUM_8
#define PIN_WS GPIO_NUM_5
#define PIN_BCLK GPIO_NUM_7
#define PIN_DIN GPIO_NUM_6
#define PIN_DOUT GPIO_NUM_4
#define PIN_PA GPIO_NUM_10
#define PIN_SDA GPIO_NUM_0
#define PIN_SCL GPIO_NUM_1
#define DMA_DESC_NUM 6
#define DMA_FRAME_NUM 240

static i2c_master_bus_handle_t s_i2c_bus;
static i2s_chan_handle_t s_tx, s_rx;
static const audio_codec_data_if_t *s_data_if;
static const audio_codec_ctrl_if_t *s_ctrl_if;
static const audio_codec_gpio_if_t *s_gpio_if;
static const audio_codec_if_t *s_codec_if;
static esp_codec_dev_handle_t s_dev;

static int init_i2c(void) {
    i2c_master_bus_config_t cfg = {
        .i2c_port = I2C_NUM_0,
        .sda_io_num = PIN_SDA,
        .scl_io_num = PIN_SCL,
        .clk_source = I2C_CLK_SRC_DEFAULT,
        .glitch_ignore_cnt = 7,
        .intr_priority = 0,
        .trans_queue_depth = 0,
        .flags = {.enable_internal_pullup = 1},
    };
    esp_err_t err = i2c_new_master_bus(&cfg, &s_i2c_bus);
    if (err != ESP_OK) return err;
    // ES8311 的 7 位元位址是 0x18（esp_codec_dev 用 8 位元格式 0x30）
    return i2c_master_probe(s_i2c_bus, 0x18, 1000);
}

static int init_i2s(int sample_rate) {
    i2s_chan_config_t chan_cfg = {
        .id = I2S_NUM_0,
        .role = I2S_ROLE_MASTER,
        .dma_desc_num = DMA_DESC_NUM,
        .dma_frame_num = DMA_FRAME_NUM,
        .auto_clear_after_cb = true,
        .auto_clear_before_cb = false,
        .intr_priority = 0,
    };
    esp_err_t err = i2s_new_channel(&chan_cfg, &s_tx, &s_rx);
    if (err != ESP_OK) return err;

    i2s_std_config_t std_cfg = {
        .clk_cfg = {
            .sample_rate_hz = (uint32_t)sample_rate,
            .clk_src = I2S_CLK_SRC_DEFAULT,
            .ext_clk_freq_hz = 0,
            .mclk_multiple = I2S_MCLK_MULTIPLE_256,
        },
        .slot_cfg = {
            .data_bit_width = I2S_DATA_BIT_WIDTH_16BIT,
            .slot_bit_width = I2S_SLOT_BIT_WIDTH_AUTO,
            .slot_mode = I2S_SLOT_MODE_STEREO,
            .slot_mask = I2S_STD_SLOT_BOTH,
            .ws_width = I2S_DATA_BIT_WIDTH_16BIT,
            .ws_pol = false,
            .bit_shift = true,
            .left_align = true,
            .big_endian = false,
            .bit_order_lsb = false,
        },
        .gpio_cfg = {
            .mclk = PIN_MCLK,
            .bclk = PIN_BCLK,
            .ws = PIN_WS,
            .dout = PIN_DOUT,
            .din = PIN_DIN,
            .invert_flags = {.mclk_inv = false, .bclk_inv = false, .ws_inv = false},
        },
    };
    if ((err = i2s_channel_init_std_mode(s_tx, &std_cfg)) != ESP_OK) return err;
    if ((err = i2s_channel_init_std_mode(s_rx, &std_cfg)) != ESP_OK) return err;
    if ((err = i2s_channel_enable(s_tx)) != ESP_OK) return err;
    return i2s_channel_enable(s_rx);
}

int xz_audio_init(int sample_rate, int volume, float input_gain_db) {
    int err = init_i2c();
    if (err != 0) {
        ESP_LOGE(TAG, "I2C 找不到 ES8311 (%d)", err);
        return err;
    }
    if ((err = init_i2s(sample_rate)) != 0) {
        ESP_LOGE(TAG, "I2S 初始化失敗 (%d)", err);
        return err;
    }

    audio_codec_i2s_cfg_t i2s_cfg = {.port = I2S_NUM_0, .rx_handle = s_rx, .tx_handle = s_tx};
    s_data_if = audio_codec_new_i2s_data(&i2s_cfg);
    audio_codec_i2c_cfg_t i2c_cfg = {.port = I2C_NUM_0, .addr = ES8311_CODEC_DEFAULT_ADDR, .bus_handle = s_i2c_bus};
    s_ctrl_if = audio_codec_new_i2c_ctrl(&i2c_cfg);
    s_gpio_if = audio_codec_new_gpio();
    if (!s_data_if || !s_ctrl_if || !s_gpio_if) return -1;

    // 依初始化指南先把數位區塊重置數毫秒（同 Es8311AudioCodec::ResetCodec）
    uint8_t reset_value = 0x1F;
    s_ctrl_if->write_reg(s_ctrl_if, 0x00, 1, &reset_value, 1);
    vTaskDelay(pdMS_TO_TICKS(5));

    es8311_codec_cfg_t es_cfg = {0};
    es_cfg.ctrl_if = s_ctrl_if;
    es_cfg.gpio_if = s_gpio_if;
    es_cfg.codec_mode = ESP_CODEC_DEV_WORK_MODE_BOTH;
    es_cfg.pa_pin = PIN_PA;
    es_cfg.use_mclk = true;
    es_cfg.hw_gain.pa_voltage = 5.0;
    es_cfg.hw_gain.codec_dac_voltage = 3.3;
    es_cfg.pa_reverted = false;
    s_codec_if = es8311_codec_new(&es_cfg);
    if (!s_codec_if) return -2;

    esp_codec_dev_cfg_t dev_cfg = {
        .dev_type = ESP_CODEC_DEV_TYPE_IN_OUT,
        .codec_if = s_codec_if,
        .data_if = s_data_if,
    };
    s_dev = esp_codec_dev_new(&dev_cfg);
    if (!s_dev) return -3;
    esp_codec_dev_sample_info_t fs = {
        .bits_per_sample = 16,
        .channel = 1,
        .channel_mask = 0,
        .sample_rate = (uint32_t)sample_rate,
        .mclk_multiple = 0,
    };
    if ((err = esp_codec_dev_open(s_dev, &fs)) != 0) return err;
    esp_codec_dev_set_in_gain(s_dev, input_gain_db);
    esp_codec_dev_set_out_vol(s_dev, volume);
    ESP_LOGI(TAG, "ES8311 就緒：%d Hz，音量 %d，增益 %.0f dB", sample_rate, volume, input_gain_db);
    return 0;
}

int xz_audio_read(int16_t *buf, int samples) {
    return esp_codec_dev_read(s_dev, buf, samples * (int)sizeof(int16_t));
}

int xz_audio_write(const int16_t *buf, int samples) {
    return esp_codec_dev_write(s_dev, (void *)buf, samples * (int)sizeof(int16_t));
}

int xz_audio_set_volume(int volume) {
    return esp_codec_dev_set_out_vol(s_dev, volume);
}

void xz_audio_enable_pa(bool on) {
    gpio_set_level(PIN_PA, on ? 1 : 0);
}

void *xz_audio_i2c_bus(void) {
    return s_i2c_bus;
}
