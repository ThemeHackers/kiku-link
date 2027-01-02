/* Forced include for the LHDC V5 decoder's sources. LHDC_HOST_BUILD (plain
 * malloc and free) also turns on the upstream test harness's diagnostics:
 * they print to stdout, which the sink child's IPC pipe owns, and environment
 * variables change offsets and sizes or name files to write. Here printf is a
 * silent stub and no variable is ever set (shim.c). The standard headers come
 * first, so that only the decoder's own calls are replaced. */
#ifndef BC_LHDC_HOSTED_H
#define BC_LHDC_HOSTED_H

#include <stdio.h>
#include <stdlib.h>

#define printf bc_lhdc_silent_printf
#define getenv bc_lhdc_no_env

int bc_lhdc_silent_printf(const char *format, ...);
char *bc_lhdc_no_env(const char *name);

#endif /* BC_LHDC_HOSTED_H */
