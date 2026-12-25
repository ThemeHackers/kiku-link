// What build.rs feeds to bindgen besides the headers wdk-sys already covers.
// The order matters: ks.h needs windef.h, ksmedia.h needs mmsystem.h, and
// acx.h needs all of them.
#include <windef.h>
#include <mmsystem.h>
#include <ks.h>
#include <ksmedia.h>
#include <acx.h>
