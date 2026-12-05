// SPDX-License-Identifier: AGPL-3.0-only
//! Exact-size RandR mode switches on the single `DUMMY0` output.

use std::ffi::{CStr, c_int, c_uint};
use std::ptr::NonNull;

use bpane_gpu_clients::xdisplay::XDisplay;
use x11::{xlib, xrandr};

const RR_ROTATE_0: xrandr::Rotation = 1;

/// `XRRScreenResources` owned by Xlib; freed on drop.
struct ScreenResources<'d> {
    display: &'d XDisplay,
    raw: NonNull<xrandr::XRRScreenResources>,
}

/// Borrows a counted Xlib array; null or non-positive counts are empty.
///
/// # Safety
///
/// `pointer` must be valid for `count` elements for the returned lifetime.
unsafe fn counted<'a, T>(pointer: *const T, count: c_int) -> &'a [T] {
    if pointer.is_null() || count <= 0 {
        return &[];
    }
    // SAFETY: guaranteed by the caller.
    unsafe { std::slice::from_raw_parts(pointer, count as usize) }
}

impl<'d> ScreenResources<'d> {
    fn current(display: &'d XDisplay, root: xlib::Window) -> Option<Self> {
        // SAFETY: the display is live; Xlib returns null or owned resources.
        let raw = unsafe { xrandr::XRRGetScreenResourcesCurrent(display.as_ptr(), root) };
        NonNull::new(raw).map(|raw| Self { display, raw })
    }

    fn crtcs(&self) -> &[xrandr::RRCrtc] {
        // SAFETY: Xlib guarantees `ncrtc` entries while the resources live.
        unsafe { counted(self.raw.as_ref().crtcs, self.raw.as_ref().ncrtc) }
    }

    fn outputs(&self) -> &[xrandr::RROutput] {
        // SAFETY: Xlib guarantees `noutput` entries while the resources live.
        unsafe { counted(self.raw.as_ref().outputs, self.raw.as_ref().noutput) }
    }

    fn mode_named(&self, name: &str) -> Option<xrandr::RRMode> {
        // SAFETY: Xlib guarantees `nmode` entries, each with `nameLength`
        // readable name bytes, while the resources live.
        let modes = unsafe { counted(self.raw.as_ref().modes, self.raw.as_ref().nmode) };
        let mut matches = modes.iter().filter(|mode| {
            // SAFETY: see above; the name pointer covers `nameLength` bytes.
            let bytes = unsafe { counted(mode.name.cast::<u8>(), mode.nameLength as c_int) };
            bytes == name.as_bytes()
        });
        matches.next_back().map(|mode| mode.id)
    }

    fn output_name(&self, output: xrandr::RROutput) -> Option<String> {
        // SAFETY: display and resources are live; the info is copied and
        // freed before returning.
        unsafe {
            let info = xrandr::XRRGetOutputInfo(self.display.as_ptr(), self.raw.as_ptr(), output);
            if info.is_null() {
                return None;
            }
            let name = CStr::from_ptr((*info).name).to_string_lossy().into_owned();
            xrandr::XRRFreeOutputInfo(info);
            Some(name)
        }
    }

    fn set_crtc(
        &self,
        crtc: xrandr::RRCrtc,
        mode: xrandr::RRMode,
        outputs: &mut [xrandr::RROutput],
    ) -> bool {
        let list = if outputs.is_empty() {
            std::ptr::null_mut()
        } else {
            outputs.as_mut_ptr()
        };
        // SAFETY: display and resources are live; `list` covers `outputs.len()`.
        let status = unsafe {
            xrandr::XRRSetCrtcConfig(
                self.display.as_ptr(),
                self.raw.as_ptr(),
                crtc,
                xlib::CurrentTime,
                0,
                0,
                mode,
                RR_ROTATE_0,
                list,
                outputs.len() as c_int,
            )
        };
        status == c_int::from(xlib::Success)
    }
}

impl Drop for ScreenResources<'_> {
    fn drop(&mut self) {
        // SAFETY: the resources came from Xlib and are freed once.
        unsafe { xrandr::XRRFreeScreenResources(self.raw.as_ptr()) };
    }
}

fn create_mode(
    display: &XDisplay,
    root: xlib::Window,
    name: &CStr,
    width: c_uint,
    height: c_uint,
) -> xrandr::RRMode {
    let mut mode = xrandr::XRRModeInfo {
        id: 0,
        width,
        height,
        dotClock: ((width + 16) * (height + 8) * 60).into(),
        hSyncStart: width + 4,
        hSyncEnd: width + 8,
        hTotal: width + 16,
        hSkew: 0,
        vSyncStart: height + 2,
        vSyncEnd: height + 4,
        vTotal: height + 8,
        name: name.as_ptr().cast_mut(),
        nameLength: name.to_bytes().len() as c_uint,
        modeFlags: 0,
    };
    // SAFETY: the display is live; Xlib only reads the mode and its name.
    unsafe { xrandr::XRRCreateMode(display.as_ptr(), root, &mut mode) }
}

/// Disables the CRTC, resizes the screen and enables an exact `probe-WxH` mode.
pub fn resize(display: &XDisplay, root: xlib::Window, width: u32, height: u32) {
    let resources = ScreenResources::current(display, root).expect("XRRGetScreenResourcesCurrent");
    assert!(resources.crtcs().len() == 1 && resources.outputs().len() == 1);
    let (crtc, output) = (resources.crtcs()[0], resources.outputs()[0]);
    assert!(resources.output_name(output).as_deref() == Some("DUMMY0"));
    assert!(resources.set_crtc(crtc, 0, &mut []));
    display.resize_screen(width, height);
    let name = format!("probe-{width}x{height}");
    let mode = resources.mode_named(&name).unwrap_or_else(|| {
        let name = std::ffi::CString::new(name.as_str()).expect("mode name has no NUL");
        create_mode(display, root, &name, width, height)
    });
    assert!(mode != 0);
    // SAFETY: the display is live; the server validates both ids.
    unsafe { xrandr::XRRAddOutputMode(display.as_ptr(), output, mode) };
    drop(resources);
    let resources = ScreenResources::current(display, root).expect("XRRGetScreenResourcesCurrent");
    assert!(resources.set_crtc(crtc, mode, &mut [output]));
    drop(resources);
    let geometry = display.window_geometry(root).expect("XGetWindowAttributes");
    assert!(geometry.width == width as c_int && geometry.height == height as c_int);
}
