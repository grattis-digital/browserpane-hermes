// SPDX-License-Identifier: AGPL-3.0-only
//! Owned, single-threaded, finite test context; never binds an existing display.
use super::{
    egl::{self, EGLConfig, EGLContext, EGLDisplay, EGLint, GbmDevice},
    gl::{self, GLenum, Gl},
    report,
};
use std::{
    ffi::CStr,
    fs::{File, OpenOptions},
    os::fd::AsRawFd,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};

const RENDER_NODE: &str = "/dev/bpane-render";

/// At most one context exists in the process. Together with `Context` being
/// neither `Send` nor `Sync`, this keeps libepoxy's dispatch variables and the
/// thread's current context under the sole control of the owning thread.
static OWNED: AtomicBool = AtomicBool::new(false);

/// EGL/GBM handles that are released in `Drop` at every construction stage.
struct Connection {
    display: EGLDisplay,
    context: EGLContext,
    gbm: *mut GbmDevice,
    render_node: Option<File>,
}

/// A GLES 3.1 context that is current on the thread that created it.
pub(crate) struct Context {
    // Held only so that dropping the context releases the connection.
    _connection: Connection,
}

impl Context {
    /// Creates the context and checks that the expected renderer backs it.
    pub(crate) fn new(software: bool) -> Option<Self> {
        if OWNED.swap(true, Ordering::SeqCst) {
            eprintln!("EGL context already owned in this process");
            return None;
        }
        let mut connection = Connection {
            display: egl::NO_DISPLAY,
            context: egl::NO_CONTEXT,
            gbm: ptr::null_mut(),
            render_node: None,
        };
        if !connection.open_display(software) || !connection.make_current() {
            return None;
        }
        let context = Self {
            _connection: connection,
        };
        context.qualified_renderer(software).then_some(context)
    }

    pub(crate) fn gl(&self) -> Gl<'_> {
        // SAFETY: `new` made this context current before constructing `Self`.
        // `OWNED` stops any other context from replacing it, nothing else in
        // the crate changes the current context, and `Self` cannot leave the
        // thread, so it is still current here for as long as `self` is borrowed.
        unsafe { Gl::assume_current() }
    }

    fn qualified_renderer(&self, software: bool) -> bool {
        let renderer = string(self.gl(), gl::RENDERER);
        let version = string(self.gl(), gl::VERSION);
        report(&[
            b"renderer=",
            renderer.unwrap_or(b"(null)"),
            b" version=",
            version.unwrap_or(b"(null)"),
        ]);
        renderer.is_some_and(|renderer| {
            let llvmpipe = contains(renderer, b"llvmpipe");
            if software {
                llvmpipe
            } else {
                contains(renderer, b"V3D") && !llvmpipe
            }
        })
    }
}

impl Connection {
    fn open_display(&mut self, software: bool) -> bool {
        if software {
            // SAFETY: the surfaceless platform takes neither a native display
            // nor an attribute list.
            self.display = unsafe {
                egl::get_platform_display_ext(
                    egl::PLATFORM_SURFACELESS_MESA,
                    ptr::null_mut(),
                    ptr::null(),
                )
            };
        } else {
            let node = OpenOptions::new().read(true).write(true).open(RENDER_NODE);
            let Ok(node) = node else {
                return false;
            };
            let node = self.render_node.insert(node);
            // SAFETY: the descriptor is open and `self` keeps it open until
            // after `Drop` has destroyed the device.
            self.gbm = unsafe { egl::gbm_create_device(node.as_raw_fd()) };
            if self.gbm.is_null() {
                return false;
            }
            // SAFETY: `self.gbm` is a live device that outlives the display,
            // which `Drop` terminates first; no attribute list is passed.
            self.display = unsafe {
                egl::get_platform_display_ext(egl::PLATFORM_GBM_KHR, self.gbm.cast(), ptr::null())
            };
        }
        if self.display == egl::NO_DISPLAY {
            return false;
        }
        // SAFETY: `self.display` is a display handle from EGL; the version
        // outputs may be null, and binding an API takes no pointers.
        unsafe {
            egl::initialize(self.display, ptr::null_mut(), ptr::null_mut()) != 0
                && egl::bind_api(egl::OPENGL_ES_API) != 0
        }
    }

    fn make_current(&mut self) -> bool {
        // GBM need not offer pbuffers. No surface is created for this compute probe.
        let attributes: [EGLint; 11] = [
            egl::RENDERABLE_TYPE,
            egl::OPENGL_ES3_BIT,
            egl::SURFACE_TYPE,
            0,
            egl::RED_SIZE,
            8,
            egl::GREEN_SIZE,
            8,
            egl::BLUE_SIZE,
            8,
            egl::NONE,
        ];
        let mut config: EGLConfig = ptr::null_mut();
        let mut count: EGLint = 0;
        // SAFETY: initialized display, NONE-terminated attribute list, and
        // room for exactly the one config and one count that EGL may write.
        let chosen = unsafe {
            egl::choose_config(
                self.display,
                attributes.as_ptr(),
                &mut config,
                1,
                &mut count,
            )
        };
        if chosen == 0 || count != 1 {
            eprintln!("EGL config failed: {:x}", last_error());
            return false;
        }
        let version: [EGLint; 5] = [
            egl::CONTEXT_MAJOR_VERSION,
            3,
            egl::CONTEXT_MINOR_VERSION,
            1,
            egl::NONE,
        ];
        // SAFETY: initialized display, a config it just returned, no share
        // context and a NONE-terminated attribute list.
        self.context =
            unsafe { egl::create_context(self.display, config, egl::NO_CONTEXT, version.as_ptr()) };
        // SAFETY: the context is checked to be live before it is made current
        // without surfaces on the display that created it.
        let current = self.context != egl::NO_CONTEXT
            && unsafe {
                egl::make_current(self.display, egl::NO_SURFACE, egl::NO_SURFACE, self.context)
            } != 0;
        if !current {
            eprintln!("EGL context failed: {:x}", last_error());
        }
        current
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // SAFETY: every handle is either its `NO_*`/null value, which is
        // skipped, or one this connection created and has not yet released.
        // Dependents go first: context, display, GBM device, then the node.
        unsafe {
            if self.context != egl::NO_CONTEXT && egl::get_current_context() == self.context {
                egl::make_current(
                    self.display,
                    egl::NO_SURFACE,
                    egl::NO_SURFACE,
                    egl::NO_CONTEXT,
                );
            }
            if self.display != egl::NO_DISPLAY {
                if self.context != egl::NO_CONTEXT {
                    egl::destroy_context(self.display, self.context);
                }
                egl::terminate(self.display);
            }
            if !self.gbm.is_null() {
                egl::gbm_device_destroy(self.gbm);
            }
        }
        drop(self.render_node.take());
        OWNED.store(false, Ordering::SeqCst);
    }
}

fn last_error() -> EGLint {
    // SAFETY: takes no arguments and only reads this thread's EGL error state.
    unsafe { egl::get_error() }
}

/// A context string, which GL owns for as long as the context is current.
fn string<'gl>(gl: Gl<'gl>, name: GLenum) -> Option<&'gl [u8]> {
    let pointer = gl.get_string(name);
    if pointer.is_null() {
        return None;
    }
    // SAFETY: a non-null result is a static NUL-terminated string that stays
    // valid while the context behind the token is current.
    Some(unsafe { CStr::from_ptr(pointer.cast()) }.to_bytes())
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::contains;

    #[test]
    fn renderer_matching_is_a_plain_substring_search() {
        assert!(contains(b"llvmpipe (LLVM 15.0.6, 128 bits)", b"llvmpipe"));
        assert!(contains(b"V3D 4.2", b"V3D"));
        assert!(!contains(b"V3", b"V3D"));
        assert!(!contains(b"", b"llvmpipe"));
    }
}
