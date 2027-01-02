/* Opaque-handle wrapper around libldacdec's ldacdec_t, so Rust never lays
 * out the decoder's large struct. The frame header is parsed here as
 * libldacdec.c does: sync word, 3-bit sample rate id, 2-bit channel config,
 * 9-bit frame length (in bytes, minus one) and 2-bit frame status. */

#include <stdint.h>
#include <stdlib.h>

#include "ldacdec.h"

typedef struct {
    ldacdec_t dec;
} br_ldacdec;

void *br_ldacdec_create(void) {
    br_ldacdec *d = (br_ldacdec *)calloc(1, sizeof(*d));
    if (d == NULL)
        return NULL;
    if (ldacdecInit(&d->dec) != 0) {
        free(d);
        return NULL;
    }
    return d;
}

void br_ldacdec_destroy(void *handle) {
    free(handle);
}

int br_ldacdec_decode(void *handle, const uint8_t *data, int len, int16_t *pcm, int pcm_cap,
                      int *bytes_used, int *samples, int *channels, int *rate) {
    br_ldacdec *d = (br_ldacdec *)handle;
    int sr_id, ch_id, frame_len, frame_samples, ch, used = 0, ret;

    if (d == NULL || data == NULL || pcm == NULL || len < 3)
        return -1;
    if (data[0] != 0xAA)
        return -2;
    sr_id = data[1] >> 5;
    ch_id = (data[1] >> 3) & 0x03;
    frame_len = (((data[1] & 0x07) << 6) | (data[2] >> 2)) + 1;
    if (frame_len + 3 > len)
        return -3;
    if (sr_id > 3 || ch_id == 3)
        return -4;
    /* libldacdec decodes one block for mono and stereo; dual channel
     * (two mono blocks) would overwrite its output buffer. Not offered. */
    if (ch_id == 1)
        return -5;
    ch = (ch_id == 0) ? 1 : 2;
    frame_samples = (sr_id >= 2) ? 256 : 128;
    if (pcm_cap < frame_samples * ch)
        return -6;

    ret = ldacDecode(&d->dec, (uint8_t *)data, frame_len + 3, pcm, &used);
    if (ret < 0 || used < 3 || used > frame_len + 3)
        return -7;
    *bytes_used = used;
    *samples = frame_samples;
    *channels = ch;
    *rate = ldacdecGetSampleRate(&d->dec);
    return 0;
}
