/*
 * What the two LE Audio decoders share (le_audio_decode.cpp for unicast,
 * broadcast_decode.cpp for broadcasts): bytes, texts, WAV files and the
 * records of a PacketLogger capture.
 *
 * SPDX-License-Identifier: Apache-2.0 OR MIT
 */

#pragma once

#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

namespace {

uint16_t le16(const uint8_t *p) { return (uint16_t)(p[0] | (p[1] << 8)); }
uint32_t le24(const uint8_t *p) { return (uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16); }
uint32_t le32(const uint8_t *p) { return le24(p) | ((uint32_t)p[3] << 24); }
uint32_t be32(const uint8_t *p) {
    return ((uint32_t)p[0] << 24) | ((uint32_t)p[1] << 16) | ((uint32_t)p[2] << 8) | p[3];
}

std::string strf(const char *fmt, ...) {
    char buf[512];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(buf, sizeof(buf), fmt, ap);
    va_end(ap);
    return buf;
}

uint32_t sf_code_to_hz(uint8_t c) {
    static const uint32_t t[] = {0, 8000, 11025, 16000, 22050, 24000, 32000, 44100, 48000, 88200, 96000};
    return c < sizeof(t) / sizeof(t[0]) ? t[c] : 0;
}

/* A 16-bit WAV of interleaved samples */
void write_wav(const std::string &path, const std::vector<int16_t> &samples, uint32_t channels, uint32_t rate) {
    FILE *f = fopen(path.c_str(), "wb");
    if (!f) { fprintf(stderr, "Cannot create %s\n", path.c_str()); return; }
    uint32_t data = (uint32_t)(samples.size() * 2);
    uint8_t h[44];
    auto p16 = [&](int o, uint32_t v) { h[o] = (uint8_t)v; h[o + 1] = (uint8_t)(v >> 8); };
    auto p32 = [&](int o, uint32_t v) { p16(o, v); p16(o + 2, v >> 16); };
    memcpy(h, "RIFF", 4); p32(4, 36 + data);
    memcpy(h + 8, "WAVEfmt ", 8); p32(16, 16); p16(20, 1); p16(22, channels);
    p32(24, rate); p32(28, rate * channels * 2); p16(32, channels * 2); p16(34, 16);
    memcpy(h + 36, "data", 4); p32(40, data);
    fwrite(h, 1, 44, f);
    fwrite(samples.data(), 2, samples.size(), f);
    fclose(f);
}

/* Reads the records of a PacketLogger capture (len(4 BE) = 9 + payload,
 * sec(4 BE), usec(4 BE), type(1), payload); false: not such a file */
template <typename OnRecord> bool read_records(FILE *f, OnRecord on_record) {
    std::vector<uint8_t> rec;
    for (;;) {
        uint8_t hdr[13];
        if (fread(hdr, 1, sizeof(hdr), f) < sizeof(hdr)) return true;
        uint32_t len = be32(hdr);
        if (len < 9 || len > (1u << 20)) {
            fprintf(stderr, "error: invalid record length %u - not a PacketLogger file?\n", len);
            return false;
        }
        rec.resize(len - 9);
        if (!rec.empty() && fread(rec.data(), 1, rec.size(), f) != rec.size()) return true;
        double t = be32(hdr + 4) + be32(hdr + 8) / 1e6;
        on_record(t, hdr[12], rec.data(), rec.size());
    }
}

} /* namespace */
