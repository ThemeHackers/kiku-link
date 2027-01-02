/*
 * bluecaster_decode --broadcast: checker / decoder for LE Audio broadcasts
 * (Auracast: LC3 over BIS) in PacketLogger captures of BlueCaster or of a
 * receiver (bluecaster-emu-broadcast-sink).
 *
 * From the capture it follows:
 *   - the BASE (BAP 3.7.2.2) in the periodic advertising: LE Set Periodic
 *     Advertising Data on the sending side, LE Periodic Advertising Report
 *     on the receiving side (--received). It gives the LC3 configuration
 *     and the audio location of each BIS.
 *   - LE Create BIG and LE Create BIG Complete, or LE BIG Create Sync and LE
 *     BIG Sync Established: connection handle -> BIG and BIS
 *   - the HCI ISO data packets of the BIS
 * and checks each BIS: complete SDUs, consecutive sequence numbers, SDU
 * length, packet status. Every LC3 frame is decoded with liblc3 and written
 * to <prefix>.<n>.bis<BIS>.lc3.wav, one file for each BIS with as many
 * channels as it carries (in the order of their locations).
 *
 * An encrypted broadcast needs no Broadcast_Code here: the controller
 * encrypts and decrypts, so the data at the HCI is plain.
 *
 * SPDX-License-Identifier: Apache-2.0 OR MIT
 */

#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <map>
#include <memory>
#include <string>
#include <vector>

extern "C" {
#include "lc3.h"
}

#include "le_common.h"

namespace {

struct Config {
    bool lc3 = false;
    uint32_t rate = 0;
    int frame_us = 10000;
    uint32_t allocation = 0;
    uint16_t octets = 0;
    uint8_t blocks = 1;

    int channels() const {
        int n = 0;
        for (uint32_t a = allocation; a; a >>= 1) n += (int)(a & 1u);
        return n ? n : 1;
    }
    /* Whether liblc3 takes it */
    bool decodable() const { return lc3 && octets && blocks && lc3_frame_samples(frame_us, (int)rate) > 0; }
    std::string desc() const {
        if (!lc3) return "not LC3";
        return strf("LC3 %u Hz %s ms %u octets", rate, frame_us == 7500 ? "7.5" : "10", octets);
    }
    /* Codec_Specific_Configuration: false if its LTVs do not fit */
    bool read(const uint8_t *p, size_t n) {
        for (size_t o = 0; o < n;) {
            size_t len = p[o];
            if (len == 0 || o + 1 + len > n) return false;
            const uint8_t *v = p + o + 2;
            switch (p[o + 1]) {
            case 0x01: if (len >= 2) rate = sf_code_to_hz(v[0]); break;
            case 0x02: if (len >= 2) frame_us = v[0] == 0 ? 7500 : 10000; break;
            case 0x03: if (len >= 5) allocation = le32(v); break;
            case 0x04: if (len >= 3) octets = le16(v); break;
            case 0x05: if (len >= 2) blocks = v[0]; break;
            default: break;
            }
            o += 1 + len;
        }
        return true;
    }
};

/* By BIS index */
typedef std::map<uint8_t, Config> Base;

/* The BASE in periodic advertising data; false: there is none, or it is cut */
bool read_base(const std::vector<uint8_t> &data, Base &out) {
    for (size_t o = 0; o + 1 < data.size();) {
        size_t len = data[o];
        if (len == 0 || o + 1 + len > data.size()) return false;
        /* Service Data of the Basic Audio Announcement Service (0x1851) */
        if (len >= 3 && data[o + 1] == 0x16 && le16(&data[o + 2]) == 0x1851) {
            const uint8_t *p = &data[o] + 4, *end = &data[o] + 1 + len;
            auto left = [&] { return (size_t)(end - p); };
            if (left() < 4) return false;
            uint8_t subgroups = p[3];
            p += 4;
            for (uint8_t s = 0; s < subgroups; s++) {
                if (left() < 7) return false;
                uint8_t count = p[0];
                Config common;
                common.lc3 = p[1] == 0x06;
                size_t n = p[6];
                p += 7;
                if (left() < n + 1 || !common.read(p, n)) return false;
                p += n;
                n = p[0];                       /* metadata */
                p++;
                if (left() < n) return false;
                p += n;
                for (uint8_t b = 0; b < count; b++) {
                    if (left() < 2) return false;
                    uint8_t index = p[0];
                    n = p[1];
                    p += 2;
                    Config c = common;
                    if (left() < n || !c.read(p, n)) return false;
                    p += n;
                    out[index] = c;
                }
            }
            return true;
        }
        o += 1 + len;
    }
    return false;
}

struct Bis {
    int big = 0;                     /* number of its set-up, from 1 */
    uint8_t index = 0;
    uint16_t handle = 0;
    Config cfg;
    uint64_t sdus = 0, frames = 0, gaps = 0, missing = 0, bad_len = 0, lost = 0, fragments = 0, decode_err = 0;
    int first_seq = -1, last_seq = -1;
    int64_t seq = 0;                 /* last_seq, unwrapped */
    std::vector<std::vector<uint8_t>> decoder_mem;
    std::vector<lc3_decoder_t> decoders;
    std::map<int64_t, std::vector<int16_t>> pcm;     /* interleaved, per SDU */
};

class BroadcastAnalyzer {
public:
    BroadcastAnalyzer(const std::string &prefix, bool wav, bool received)
        : prefix_(prefix), wav_(wav), received_(received) {}

    void on_record(uint8_t type, const uint8_t *p, size_t n) {
        if (type == 0x00) on_command(p, n);
        else if (type == 0x01) on_event(p, n);
        else if (type == (received_ ? 0x0D : 0x0C)) on_iso(p, n);
    }

    int finish();

private:
    struct Setup {
        uint16_t train = 0;          /* advertising set or sync handle */
        std::vector<uint8_t> bis;
    };

    void problem(const std::string &msg) { problems_[msg]++; }

    void on_command(const uint8_t *p, size_t n) {
        if (n < 3 || n < 3u + p[2]) return;
        const uint8_t *c = p + 3;
        size_t len = p[2];
        switch (le16(p)) {
        case 0x203F:                             /* LE Set Periodic Advertising Data */
            if (received_ || len < 3 || 3u + c[2] > len) return;
            /* Operation: 0 more, 1 first, 2 last, 3 whole, 4 unchanged */
            if (c[1] > 3) return;
            part(c[0], c + 3, c[2], c[1] == 1 || c[1] == 3, c[1] == 2 || c[1] == 3);
            break;
        case 0x2068:                             /* LE Create BIG */
        case 0x2069: {                           /* ... Test: begins the same way */
            if (received_ || len < 3) return;
            Setup s;
            s.train = c[1];
            for (int i = 1; i <= c[2]; i++) s.bis.push_back((uint8_t)i);
            setups_[c[0]] = s;
            break;
        }
        case 0x206B: {                           /* LE BIG Create Sync */
            if (!received_ || len < 24 || 24u + c[23] > len) return;
            Setup s;
            s.train = le16(c + 1);
            s.bis.assign(c + 24, c + 24 + c[23]);
            setups_[c[0]] = s;
            break;
        }
        default: break;
        }
    }

    void on_event(const uint8_t *p, size_t n) {
        if (n < 3 || p[0] != 0x3E || n < 2u + p[1]) return;
        const uint8_t *e = p + 2;
        size_t len = p[1];
        switch (e[0]) {
        case 0x0F:                               /* LE Periodic Advertising Report */
            if (!received_ || len < 8 || 8u + e[7] > len) return;
            /* Data status: 0 whole or the last part, 1 more to come, 2 cut */
            part(le16(e + 1), e + 8, e[7], false, e[6] == 0);
            if (e[6] == 2) trains_[le16(e + 1)].clear();
            break;
        case 0x1B:                               /* LE Create BIG Complete */
            if (!received_ && len >= 19) opened(e[1], e[2], e + 18, len - 18);
            break;
        case 0x1D:                               /* LE BIG Sync Established */
            if (received_ && len >= 15) opened(e[1], e[2], e + 14, len - 14);
            break;
        default: break;
        }
    }

    /* A part of the periodic advertising data of a train */
    void part(uint16_t train, const uint8_t *d, size_t n, bool first, bool last) {
        std::vector<uint8_t> &data = trains_[train];
        if (first) data.clear();
        data.insert(data.end(), d, d + n);
        if (!last) return;
        Base base;
        if (read_base(data, base)) bases_[train] = base;
        data.clear();
    }

    /* A BIG is there: `handles` its count and the handles of its BIS */
    void opened(uint8_t status, uint8_t big, const uint8_t *handles, size_t n) {
        auto s = setups_.find(big);
        if (status != 0 || s == setups_.end() || n < 1u + 2u * handles[0]) return;
        bigs_++;
        const Base &base = bases_[s->second.train];
        if (base.empty()) problem("a BIG without a BASE before it");
        for (size_t i = 0; i < handles[0] && i < s->second.bis.size(); i++) {
            auto b = std::make_unique<Bis>();
            b->big = bigs_;
            b->index = s->second.bis[i];
            b->handle = le16(handles + 1 + 2 * i) & 0x0FFF;
            auto c = base.find(b->index);
            if (c != base.end()) b->cfg = c->second;
            if (b->cfg.decodable())
                for (int ch = 0; ch < b->cfg.channels(); ch++) {
                    b->decoder_mem.emplace_back(lc3_decoder_size(b->cfg.frame_us, (int)b->cfg.rate));
                    b->decoders.push_back(lc3_setup_decoder(b->cfg.frame_us, (int)b->cfg.rate, 0,
                                                            b->decoder_mem.back().data()));
                }
            by_handle_[b->handle] = b.get();
            all_.push_back(std::move(b));
        }
    }

    void on_iso(const uint8_t *p, size_t n) {
        if (n < 4) return;
        auto it = by_handle_.find(le16(p) & 0x0FFF);
        if (it == by_handle_.end()) return;      /* a CIS, or a BIS of nothing known */
        Bis &b = *it->second;
        size_t dl = le16(p + 2) & 0x3FFF;
        if (4 + dl > n) { problem("truncated ISO packet"); return; }
        if (((p[1] >> 4) & 0x03) != 0x02) { b.fragments++; return; }     /* SDUs are sent whole */
        const uint8_t *d = p + 4;
        if (p[1] & 0x40) {                       /* a time stamp */
            if (dl < 4) return;
            d += 4; dl -= 4;
        }
        if (dl < 4) { problem("ISO packet without SDU header"); return; }
        uint16_t seq = le16(d);
        size_t sdu_len = le16(d + 2) & 0x0FFF;
        uint8_t status = (uint8_t)(d[3] >> 6);
        d += 4; dl -= 4;

        if (b.last_seq >= 0) {
            uint16_t step = (uint16_t)(seq - b.last_seq);
            if (step != 1) {
                b.gaps++;
                b.missing += (uint16_t)(step - 1);
            }
            b.seq += step;
        } else {
            b.first_seq = seq;
            b.seq = seq;
        }
        b.last_seq = seq;
        b.sdus++;
        if (status) { b.lost++; return; }        /* silence in its place */
        if (b.decoders.empty()) return;
        const Config &c = b.cfg;
        int channels = c.channels();
        if (sdu_len != dl || dl != (size_t)channels * c.octets * c.blocks) { b.bad_len++; return; }
        int samples = lc3_frame_samples(c.frame_us, (int)c.rate);
        std::vector<int16_t> pcm((size_t)samples * c.blocks * channels);
        for (int k = 0; k < c.blocks; k++)
            for (int ch = 0; ch < channels; ch++) {
                const uint8_t *frame = d + ((size_t)k * channels + ch) * c.octets;
                if (lc3_decode(b.decoders[ch], frame, c.octets, LC3_PCM_FORMAT_S16,
                               pcm.data() + (size_t)k * samples * channels + ch, channels) != 0)
                    b.decode_err++;
                b.frames++;
            }
        if (wav_) b.pcm[b.seq] = std::move(pcm);
    }

    std::string prefix_;
    bool wav_, received_;
    int bigs_ = 0;
    std::map<uint16_t, std::vector<uint8_t>> trains_;    /* data so far */
    std::map<uint16_t, Base> bases_;
    std::map<uint8_t, Setup> setups_;                    /* by BIG handle */
    std::map<uint16_t, Bis *> by_handle_;
    std::vector<std::unique_ptr<Bis>> all_;
    std::map<std::string, uint64_t> problems_;
};

int BroadcastAnalyzer::finish() {
    if (all_.empty()) problem(strf("no BIG found (%s side)", received_ ? "received" : "sent"));
    std::map<std::string, uint64_t> issues = problems_;
    int big = 0;
    for (auto &one : all_) {
        Bis &b = *one;
        if (b.big != big) {
            big = b.big;
            printf("\n=== Broadcast %d ===\n", big);
        }
        const Config &c = b.cfg;
        printf("  BIS %-2u        : %s, %d channel(s), allocation 0x%x, %llu SDUs, sequence %d-%d\n", b.index,
               c.desc().c_str(), c.channels(), c.allocation, (unsigned long long)b.sdus, b.first_seq, b.last_seq);
        auto issue = [&](uint64_t count, const char *what) {
            if (count) issues[strf("broadcast %d, BIS %u: %s", big, b.index, what)] += count;
        };
        issue(b.decoders.empty(), "no configuration that can be decoded");
        issue(b.sdus == 0, "no SDUs");
        issue(b.gaps, "sequence gap");
        issue(b.missing, "SDU missing in a gap");
        issue(b.lost, "SDU lost or damaged (packet status)");
        issue(b.bad_len, "SDU with a wrong length");
        issue(b.fragments, "fragmented ISO packet (not decoded)");
        issue(b.decode_err, "LC3 decoding error");
        if (b.pcm.empty()) continue;
        int64_t lo = b.pcm.begin()->first;
        size_t size = b.pcm.begin()->second.size();
        std::vector<int16_t> samples((size_t)(b.pcm.rbegin()->first - lo + 1) * size, 0);
        for (auto &e : b.pcm)
            std::copy(e.second.begin(), e.second.end(), samples.begin() + (size_t)(e.first - lo) * size);
        std::string path = strf("%s.%d.bis%u.lc3.wav", prefix_.c_str(), big, b.index);
        write_wav(path, samples, (uint32_t)c.channels(), c.rate);
        printf("  BIS %-2u WAV    : %s\n", b.index, path.c_str());
    }
    if (!issues.empty()) printf("\nProblems:\n");
    for (auto &i : issues) printf("    - %s: %llu time(s)\n", i.first.c_str(), (unsigned long long)i.second);
    printf("\nRESULT: %s\n", issues.empty() ? "OK" : "PROBLEMS FOUND (see above)");
    return issues.empty() ? 0 : 1;
}

} /* namespace */

/* Entry from a2dp_decode.cpp main() for --broadcast */
int broadcast_decode_main(const std::string &input, const std::string &prefix, bool write_wav, bool received) {
    FILE *f = fopen(input.c_str(), "rb");
    if (!f) { fprintf(stderr, "Cannot open %s\n", input.c_str()); return 2; }
    printf("bluecaster_decode --broadcast: %s\n", input.c_str());
    BroadcastAnalyzer an(prefix, write_wav, received);
    bool ok = read_records(f, [&](double, uint8_t type, const uint8_t *p, size_t n) { an.on_record(type, p, n); });
    fclose(f);
    return ok ? an.finish() : 2;
}
