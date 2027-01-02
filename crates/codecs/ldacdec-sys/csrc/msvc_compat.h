/* Force-included before libldacdec's sources with MSVC. ldacdec.h defines
 * min() and max() as GNU statement expressions, which MSVC cannot parse;
 * including the header here (its include guard keeps it from being read
 * again) and replacing the macros with plain conditionals fixes them. */

#ifndef BR_LDACDEC_MSVC_COMPAT_H
#define BR_LDACDEC_MSVC_COMPAT_H

#include "ldacdec.h"

#undef min
#undef max
#define min(a, b) (((a) < (b)) ? (a) : (b))
#define max(a, b) (((a) > (b)) ? (a) : (b))

#endif
