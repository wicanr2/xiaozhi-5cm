// [xiaozhi-5cm] G.711 μ-law 編解碼與 16k→8k 降頻，給直連 OpenAI Realtime（audio/pcmu）用。
#pragma once

#include <cstddef>
#include <cstdint>
#include <vector>

namespace g711 {

// ITU-T G.711 μ-law 編碼（16-bit 線性 PCM -> 8-bit）
inline uint8_t LinearToUlaw(int16_t pcm) {
    constexpr int kBias = 0x84;
    constexpr int kClip = 32635;
    int sign = (pcm >> 8) & 0x80;
    int sample = sign ? -static_cast<int>(pcm) : static_cast<int>(pcm);
    if (sample > kClip) sample = kClip;
    sample += kBias;
    int exponent = 7;
    for (int mask = 0x4000; (sample & mask) == 0 && exponent > 0; mask >>= 1) {
        exponent--;
    }
    int mantissa = (sample >> (exponent + 3)) & 0x0F;
    return static_cast<uint8_t>(~(sign | (exponent << 4) | mantissa));
}

// ITU-T G.711 μ-law 解碼（8-bit -> 16-bit 線性 PCM）
inline int16_t UlawToLinear(uint8_t ulaw) {
    ulaw = ~ulaw;
    int sign = ulaw & 0x80;
    int exponent = (ulaw >> 4) & 0x07;
    int mantissa = ulaw & 0x0F;
    int sample = ((mantissa << 3) + 0x84) << exponent;
    sample -= 0x84;
    return static_cast<int16_t>(sign ? -sample : sample);
}

// 16 kHz -> 8 kHz：[1 2 1]/4 低通後取偶數點。prev 保存上一段最後一個樣本，讓段與段之間連續。
inline void Downsample16kTo8kUlaw(const int16_t* in, size_t n, int16_t& prev, std::vector<uint8_t>& out) {
    out.resize(n / 2);
    for (size_t i = 0; i + 1 < n; i += 2) {
        int left = (i == 0) ? prev : in[i - 1];
        int v = (left + 2 * in[i] + in[i + 1]) / 4;
        out[i / 2] = LinearToUlaw(static_cast<int16_t>(v));
    }
    if (n > 0) prev = in[n - 1];
}

inline void UlawToPcm(const uint8_t* in, size_t n, std::vector<int16_t>& out) {
    out.resize(n);
    for (size_t i = 0; i < n; i++) out[i] = UlawToLinear(in[i]);
}

}  // namespace g711
