// SPDX-License-Identifier: AGPL-3.0-only
// Preloaded before Mesa's libv3d_noop_drm_shim.so, which presents a V3D 4.2
// device that executes nothing. That shim does not know the kernel parameters
// newer V3DV asks for, and V3DV then refuses the device; this answers them.
// Nothing here reaches a kernel driver or a GPU.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdarg.h>
#include <stdint.h>
#include <sys/ioctl.h>

// struct drm_v3d_get_param and DRM_IOCTL_V3D_GET_PARAM of v3d_drm.h.
struct get_param {
    uint32_t param;
    uint32_t pad;
    uint64_t value;
};
#define V3D_GET_PARAM _IOWR('d', 0x40 + 0x04, struct get_param)
enum { SUPPORTS_MULTISYNC_EXT = 11, SUPPORTS_CPU_QUEUE = 12, MAX_PERF_COUNTERS = 13 };

int ioctl(int fd, unsigned long request, ...) {
    static int (*next)(int, unsigned long, ...);
    va_list list;
    va_start(list, request);
    void *argument = va_arg(list, void *);
    va_end(list);
    if (!next) next = (int (*)(int, unsigned long, ...))dlsym(RTLD_NEXT, "ioctl");
    if (request == V3D_GET_PARAM) {
        struct get_param *get = argument;
        if (get->param == SUPPORTS_MULTISYNC_EXT || get->param == SUPPORTS_CPU_QUEUE) {
            get->value = 1;
            return 0;
        }
        if (get->param >= MAX_PERF_COUNTERS) {
            get->value = 0;
            return 0;
        }
    }
    return next(fd, request, argument);
}
