/*
 * voice_codecs.c - HFP voice codec primitives for the headset microphone:
 * BTstack's Bluedroid mSBC encoder and decoder (the decoder with BTstack's
 * SBC packet loss concealment) and BTstack's CVSD packet loss concealment,
 * behind opaque heap instances for the safe layer in src/voice.rs, and the
 * Bluedroid SBC decoder for plain A2DP frames (src/sbc_decoder.rs).
 *
 * None of these touch BTstack's run loop or HCI: they are plain codecs and
 * may run on any thread, one thread per instance at a time. (The Bluedroid
 * encoder's two globals, s32LRDiff / s32LRSum, are used by joint stereo
 * only, never by mSBC.)
 *
 * SPDX-License-Identifier: Apache-2.0 OR MIT
 */

#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "classic/btstack_sbc.h"
#include "classic/btstack_sbc_bluedroid.h"
#include "classic/btstack_cvsd_plc.h"
#include "btstack_debug.h"
#include "btstack_util.h"
#include "hci_dump.h"

/* ---- Without BTstack ----
 *
 * BTstack's codec sources call three functions of BTstack's core: its
 * logging (hci_dump_log, ENABLE_LOG_ERROR / ENABLE_LOG_INFO), its failed
 * check (btstack_assert_failed, ENABLE_BTSTACK_ASSERT; crate btstack-sys
 * turns it into a crash report) and btstack_min. In a program that links
 * crate btstack-sys those are BTstack's own, and the codecs behave exactly
 * as when they were built inside it. A program without BTstack (the codec
 * crates' tests, a future stack in Rust) gets the defaults below instead:
 * no log lines (there is no HCI dump to write them to), abort() on a failed
 * check, and the same minimum. MSVC's /ALTERNATENAME picks a default only
 * when no other object or library defines the symbol, so the two never
 * clash.
 *
 * Only Windows has crate btstack-sys: elsewhere the functions are defined
 * here outright, and a program that links BTstack too fails to link instead
 * of getting one or the other by chance. */

#if defined(_WIN32)

void bluecaster_codec_log_default(int log_level, const char *format, ...) {
    (void)log_level;
    (void)format;
}

void bluecaster_codec_assert_failed_default(const char *file, uint16_t line_nr) {
    (void)file;
    (void)line_nr;
    abort();
}

uint32_t bluecaster_codec_min_default(uint32_t a, uint32_t b) {
    return a < b ? a : b;
}

/* Undecorated C names: x64 and ARM64 (32-bit x86 would need a leading _) */
#if defined(_M_IX86)
#error "the /alternatename directives below are written for x64 and ARM64"
#endif
#pragma comment(linker, "/alternatename:hci_dump_log=bluecaster_codec_log_default")
#pragma comment(linker, "/alternatename:btstack_assert_failed=bluecaster_codec_assert_failed_default")
#pragma comment(linker, "/alternatename:btstack_min=bluecaster_codec_min_default")

/* Whether this program has BTstack's own functions (1) or the defaults (0),
 * for the tests of both crates */
int bluecaster_codec_btstack_linked(void) {
    return (void *)&hci_dump_log != (void *)&bluecaster_codec_log_default;
}

#else /* not Windows */

void hci_dump_log(int log_level, const char *format, ...) {
    (void)log_level;
    (void)format;
}

void btstack_assert_failed(const char *file, uint16_t line_nr) {
    (void)file;
    (void)line_nr;
    abort();
}

uint32_t btstack_min(uint32_t a, uint32_t b) {
    return a < b ? a : b;
}

int bluecaster_codec_btstack_linked(void) {
    return 0;
}

#endif

/* mSBC: 120 samples at 16 kHz per 57-byte frame */
#define VOICE_MSBC_SAMPLES 120
#define VOICE_MSBC_FRAME 57
/* Decoded PCM waiting to be taken: 16 mSBC frames (120 ms) */
#define VOICE_MSBC_PCM_CAP (16 * VOICE_MSBC_SAMPLES)

/* ---- A long loss ----
 *
 * BTstack's concealment repeats the last piece of sound (up to 32 ms) for as
 * long as the loss lasts, at full level: a headset out of range in the middle
 * of a word buzzes until it is back. So concealed sound plays as it is for
 * VOICE_FADE_HOLD_MS, fades out over VOICE_FADE_OUT_MS and stays silent. The
 * first good sound after that fades in, which also hides the repeated piece
 * BTstack blends into it. */
#define VOICE_FADE_HOLD_MS 30
#define VOICE_FADE_OUT_MS 30
#define VOICE_FADE_IN_MS 5

typedef struct {
    /* Samples concealed in a row; enough for silence is as far as it counts */
    uint32_t lost;
    float gain;
} voice_fade_t;

static void voice_fade(voice_fade_t *f, int concealed, int16_t *pcm, uint32_t n, uint32_t samples_per_ms) {
    const uint32_t hold = VOICE_FADE_HOLD_MS * samples_per_ms;
    const uint32_t out = VOICE_FADE_OUT_MS * samples_per_ms;
    const float in_step = 1.0f / (float)(VOICE_FADE_IN_MS * samples_per_ms);
    if (!concealed) {
        f->lost = 0;
        for (uint32_t i = 0; i < n && f->gain < 1.0f; i++) {
            pcm[i] = (int16_t)((float)pcm[i] * f->gain);
            f->gain += in_step;
            if (f->gain > 1.0f) f->gain = 1.0f;
        }
        return;
    }
    for (uint32_t i = 0; i < n; i++) {
        if (f->lost < hold + out) f->lost++;
        if (f->lost <= hold && f->gain >= 1.0f) continue;
        float gain = f->lost <= hold ? f->gain : (float)(hold + out - f->lost) / (float)out;
        /* A loss right after another one: never louder than it was */
        if (gain < f->gain) f->gain = gain;
        pcm[i] = (int16_t)((float)pcm[i] * f->gain);
    }
}

/* ---- mSBC encoder ---- */

typedef struct {
    btstack_sbc_encoder_bluedroid_t state;
    const btstack_sbc_encoder_t *codec;
    /* SBC_Encoder writes the frame here; larger than one mSBC frame */
    uint8_t frame[128];
} bluecaster_msbc_encoder_t;

void *bluecaster_msbc_encoder_new(void) {
    bluecaster_msbc_encoder_t *e = (bluecaster_msbc_encoder_t *)calloc(1, sizeof(bluecaster_msbc_encoder_t));
    if (e == NULL) return NULL;
    e->codec = btstack_sbc_encoder_bluedroid_init_instance(&e->state);
    /* The mSBC parameters are fixed: the values passed here are ignored */
    if (e->codec->configure(&e->state, SBC_MODE_mSBC, 15, 8, SBC_ALLOCATION_METHOD_LOUDNESS, 16000, 26,
                            SBC_CHANNEL_MODE_MONO) != 0) {
        free(e);
        return NULL;
    }
    return e;
}

/* Encodes 120 samples into one 57-byte frame (`out` has room for 57).
 * Returns the frame length, or -1 if it is not 57. */
int bluecaster_msbc_encode(void *encoder, const int16_t *pcm, uint8_t *out) {
    bluecaster_msbc_encoder_t *e = (bluecaster_msbc_encoder_t *)encoder;
    e->codec->encode_signed_16(&e->state, pcm, e->frame);
    uint16_t n = e->codec->sbc_buffer_length(&e->state);
    if (n != VOICE_MSBC_FRAME) return -1;
    memcpy(out, e->frame, VOICE_MSBC_FRAME);
    return VOICE_MSBC_FRAME;
}

void bluecaster_msbc_encoder_free(void *encoder) {
    free(encoder);
}

/* ---- mSBC decoder ---- */

typedef struct {
    btstack_sbc_decoder_bluedroid_t state;
    const btstack_sbc_decoder_t *codec;
    int16_t pcm[VOICE_MSBC_PCM_CAP];
    uint32_t pcm_len;
    /* Samples that did not fit in `pcm` (the caller drains too rarely) */
    uint32_t overflow;
    /* Frames handed out: decoded and made up. BTstack's own counters count
     * a lost frame twice when its header arrived. */
    uint32_t good;
    uint32_t concealed;
    voice_fade_t fade;
} bluecaster_msbc_decoder_t;

static void msbc_pcm_handler(int16_t *data, int num_samples, int num_channels, int sample_rate, void *context) {
    (void)sample_rate;
    bluecaster_msbc_decoder_t *d = (bluecaster_msbc_decoder_t *)context;
    if (num_samples <= 0 || num_channels != 1) return;
    uint32_t n = (uint32_t)num_samples;
    /* The bad frames in a row, this one included; 0 after a good one */
    int concealed = d->state.plc_state.nbf > 0;
    if (concealed) {
        d->concealed++;
    } else {
        d->good++;
    }
    voice_fade(&d->fade, concealed, data, n, 16);
    uint32_t room = VOICE_MSBC_PCM_CAP - d->pcm_len;
    if (n > room) {
        d->overflow += n - room;
        n = room;
    }
    memcpy(d->pcm + d->pcm_len, data, n * sizeof(int16_t));
    d->pcm_len += n;
}

void *bluecaster_msbc_decoder_new(void) {
    bluecaster_msbc_decoder_t *d = (bluecaster_msbc_decoder_t *)calloc(1, sizeof(bluecaster_msbc_decoder_t));
    if (d == NULL) return NULL;
    d->fade.gain = 1.0f;
    d->codec = btstack_sbc_decoder_bluedroid_init_instance(&d->state);
    d->codec->configure(&d->state, SBC_MODE_mSBC, msbc_pcm_handler, d);
    return d;
}

/* Feeds SCO payload bytes (any length) with the HCI packet status flag.
 * Decoded and concealed frames collect inside; returns how many samples are
 * waiting (take them with bluecaster_msbc_decoder_take). */
int bluecaster_msbc_decode(void *decoder, uint8_t packet_status_flag, const uint8_t *data, uint16_t len) {
    bluecaster_msbc_decoder_t *d = (bluecaster_msbc_decoder_t *)decoder;
    if (len > 0) d->codec->decode_signed_16(&d->state, packet_status_flag, data, len);
    return (int)d->pcm_len;
}

/* Moves up to `cap` waiting samples to `out`; returns how many */
int bluecaster_msbc_decoder_take(void *decoder, int16_t *out, uint32_t cap) {
    bluecaster_msbc_decoder_t *d = (bluecaster_msbc_decoder_t *)decoder;
    uint32_t n = d->pcm_len < cap ? d->pcm_len : cap;
    memcpy(out, d->pcm, n * sizeof(int16_t));
    memmove(d->pcm, d->pcm + n, (d->pcm_len - n) * sizeof(int16_t));
    d->pcm_len -= n;
    return (int)n;
}

/* Frames decoded and concealed, and samples lost to a full PCM buffer */
void bluecaster_msbc_decoder_stats(void *decoder, uint32_t *good, uint32_t *concealed, uint32_t *overflow) {
    bluecaster_msbc_decoder_t *d = (bluecaster_msbc_decoder_t *)decoder;
    *good = d->good;
    *concealed = d->concealed;
    *overflow = d->overflow;
}

void bluecaster_msbc_decoder_free(void *decoder) {
    free(decoder);
}

/* ---- CVSD packet loss concealment ---- */

typedef struct {
    btstack_cvsd_plc_state_t state;
    voice_fade_t fade;
} bluecaster_cvsd_plc_t;

void *bluecaster_cvsd_plc_new(void) {
    bluecaster_cvsd_plc_t *p = (bluecaster_cvsd_plc_t *)calloc(1, sizeof(bluecaster_cvsd_plc_t));
    if (p == NULL) return NULL;
    btstack_cvsd_plc_init(&p->state);
    p->fade.gain = 1.0f;
    return p;
}

/* `num_samples` (1..=CVSD_FS, 60) samples from `in` to `out`, with
 * concealment of a bad frame (`in` is read in either case). `in` and `out`
 * may not overlap. */
void bluecaster_cvsd_plc_process(void *plc, int bad_frame, int16_t *in, uint16_t num_samples, int16_t *out) {
    bluecaster_cvsd_plc_t *p = (bluecaster_cvsd_plc_t *)plc;
    btstack_cvsd_plc_process_data(&p->state, bad_frame != 0, in, num_samples, out);
    voice_fade(&p->fade, p->state.nbf > 0, out, num_samples, 8);
}

void bluecaster_cvsd_plc_stats(void *plc, uint32_t *good, uint32_t *bad) {
    bluecaster_cvsd_plc_t *p = (bluecaster_cvsd_plc_t *)plc;
    *good = (uint32_t)p->state.good_frames_nr;
    *bad = (uint32_t)p->state.bad_frames_nr;
}

void bluecaster_cvsd_plc_free(void *plc) {
    free(plc);
}

/* ---- A2DP SBC decoder (the A2DP sink tool) ---- */

#include "oi_codec_sbc.h"
#include "oi_status.h"

/* The longest frame: dual channel, 16 blocks, 8 subbands, bitpool 128 */
#define SBC_FRAME_CAP (SBC_HEADER_LEN + (2 * 4 * 8 + 2 * 16 * 128) / 8)
/* The decoder's bit reader is up to 3 bytes ahead of the bits it returns */
#define SBC_READ_AHEAD 4

/* The Bluedroid decoder for plain SBC frames (A2DP, SBC XQ, FastStream),
 * up to stereo, each frame decoded on its own */
typedef struct {
    OI_CODEC_SBC_DECODER_CONTEXT context;
    OI_UINT32 data[CODEC_DATA_WORDS(SBC_MAX_CHANNELS, SBC_CODEC_FAST_FILTER_BUFFERS)];
    /* The end of the input, with zeros to read ahead into */
    uint8_t tail[SBC_FRAME_CAP + SBC_READ_AHEAD];
} bluecaster_sbc_decoder_t;

/* Always stereo PCM, whatever the stream was configured as: a frame says
 * itself how many channels it has, and the decoder puts a mono one on both */
void *bluecaster_sbc_decoder_new(void) {
    bluecaster_sbc_decoder_t *d = (bluecaster_sbc_decoder_t *)calloc(1, sizeof(bluecaster_sbc_decoder_t));
    if (d == NULL) return NULL;
    if (OI_CODEC_SBC_DecoderReset(&d->context, d->data, sizeof(d->data), SBC_MAX_CHANNELS, 2, FALSE) != OI_OK) {
        free(d);
        return NULL;
    }
    return d;
}

/* The largest bitpool of the frame whose header starts at `header`: 16 bits
 * a subband and channel, shared by the channels in stereo and joint stereo */
static OI_UINT32 sbc_max_bitpool(const uint8_t *header) {
    OI_UINT32 subbands = (header[1] & 0x01) ? 8 : 4;
    OI_UINT8 mode = (header[1] >> 2) & 0x03;
    return (mode == SBC_STEREO || mode == SBC_JOINT_STEREO ? 32 : 16) * subbands;
}

/* Decodes the frame at the start of `data` (`len` bytes there). Returns the
 * bytes the frame took (0: an error, `*status` the decoder's), the PCM in
 * `pcm` (interleaved stereo, room for `pcm_cap` samples) as `*samples`
 * samples per channel, and `*rate`. */
int bluecaster_sbc_decode_frame(void *decoder, const uint8_t *data, uint32_t len, int16_t *pcm, uint32_t pcm_cap,
                                uint32_t *samples, uint32_t *rate, int *status) {
    bluecaster_sbc_decoder_t *d = (bluecaster_sbc_decoder_t *)decoder;
    const OI_BYTE *p = (const OI_BYTE *)data;
    OI_UINT32 left = len;
    OI_UINT32 bytes = pcm_cap * sizeof(int16_t);
    while (left > 0 && *p != OI_SBC_SYNCWORD) {
        ++p;
        --left;
    }
    /* The decoder checks the bitpool in debug builds (OI_DEBUG) only. Bits
     * the subbands have no room for go past its bit table, one byte each:
     * over the decoder's stride and filter buffers. */
    if (left >= SBC_HEADER_LEN && p[2] > sbc_max_bitpool(p)) {
        *status = OI_STATUS_INVALID_PARAMETERS;
        return 0;
    }
    /* The frame may be the last thing in the input: near its end, decode a
     * copy that has room for the read-ahead */
    if (left < sizeof(d->tail)) {
        memcpy(d->tail, p, left);
        memset(d->tail + left, 0, sizeof(d->tail) - left);
        p = d->tail;
    }
    OI_STATUS st = OI_CODEC_SBC_DecodeFrame(&d->context, &p, &left, (OI_INT16 *)pcm, &bytes);
    *status = (int)st;
    if (st != OI_OK) return 0;
    *rate = d->context.common.frameInfo.frequency;
    *samples = (uint32_t)(bytes / sizeof(int16_t) / 2);
    return (int)(len - left);
}

void bluecaster_sbc_decoder_free(void *decoder) {
    free(decoder);
}
