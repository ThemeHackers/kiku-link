/* MSVC compatibility for the portable LHDC V5 decoder (forced include):
 * GCC's __attribute__ and __builtin_clz are not available in MSVC's C. */
#ifndef BC_LHDC_MSVC_COMPAT_H
#define BC_LHDC_MSVC_COMPAT_H

#if defined(_MSC_VER)
#include <intrin.h>

#define __attribute__(x)

static __forceinline int bc_lhdc_clz32(unsigned x) {
    unsigned long i;
    _BitScanReverse(&i, x);
    return 31 - (int)i;
}
#define __builtin_clz(x) bc_lhdc_clz32((unsigned)(x))
#endif

#endif /* BC_LHDC_MSVC_COMPAT_H */
