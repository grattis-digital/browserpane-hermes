//! The translation unit bindgen parses: the same includes, defines and compiler
//! flags the module's sources always used against the installed server SDK.

/// Compile flags come from the same pkg-config modules as before.
pub const CFLAGS_MODULES: [&str; 3] = ["xorg-server", "libdrm", "epoxy"];
/// Shared libraries the module links; Xorg and its modules supply the rest.
pub const LIBS_MODULES: [&str; 3] = ["libdrm", "epoxy", "gbm"];
pub const CLANG_ARGS: [&str; 4] = ["-std=c11", "-D_GNU_SOURCE", "-isystem", "/usr/include/xorg"];

/// Includes only, plus `BP_*` captures of header macros bindgen cannot evaluate
/// itself (function-like macros and pointer casts). Each capture is computed by
/// clang from the installed definition, never copied as a number.
pub const CONTENTS: &str = r#"
#include <xorg-server.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <fcntl.h>
#include <time.h>
#include <sys/ioctl.h>
#include <xf86.h>
#include <xf86Module.h>
#include <xf86Modes.h>
#include <scrnintstr.h>
#include <pixmapstr.h>
#include <windowstr.h>
#include <randrstr.h>
#include <os.h>
#define GLAMOR_FOR_XORG
#include <glamor.h>
#include <damage.h>
#include <dixstruct.h>
#include <dix.h>
#include <extnsionst.h>
#include <fb.h>
#include <micmap.h>
#include <mipointer.h>
#include <picturestr.h>
#include <gcstruct.h>
#include <present.h>
#include <dri3.h>
#include <xf86drm.h>
#include <drm.h>
#include <drm_fourcc.h>
#include <gbm.h>
#include <epoxy/gl.h>
#include <epoxy/egl.h>

static const uint32_t BP_ABI_VIDEODRV_VERSION = ABI_VIDEODRV_VERSION;
static const uint64_t BP_DRM_FORMAT_MOD_BROADCOM_UIF = DRM_FORMAT_MOD_BROADCOM_UIF;
static const uint32_t BP_GBM_FORMAT_ARGB8888 = GBM_FORMAT_ARGB8888;
static const uint32_t BP_DRM_PRIME_FLAGS = DRM_CLOEXEC | DRM_RDWR;
static const uintptr_t BP_EGL_NO_DISPLAY = (uintptr_t)EGL_NO_DISPLAY;
static const uintptr_t BP_EGL_NO_SYNC_KHR = (uintptr_t)EGL_NO_SYNC_KHR;
/* Mesa's DRM_IOCTL_V3D_CREATE_BO: DRM_IOWR(DRM_COMMAND_BASE + 0x02, a 16-byte
 * struct). Debian's libdrm-dev omits v3d_drm.h; the request code still comes
 * from the installed DRM and ioctl macros, and its encoded size is exported so
 * Rust can assert it against the argument struct it passes. */
static const unsigned long BP_V3D_CREATE_BO = DRM_IOWR(DRM_COMMAND_BASE + 0x02, uint32_t[4]);
static const uint32_t BP_V3D_CREATE_BO_SIZE = _IOC_SIZE(DRM_IOWR(DRM_COMMAND_BASE + 0x02, uint32_t[4]));
"#;
