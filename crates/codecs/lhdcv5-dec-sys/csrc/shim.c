/* The LHDC V5 decoder handle: the caller-allocated workspace, the decoder
 * pointer inside it, and (for 24/32-bit streams, whose PCM the decoder emits
 * as 32-bit containers) the scratch buffer the samples are converted from.
 * The C library is built with LHDC_HOST_BUILD (plain malloc/free, printf). */

#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>

#include "lhdc_dec.h"

/* 5 ms at 192 kHz: the most samples per channel a frame can produce */
#define BC_LHDC_MAX_SAMPLES 960

/* The decoder's host-build diagnostics read these; its test harness defines
 * them, our library has to. Both stay 0 (no debug output, no formula change). */
int g_nzc_formula = 0;
int g_pkframe = 0;

/* The decoder's getenv and printf (hosted.h) */
char *bc_lhdc_no_env(const char *name) {
    (void)name;
    return NULL;
}

int bc_lhdc_silent_printf(const char *format, ...) {
    (void)format;
    return 0;
}

typedef struct {
    void *workspace;
    lhdc_decoder_t *decoder;
    int32_t *scratch32;
    uint32_t scratch_samples;
    uint8_t bit_depth;
    uint8_t channels;
} bc_lhdc_dec_t;

void *br_lhdcv5_dec_create(uint32_t sample_rate, uint8_t bit_depth, uint8_t channels) {
    if (channels != 1 && channels != 2) return NULL;
    if (bit_depth != 16 && bit_depth != 24 && bit_depth != 32) return NULL;

    size_t ws_size = lhdc_dec_get_workspace_size(sample_rate, LHDC_DEC_FRAME_5MS);
    if (ws_size == 0) return NULL;
    bc_lhdc_dec_t *h = (bc_lhdc_dec_t *)calloc(1, sizeof(*h));
    if (!h) return NULL;
    h->workspace = calloc(1, ws_size);
    if (!h->workspace) {
        free(h);
        return NULL;
    }
    lhdc_dec_config_t cfg;
    memset(&cfg, 0, sizeof(cfg));
    cfg.sample_rate = (lhdc_dec_sample_rate_t)sample_rate;
    cfg.bit_depth = (lhdc_dec_bitdepth_t)bit_depth;
    cfg.frame_duration = LHDC_DEC_FRAME_5MS;
    cfg.channels = channels;
    cfg.max_frame_bytes = 4096;
    cfg.lossless_enable = 0;
    h->decoder = lhdc_dec_init(h->workspace, &cfg);
    if (!h->decoder) {
        free(h->workspace);
        free(h);
        return NULL;
    }
    h->bit_depth = bit_depth;
    h->channels = channels;
    if (bit_depth != 16) {
        h->scratch_samples = BC_LHDC_MAX_SAMPLES;
        h->scratch32 = (int32_t *)malloc(sizeof(int32_t) * h->scratch_samples * channels);
        if (!h->scratch32) {
            lhdc_dec_deinit(h->decoder);
            free(h->workspace);
            free(h);
            return NULL;
        }
    }
    return h;
}

void br_lhdcv5_dec_destroy(void *handle) {
    bc_lhdc_dec_t *h = (bc_lhdc_dec_t *)handle;
    if (!h) return;
    if (h->decoder) lhdc_dec_deinit(h->decoder);
    free(h->scratch32);
    free(h->workspace);
    free(h);
}

/* Decodes one [u16 LE header][payload] frame into interleaved 16-bit PCM.
 * pcm_cap is the PCM capacity in samples (all channels). 24/32-bit output is
 * reduced to the top 16 bits. Returns the decoder's lhdc_dec_ret_t. */
int br_lhdcv5_dec_decode(void *handle,
                         const uint8_t *data,
                         size_t len,
                         int16_t *pcm,
                         uint32_t pcm_cap,
                         size_t *bytes_used,
                         uint32_t *samples,
                         uint8_t *out_channels) {
    bc_lhdc_dec_t *h = (bc_lhdc_dec_t *)handle;
    if (!h || !h->decoder || !data || !pcm || !bytes_used || !samples || !out_channels) {
        return LHDC_DEC_INVALID_PARAM;
    }
    if (len < 4 || len > 0x7fffffff) return LHDC_DEC_INVALID_PARAM;
    *bytes_used = 0;
    *samples = 0;
    *out_channels = h->channels;

    uint32_t cap = pcm_cap / h->channels;
    size_t consumed = 0;
    uint32_t generated = 0;
    lhdc_dec_frame_info_t info;
    memset(&info, 0, sizeof(info));
    lhdc_dec_ret_t ret;
    if (h->bit_depth == 16) {
        ret = lhdc_dec_decode_frame(h->decoder, data, len, pcm, cap, &consumed, &generated, &info);
    } else {
        if (cap > h->scratch_samples) cap = h->scratch_samples;
        ret = lhdc_dec_decode_frame(h->decoder, data, len, h->scratch32, cap, &consumed, &generated, &info);
        if (ret == LHDC_DEC_OK) {
            uint32_t n = generated * h->channels;
            if (n > cap * h->channels) n = cap * h->channels;
            for (uint32_t i = 0; i < n; i++) pcm[i] = (int16_t)(h->scratch32[i] >> 16);
        }
    }
    if (ret != LHDC_DEC_OK) return ret;
    *bytes_used = consumed;
    *samples = generated;
    *out_channels = info.channels ? info.channels : h->channels;
    return LHDC_DEC_OK;
}
