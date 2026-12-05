// SPDX-License-Identifier: AGPL-3.0-only
//! An X11 window with a current GLES 2 context on the EGL-chosen visual.

use std::ffi::{c_int, c_uint, c_ulong};
use std::mem::ManuallyDrop;

use bpane_gpu_clients::egl::{
    EGL_BLUE_SIZE, EGL_CONTEXT_CLIENT_VERSION, EGL_GREEN_SIZE, EGL_NATIVE_VISUAL_ID, EGL_NONE,
    EGL_OPENGL_ES2_BIT, EGL_RED_SIZE, EGL_RENDERABLE_TYPE, EGL_SURFACE_TYPE, EGL_WINDOW_BIT,
    EglSession,
};
use bpane_gpu_clients::xdisplay::XDisplay;
use x11::xlib;

/// Window, colormap and EGL session; torn down in the C probe's order.
pub struct EglWindow<'d> {
    display: &'d XDisplay,
    session: ManuallyDrop<EglSession<'d>>,
    window: xlib::Window,
    colormap: xlib::Colormap,
}

struct Visual {
    visual: *mut xlib::Visual,
    depth: c_int,
    screen: c_int,
}

fn visual_for(display: &XDisplay, visual_id: c_ulong) -> Visual {
    // SAFETY: the display is live; an all-zero XVisualInfo is a valid
    // template, and the single returned entry is copied before XFree.
    unsafe {
        let mut template: xlib::XVisualInfo = std::mem::zeroed();
        template.visualid = visual_id;
        let mut count = 0;
        let info = xlib::XGetVisualInfo(
            display.as_ptr(),
            xlib::VisualIDMask,
            &mut template,
            &mut count,
        );
        assert!(!info.is_null() && count == 1);
        let chosen = Visual {
            visual: (*info).visual,
            depth: (*info).depth,
            screen: (*info).screen,
        };
        xlib::XFree(info.cast());
        chosen
    }
}

impl<'d> EglWindow<'d> {
    /// # Panics
    ///
    /// Panics (aborting the probe) if EGL, the visual or the context is unavailable.
    pub fn create(display: &'d XDisplay, width: c_uint, height: c_uint) -> Self {
        let egl = display.egl().expect("eglGetDisplay && eglInitialize");
        assert!(egl.bind_gles_api());
        let attributes = [
            EGL_SURFACE_TYPE,
            EGL_WINDOW_BIT,
            EGL_RENDERABLE_TYPE,
            EGL_OPENGL_ES2_BIT,
            EGL_RED_SIZE,
            8,
            EGL_GREEN_SIZE,
            8,
            EGL_BLUE_SIZE,
            8,
            EGL_NONE,
        ];
        let config = egl
            .choose_single_config(&attributes)
            .expect("eglChooseConfig");
        let visual_id = egl
            .config_attribute(config, EGL_NATIVE_VISUAL_ID)
            .expect("eglGetConfigAttrib");
        let visual = visual_for(display, visual_id as c_ulong);
        let root = display.root_of_screen(visual.screen);
        // SAFETY: the display is live and `visual` belongs to it; the
        // attribute struct is fully initialized for the two masked fields.
        let (colormap, window) = unsafe {
            let colormap =
                xlib::XCreateColormap(display.as_ptr(), root, visual.visual, xlib::AllocNone);
            let mut attributes: xlib::XSetWindowAttributes = std::mem::zeroed();
            attributes.colormap = colormap;
            attributes.border_pixel = 0;
            let window = xlib::XCreateWindow(
                display.as_ptr(),
                root,
                0,
                0,
                width,
                height,
                0,
                visual.depth,
                xlib::InputOutput as c_uint,
                visual.visual,
                xlib::CWColormap | xlib::CWBorderPixel,
                &mut attributes,
            );
            (colormap, window)
        };
        display.map_window(window);
        display.sync();
        let context = [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE];
        let session = egl
            .make_current(Some(config), &context, Some(window))
            .expect("eglMakeCurrent");
        Self {
            display,
            session: ManuallyDrop::new(session),
            window,
            colormap,
        }
    }

    pub fn session(&self) -> &EglSession<'d> {
        &self.session
    }

    pub fn window(&self) -> xlib::Window {
        self.window
    }
}

impl Drop for EglWindow<'_> {
    fn drop(&mut self) {
        // SAFETY: the session is dropped exactly once, before the window and
        // colormap it renders to; both ids belong to the live display.
        unsafe {
            ManuallyDrop::drop(&mut self.session);
            xlib::XDestroyWindow(self.display.as_ptr(), self.window);
            xlib::XFreeColormap(self.display.as_ptr(), self.colormap);
        }
    }
}
