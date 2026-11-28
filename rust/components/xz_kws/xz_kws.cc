// 亮亮：喚醒詞偵測。frontend 設定照 pymicro-features 2.0.2 的 src/micro_features.cpp。
#include "xz_kws.h"

#include <cmath>
#include <cstring>

#include <esp_heap_caps.h>
#include <esp_log.h>

extern "C" {
#include "frontend.h"
#include "frontend_util.h"
}
#include "tensorflow/lite/micro/micro_interpreter.h"
#include "tensorflow/lite/micro/micro_mutable_op_resolver.h"
#include "tensorflow/lite/micro/schema/schema_generated.h"

#define TAG "xz_kws"
#define FEATURES 40

namespace {
FrontendConfig s_cfg;
FrontendState s_fe;
bool s_fe_ready = false;

uint8_t *s_arena = nullptr;
tflite::MicroInterpreter *s_interp = nullptr;
TfLiteTensor *s_in = nullptr;
TfLiteTensor *s_out = nullptr;
int s_window = 0, s_stride = 0;
int8_t *s_ring = nullptr;  // window × FEATURES，環形
const tflite::Model *s_model = nullptr;
size_t s_arena_bytes = 0;
int s_head = 0;            // 下一幀寫入位置
int s_filled = 0;
int s_since = 0;           // 距上次推論的幀數
float s_in_scale = 1.0f;
int s_in_zp = 0;

void init_frontend() {
    s_cfg.window.size_ms = 30;
    s_cfg.window.step_size_ms = 10;
    s_cfg.filterbank.num_channels = FEATURES;
    s_cfg.filterbank.lower_band_limit = 125.0f;
    s_cfg.filterbank.upper_band_limit = 7500.0f;
    s_cfg.noise_reduction.smoothing_bits = 10;
    s_cfg.noise_reduction.even_smoothing = 0.025f;
    s_cfg.noise_reduction.odd_smoothing = 0.06f;
    s_cfg.noise_reduction.min_signal_remaining = 0.05f;
    s_cfg.pcan_gain_control.enable_pcan = 1;
    s_cfg.pcan_gain_control.strength = 0.95f;
    s_cfg.pcan_gain_control.offset = 80.0f;
    s_cfg.pcan_gain_control.gain_bits = 21;
    s_cfg.log_scale.enable_log = 1;
    s_cfg.log_scale.scale_shift = 6;
    if (s_fe_ready) FrontendFreeStateContents(&s_fe);
    s_fe_ready = FrontendPopulateState(&s_cfg, &s_fe, 16000) != 0;
}

int run_inference() {
    // 由舊到新把環形緩衝排進輸入張量
    int8_t *dst = s_in->data.int8;
    for (int i = 0; i < s_window; i++) {
        int src = (s_head + i) % s_window;
        memcpy(dst + i * FEATURES, s_ring + src * FEATURES, FEATURES);
    }
    if (s_interp->Invoke() != kTfLiteOk) return -1;
    float p = (s_out->data.int8[0] - s_out->params.zero_point) * s_out->params.scale;
    int v = (int)lroundf(p * 255.0f);
    return v < 0 ? 0 : (v > 255 ? 255 : v);
}
}  // namespace

static tflite::MicroMutableOpResolver<12> *resolver_ptr();

extern "C" int xz_kws_init(const uint8_t *model, size_t model_len, size_t arena_bytes, int window_frames,
                           int stride_frames) {
    (void)model_len;
    init_frontend();
    if (!s_fe_ready) return -1;

    const tflite::Model *m = tflite::GetModel(model);
    if (m->version() != TFLITE_SCHEMA_VERSION) {
        ESP_LOGE(TAG, "模型 schema %lu 不符", (unsigned long)m->version());
        return -2;
    }
    s_model = m;
    s_arena_bytes = arena_bytes;
    if (xz_kws_resume() != 0) return -4;
    tflite::MicroInterpreter *interp = s_interp;
    if (s_in->type != kTfLiteInt8 || s_out->type != kTfLiteInt8) return -5;
    s_in_scale = s_in->params.scale;
    s_in_zp = s_in->params.zero_point;
    s_window = window_frames;
    s_stride = stride_frames;
    s_ring = (int8_t *)calloc((size_t)s_window * FEATURES, 1);
    if (!s_ring) return -6;
    xz_kws_reset();
    ESP_LOGI(TAG, "就緒：視窗 %d 幀、每 %d 幀推論、arena %u/%u bytes、輸入 scale %f zp %d", s_window, s_stride,
             (unsigned)interp->arena_used_bytes(), (unsigned)arena_bytes, s_in_scale, s_in_zp);
    return 0;
}

extern "C" int xz_kws_feed(const int16_t *pcm, int samples) {
    if (!s_interp || !s_fe_ready) return -1;
    int result = -1;
    while (samples > 0) {
        size_t read = 0;
        FrontendOutput out = FrontendProcessSamples(&s_fe, pcm, (size_t)samples, &read);
        pcm += read;
        samples -= (int)read;
        if (out.size == FEATURES) {
            // 與訓練相同：特徵值 = uint16 × 0.0390625，再依輸入張量量化成 int8
            int8_t *row = s_ring + s_head * FEATURES;
            for (int i = 0; i < FEATURES; i++) {
                float f = out.values[i] * 0.0390625f;
                int q = (int)lroundf(f / s_in_scale) + s_in_zp;
                row[i] = (int8_t)(q < -128 ? -128 : (q > 127 ? 127 : q));
            }
            s_head = (s_head + 1) % s_window;
            if (s_filled < s_window) s_filled++;
            if (++s_since >= s_stride && s_filled == s_window) {
                s_since = 0;
                result = run_inference();
            }
        }
        if (read == 0) break;
    }
    return result;
}

extern "C" void xz_kws_reset(void) {
    if (s_ring) memset(s_ring, 0, (size_t)s_window * FEATURES);
    s_head = 0;
    s_filled = 0;
    s_since = 0;
    if (s_fe_ready) FrontendReset(&s_fe);
}

static tflite::MicroMutableOpResolver<12> *resolver_ptr() {
    static tflite::MicroMutableOpResolver<12> r;
    static bool added = false;
    if (!added) {
        r.AddConv2D();
        r.AddDepthwiseConv2D();
        r.AddFullyConnected();
        r.AddAveragePool2D();
        r.AddMaxPool2D();
        r.AddMean();
        r.AddReshape();
        r.AddLogistic();
        r.AddSoftmax();
        r.AddQuantize();
        r.AddDequantize();
        r.AddAdd();
        added = true;
    }
    return &r;
}

extern "C" int xz_kws_suspend(void) {
    if (s_interp) {
        delete s_interp;
        s_interp = nullptr;
    }
    if (s_arena) {
        heap_caps_free(s_arena);
        s_arena = nullptr;
    }
    s_in = s_out = nullptr;
    return 0;
}

extern "C" int xz_kws_resume(void) {
    if (s_interp || !s_model) return 0;
    s_arena = (uint8_t *)heap_caps_malloc(s_arena_bytes, MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT);
    if (!s_arena) {
        ESP_LOGE(TAG, "arena 配置失敗（%u bytes）", (unsigned)s_arena_bytes);
        return -3;
    }
    s_interp = new tflite::MicroInterpreter(s_model, *resolver_ptr(), s_arena, s_arena_bytes);
    if (s_interp->AllocateTensors() != kTfLiteOk) {
        ESP_LOGE(TAG, "AllocateTensors 失敗（arena %u bytes 可能不夠）", (unsigned)s_arena_bytes);
        xz_kws_suspend();
        return -4;
    }
    s_in = s_interp->input(0);
    s_out = s_interp->output(0);
    if (s_ring) xz_kws_reset();
    return 0;
}

extern "C" size_t xz_kws_arena_used(void) {
    return s_interp ? s_interp->arena_used_bytes() : 0;
}
