//! Exactly the SDK items the module uses. A missing item fails the build
//! instead of being replaced by a guessed declaration.

pub const FUNCTIONS: &[&str] = &[
    // libc (allocation Xorg hands over, and the Present clock source)
    "free",
    "clock_gettime",
    // xfree86 DDX and loader
    "xf86AddDriver",
    "xf86AddEntityToScreen",
    "xf86AllocateScreen",
    "xf86ClaimNoSlot",
    "xf86CVTMode",
    "xf86DrvMsg",
    "xf86DrvMsgVerb",
    "xf86GetPointerScreenFuncs",
    "xf86LoadSubModule",
    "xf86MatchDevice",
    "xf86ScreenToScrn",
    "xf86SetBackingStore",
    "xf86SetBlackWhitePixels",
    "xf86SetDefaultVisual",
    "xf86SetDepthBpp",
    "xf86SetDpi",
    "xf86SetGamma",
    "xf86SetWeight",
    // dix, os, mi, fb
    "AddCallback",
    "AddExtension",
    "ChangeGC",
    "CheckExtension",
    "DeleteCallback",
    "FatalError",
    "FreeScratchGC",
    "GetScratchGC",
    "MarkClientException",
    "SetRootClip",
    "StandardMinorOpcode",
    "TimerCancel",
    "TimerFree",
    "TimerSet",
    "TraverseTree",
    "ValidateGC",
    "WriteFdToClient",
    "WriteToClient",
    "fbCreateDefColormap",
    "fbPictureInit",
    "fbScreenInit",
    "miClearVisualTypes",
    "miDCInitialize",
    "miGetDefaultVisualMask",
    "miSetPixmapDepths",
    "miSetVisualTypes",
    // RandR, Present, DRI3, Damage
    "RRCrtcCreate",
    "RRCrtcGammaSetSize",
    "RRCrtcNotify",
    "RRCrtcSetRotations",
    "RRCrtcSetTransformSupport",
    "RRModeDestroy",
    "RRModeGet",
    "RROutputCreate",
    "RROutputSetConnection",
    "RROutputSetCrtcs",
    "RROutputSetModes",
    "RRScreenInit",
    "RRScreenSetSizeRange",
    "RRScreenSizeNotify",
    "present_event_notify",
    "present_screen_init",
    "dri3_screen_init",
    "DamageCreate",
    "DamageDestroy",
    "DamageRegister",
    "DamageSetReportAfterOp",
    "DamageUnregister",
    // glamor
    "glamor_block_handler",
    "glamor_clear_pixmap",
    "glamor_egl_create_textured_pixmap_from_gbm_bo",
    "glamor_egl_get_gbm_device",
    "glamor_egl_init",
    "glamor_fd_from_pixmap",
    "glamor_fds_from_pixmap",
    "glamor_gbm_bo_from_pixmap",
    "glamor_get_drawable_modifiers",
    "glamor_get_formats",
    "glamor_get_modifiers",
    "glamor_get_pixmap_texture",
    "glamor_init",
    "glamor_pixmap_from_fd",
    "glamor_pixmap_from_fds",
    "glamor_supports_pixmap_import_export",
    // libdrm, GBM, libepoxy
    "drmCloseBufferHandle",
    "drmFreeVersion",
    "drmGetNodeTypeFromFd",
    "drmGetVersion",
    "drmIoctl",
    "drmPrimeHandleToFD",
    "gbm_bo_create_with_modifiers2",
    "gbm_bo_destroy",
    "gbm_bo_get_fd",
    "gbm_bo_get_format",
    "gbm_bo_get_modifier",
    "gbm_bo_get_offset",
    "gbm_bo_get_plane_count",
    "gbm_bo_get_stride",
    "gbm_bo_import",
    "gbm_device_get_fd",
    "epoxy_has_egl_extension",
];

/// Extern data, macro constants and the `BP_*` captures from `header.rs`.
pub const VARIABLES: &[&str] = &[
    "ClientStateCallback",
    "rrPrivKeyRec",
    // libepoxy dispatch pointers behind the `gl*`/`egl*` macro aliases
    "epoxy_eglCreateSyncKHR",
    "epoxy_eglDestroySyncKHR",
    "epoxy_eglDupNativeFenceFDANDROID",
    "epoxy_eglGetCurrentDisplay",
    "epoxy_glFlush",
    "epoxy_glGetString",
    "ABI_CLASS_VIDEODRV",
    "BP_ABI_VIDEODRV_VERSION",
    "BP_DRM_FORMAT_MOD_BROADCOM_UIF",
    "BP_DRM_PRIME_FLAGS",
    "BP_EGL_NO_DISPLAY",
    "BP_EGL_NO_SYNC_KHR",
    "BP_GBM_FORMAT_ARGB8888",
    "BP_V3D_CREATE_BO",
    "BP_V3D_CREATE_BO_SIZE",
    "BadAccess",
    "BadAlloc",
    "BadLength",
    "BadMatch",
    "BadRequest",
    "BadValue",
    "CLOCK_MONOTONIC",
    "DRM_NODE_RENDER",
    "DirectColor",
    "DynamicClass",
    "EGL_SYNC_NATIVE_FENCE_ANDROID",
    "FALSE",
    "GBM_BO_IMPORT_FD_MODIFIER",
    "GCForeground",
    "GCGraphicsExposures",
    "GLAMOR_CREATE_NO_LARGE",
    "GLAMOR_EGL_MODULE_NAME",
    "GLAMOR_NO_DRI3",
    "GLAMOR_USE_EGL_SCREEN",
    "GL_RENDERER",
    "HW_SKIP_CONSOLE",
    "HaveDriverFuncs",
    "MODINFOSTRING1",
    "MODINFOSTRING2",
    "MOD_CLASS_VIDEODRV",
    "O_NOFOLLOW",
    "PRESENT_SCREEN_INFO_VERSION",
    "PROBE_DETECT",
    "RR_Connected",
    "RR_DoubleScan",
    "RR_Interlace",
    "RR_Rotate_0",
    "Success",
    "Support32bppFb",
    "TRUE",
    "TrueColor",
    "WT_WALKCHILDREN",
    "XORG_VERSION_CURRENT",
    "X_Reply",
];

/// Types not reachable from a listed function signature, including the enums
/// whose variants the module names.
pub const TYPES: &[&str] = &[
    "ClientState",
    "DriverRec",
    "LoaderErrorCode",
    "MessageType",
    "ModeFlags",
    "ModeStatus",
    "NewClientInfoRec",
    "RootClipMode",
    "ScreenRec",
    "XF86ModuleData",
    "XF86ModuleVersionInfo",
    "gbm_bo_flags",
    "gbm_import_fd_modifier_data",
    "present_screen_info_rec",
    "rrScrPrivRec",
    "xorgDriverFuncOp",
];

/// Enum variants and struct names that must be present alongside the lists above.
const ALSO_REQUIRED: &[&str] = &[
    "ClientStateGone",
    "ClientStateRetained",
    "DamageReportRawRegion",
    "GBM_BO_USE_RENDERING",
    "GET_REQUIRED_HW_INTERFACES",
    "LDR_ONCEONLY",
    "MODE_BAD",
    "MODE_OK",
    "ROOT_CLIP_FULL",
    "ROOT_CLIP_NONE",
    "V_DBLSCAN",
    "V_INTERLACE",
    "X_ERROR",
    "X_INFO",
    "X_WARNING",
];

pub fn require_generated(bindings: &str) {
    let missing: Vec<&str> = FUNCTIONS
        .iter()
        .chain(VARIABLES)
        .chain(TYPES)
        .chain(ALSO_REQUIRED)
        .copied()
        .filter(|name| !declares(bindings, name))
        .collect();
    assert!(
        missing.is_empty(),
        "installed headers did not yield bindings for: {missing:?}"
    );
}

fn declares(bindings: &str, name: &str) -> bool {
    [
        "fn",
        "static mut",
        "static",
        "const",
        "type",
        "struct",
        "union",
    ]
    .iter()
    .any(|kind| {
        let prefix = format!("pub {kind} {name}");
        bindings.match_indices(&prefix).any(|(start, _)| {
            let rest = &bindings[start + prefix.len()..];
            !rest.starts_with(|next: char| next.is_alphanumeric() || next == '_')
        })
    })
}
