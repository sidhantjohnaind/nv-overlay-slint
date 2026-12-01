#![allow(dead_code)]

use std::ffi::{c_void, CStr, CString};
use std::os::raw::{c_char, c_int, c_long, c_uchar, c_uint, c_ulong};

type Display = c_void;
type Window = c_ulong;
type Atom = c_ulong;
type XserverRegion = c_ulong;

const SHAPE_INPUT: c_int = 2;
const CLIENT_MESSAGE: c_int = 33;
const PROP_MODE_REPLACE: c_int = 0;
const XA_ATOM: Atom = 4;
const SUBSTRUCTURE_REDIRECT_MASK: c_long = 1 << 20;
const SUBSTRUCTURE_NOTIFY_MASK: c_long = 1 << 19;

type FnXOpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut Display;
type FnXCloseDisplay = unsafe extern "C" fn(*mut Display) -> c_int;
type FnXFlush = unsafe extern "C" fn(*mut Display) -> c_int;
type FnXDefaultRootWindow = unsafe extern "C" fn(*mut Display) -> Window;
type FnXInternAtom = unsafe extern "C" fn(*mut Display, *const c_char, c_int) -> Atom;
type FnXChangeProperty = unsafe extern "C" fn(
    *mut Display,
    Window,
    Atom,
    Atom,
    c_int,
    c_int,
    *const c_uchar,
    c_int,
) -> c_int;
type FnXRaiseWindow = unsafe extern "C" fn(*mut Display, Window) -> c_int;
type FnXQueryTree = unsafe extern "C" fn(
    *mut Display,
    Window,
    *mut Window,
    *mut Window,
    *mut *mut Window,
    *mut c_uint,
) -> c_int;
type FnXFetchName = unsafe extern "C" fn(*mut Display, Window, *mut *mut c_char) -> c_int;
type FnXFree = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnXSendEvent = unsafe extern "C" fn(*mut Display, Window, c_int, c_long, *mut c_void) -> c_int;
type FnXMoveWindow = unsafe extern "C" fn(*mut Display, Window, c_int, c_int) -> c_int;
type FnXMapWindow = unsafe extern "C" fn(*mut Display, Window) -> c_int;
type FnXUnmapWindow = unsafe extern "C" fn(*mut Display, Window) -> c_int;
type FnXChangeWindowAttributes = unsafe extern "C" fn(*mut Display, Window, c_ulong, *mut XSetWindowAttributes) -> c_int;
type FnXSync = unsafe extern "C" fn(*mut Display, c_int) -> c_int;

const CW_OVERRIDE_REDIRECT: c_ulong = 1 << 9;

#[repr(C)]
struct XSetWindowAttributes {
    background_pixmap: c_ulong,
    background_pixel: c_ulong,
    border_pixmap: c_ulong,
    border_pixel: c_ulong,
    bit_gravity: c_int,
    win_gravity: c_int,
    backing_store: c_int,
    backing_planes: c_ulong,
    backing_pixel: c_ulong,
    save_under: c_int,
    event_mask: c_long,
    do_not_propagate_mask: c_long,
    override_redirect: c_int,
    colormap: c_ulong,
    cursor: c_ulong,
}

type FnXFixesCreateRegion = unsafe extern "C" fn(*mut Display, *mut c_void, c_int) -> XserverRegion;
type FnXFixesSetWindowShapeRegion = unsafe extern "C" fn(*mut Display, Window, c_int, c_int, c_int, XserverRegion);
type FnXFixesDestroyRegion = unsafe extern "C" fn(*mut Display, XserverRegion);

#[repr(C)]
struct XClientMessageEvent {
    type_: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: Window,
    message_type: Atom,
    format: c_int,
    data: [c_long; 5],
}

/// Recursively traverses X11 windows to find a window matching a specific title substring.
unsafe fn find_window_by_title(
    dpy: *mut Display,
    current: Window,
    target: &str,
    x_query_tree: &libloading::Symbol<FnXQueryTree>,
    x_fetch_name: &libloading::Symbol<FnXFetchName>,
    x_free: &libloading::Symbol<FnXFree>,
) -> Option<Window> {
    let mut name_ptr: *mut c_char = std::ptr::null_mut();
    if (x_fetch_name)(dpy, current, &mut name_ptr) != 0 && !name_ptr.is_null() {
        let name = CStr::from_ptr(name_ptr).to_string_lossy();
        let matches = name.contains(target);
        (x_free)(name_ptr as *mut c_void);
        if matches {
            return Some(current);
        }
    }

    let mut root: Window = 0;
    let mut parent: Window = 0;
    let mut children: *mut Window = std::ptr::null_mut();
    let mut nchildren: c_uint = 0;

    if (x_query_tree)(dpy, current, &mut root, &mut parent, &mut children, &mut nchildren) != 0
        && !children.is_null()
    {
        let slice = std::slice::from_raw_parts(children, nchildren as usize);
        let mut found = None;
        for &child in slice {
            if let Some(w) = find_window_by_title(dpy, child, target, x_query_tree, x_fetch_name, x_free) {
                found = Some(w);
                break;
            }
        }
        (x_free)(children as *mut c_void);
        found
    } else {
        None
    }
}

/// Configures the X11 overlay window with override-redirect (no taskbar/dock entry),
/// Dock/Skip-Taskbar/Above EWMH properties, target position, and XFixes click-through.
/// Returns the resolved X11 Window ID on success.
pub fn configure_overlay_window(
    win_id: Option<u64>,
    target_title: &str,
    click_through: bool,
    target_pos: Option<(i32, i32)>,
) -> Option<u64> {
    unsafe {
        let lib_x11 = match libloading::Library::new("libX11.so.6")
            .or_else(|_| libloading::Library::new("libX11.so"))
        {
            Ok(l) => l,
            Err(e) => {
                log::debug!("X11 library not available: {:?}", e);
                return None;
            }
        };

        type FnXSetErrorHandler = unsafe extern "C" fn(
            Option<unsafe extern "C" fn(*mut Display, *mut c_void) -> c_int>,
        ) -> Option<unsafe extern "C" fn(*mut Display, *mut c_void) -> c_int>;

        unsafe extern "C" fn ignore_x_error(_dpy: *mut Display, _err: *mut c_void) -> c_int {
            0
        }

        if let Ok(set_handler) = lib_x11.get::<FnXSetErrorHandler>(b"XSetErrorHandler\0") {
            (set_handler)(Some(ignore_x_error));
        }

        let x_open_display: libloading::Symbol<FnXOpenDisplay> = lib_x11.get(b"XOpenDisplay\0").ok()?;
        let x_close_display: libloading::Symbol<FnXCloseDisplay> = lib_x11.get(b"XCloseDisplay\0").ok()?;
        let x_flush: libloading::Symbol<FnXFlush> = lib_x11.get(b"XFlush\0").ok()?;
        let x_sync: libloading::Symbol<FnXSync> = lib_x11.get(b"XSync\0").ok()?;
        let x_default_root: libloading::Symbol<FnXDefaultRootWindow> = lib_x11.get(b"XDefaultRootWindow\0").ok()?;
        let x_intern_atom: libloading::Symbol<FnXInternAtom> = lib_x11.get(b"XInternAtom\0").ok()?;
        let x_change_property: libloading::Symbol<FnXChangeProperty> = lib_x11.get(b"XChangeProperty\0").ok()?;
        let x_raise_window: libloading::Symbol<FnXRaiseWindow> = lib_x11.get(b"XRaiseWindow\0").ok()?;
        let x_query_tree: libloading::Symbol<FnXQueryTree> = lib_x11.get(b"XQueryTree\0").ok()?;
        let x_fetch_name: libloading::Symbol<FnXFetchName> = lib_x11.get(b"XFetchName\0").ok()?;
        let x_free: libloading::Symbol<FnXFree> = lib_x11.get(b"XFree\0").ok()?;
        let x_send_event: libloading::Symbol<FnXSendEvent> = lib_x11.get(b"XSendEvent\0").ok()?;
        let x_map_window: libloading::Symbol<FnXMapWindow> = lib_x11.get(b"XMapWindow\0").ok()?;
        let x_unmap_window: libloading::Symbol<FnXUnmapWindow> = lib_x11.get(b"XUnmapWindow\0").ok()?;
        let x_change_attrs: libloading::Symbol<FnXChangeWindowAttributes> = lib_x11.get(b"XChangeWindowAttributes\0").ok()?;

        let dpy = (x_open_display)(std::ptr::null());
        if dpy.is_null() {
            return None;
        }

        let root = (x_default_root)(dpy);
        let win: Window = match win_id {
            Some(id) if id != 0 => id as Window,
            _ => match find_window_by_title(dpy, root, target_title, &x_query_tree, &x_fetch_name, &x_free) {
                Some(w) => w,
                None => {
                    (x_close_display)(dpy);
                    return None;
                }
            },
        };

        // Atoms for Keep-Above, Skip-Taskbar & Window Type
        let net_wm_state = (x_intern_atom)(dpy, CString::new("_NET_WM_STATE").unwrap().as_ptr(), 0);
        let net_wm_state_above = (x_intern_atom)(dpy, CString::new("_NET_WM_STATE_ABOVE").unwrap().as_ptr(), 0);
        let net_wm_state_skip_taskbar = (x_intern_atom)(dpy, CString::new("_NET_WM_STATE_SKIP_TASKBAR").unwrap().as_ptr(), 0);
        let net_wm_state_skip_pager = (x_intern_atom)(dpy, CString::new("_NET_WM_STATE_SKIP_PAGER").unwrap().as_ptr(), 0);

        let net_wm_window_type = (x_intern_atom)(dpy, CString::new("_NET_WM_WINDOW_TYPE").unwrap().as_ptr(), 0);
        let net_wm_window_type_dock = (x_intern_atom)(dpy, CString::new("_NET_WM_WINDOW_TYPE_DOCK").unwrap().as_ptr(), 0);

        // Unmap briefly so the WM releases the window from taskbar/dock and honors override_redirect
        (x_unmap_window)(dpy, win);
        (x_sync)(dpy, 0);

        // Set override_redirect = True so the WM never adds it to the taskbar or lowers it below fullscreen apps
        let mut attrs: XSetWindowAttributes = std::mem::zeroed();
        attrs.override_redirect = 1;
        (x_change_attrs)(dpy, win, CW_OVERRIDE_REDIRECT, &mut attrs);

        // Set window type to DOCK and state to ABOVE + SKIP_TASKBAR + SKIP_PAGER while unmapped
        let window_types = [net_wm_window_type_dock];
        (x_change_property)(
            dpy,
            win,
            net_wm_window_type,
            XA_ATOM,
            32,
            PROP_MODE_REPLACE,
            window_types.as_ptr() as *const c_uchar,
            1,
        );

        let states = [
            net_wm_state_above,
            net_wm_state_skip_taskbar,
            net_wm_state_skip_pager,
        ];
        (x_change_property)(
            dpy,
            win,
            net_wm_state,
            XA_ATOM,
            32,
            PROP_MODE_REPLACE,
            states.as_ptr() as *const c_uchar,
            states.len() as c_int,
        );

        // Move window to target position before remapping
        if let Some((x, y)) = target_pos {
            if let Ok(x_move_window) = lib_x11.get::<FnXMoveWindow>(b"XMoveWindow\0") {
                (x_move_window)(dpy, win, x, y);
            }
        }

        // Remap as override-redirect overlay
        (x_map_window)(dpy, win);

        // Send EWMH ClientMessage events as well for WMs that inspect them
        for &(atom1, atom2) in &[
            (net_wm_state_above, 0),
            (net_wm_state_skip_taskbar, net_wm_state_skip_pager),
        ] {
            let mut msg_event = XClientMessageEvent {
                type_: CLIENT_MESSAGE,
                serial: 0,
                send_event: 1,
                display: dpy,
                window: win,
                message_type: net_wm_state,
                format: 32,
                data: [1, atom1 as c_long, atom2 as c_long, 1, 0],
            };
            (x_send_event)(
                dpy,
                root,
                0,
                SUBSTRUCTURE_REDIRECT_MASK | SUBSTRUCTURE_NOTIFY_MASK,
                &mut msg_event as *mut _ as *mut c_void,
            );
        }

        (x_raise_window)(dpy, win);
        (x_flush)(dpy);

        // Apply XFixes click-through if enabled
        if click_through {
            if let Ok(lib_xfixes) = libloading::Library::new("libXfixes.so.3")
                .or_else(|_| libloading::Library::new("libXfixes.so"))
            {
                if let (Ok(x_fixes_create_region), Ok(x_fixes_set_shape), Ok(x_fixes_destroy_region)) = (
                    lib_xfixes.get::<FnXFixesCreateRegion>(b"XFixesCreateRegion\0"),
                    lib_xfixes.get::<FnXFixesSetWindowShapeRegion>(b"XFixesSetWindowShapeRegion\0"),
                    lib_xfixes.get::<FnXFixesDestroyRegion>(b"XFixesDestroyRegion\0"),
                ) {
                    let region = (x_fixes_create_region)(dpy, std::ptr::null_mut(), 0);
                    (x_fixes_set_shape)(dpy, win, SHAPE_INPUT, 0, 0, region);
                    (x_fixes_destroy_region)(dpy, region);
                    (x_flush)(dpy);
                }
            }
        }

        (x_close_display)(dpy);
        log::info!("Configured X11 override-redirect overlay on window {}", win);
        Some(win as u64)
    }
}

/// Moves and raises an existing X11 overlay window without unmapping it.
pub fn move_and_raise_window(win_id: u64, pos: Option<(i32, i32)>) {
    if win_id == 0 {
        return;
    }
    unsafe {
        let Ok(lib_x11) = libloading::Library::new("libX11.so.6")
            .or_else(|_| libloading::Library::new("libX11.so"))
        else {
            return;
        };
        let Ok(x_open_display) = lib_x11.get::<FnXOpenDisplay>(b"XOpenDisplay\0") else { return; };
        let Ok(x_close_display) = lib_x11.get::<FnXCloseDisplay>(b"XCloseDisplay\0") else { return; };
        let Ok(x_raise_window) = lib_x11.get::<FnXRaiseWindow>(b"XRaiseWindow\0") else { return; };
        let Ok(x_flush) = lib_x11.get::<FnXFlush>(b"XFlush\0") else { return; };

        let dpy = (x_open_display)(std::ptr::null());
        if dpy.is_null() {
            return;
        }
        if let Some((x, y)) = pos {
            if let Ok(x_move_window) = lib_x11.get::<FnXMoveWindow>(b"XMoveWindow\0") {
                (x_move_window)(dpy, win_id as Window, x, y);
            }
        }
        (x_raise_window)(dpy, win_id as Window);
        (x_flush)(dpy);
        (x_close_display)(dpy);
    }
}

/// Maps or unmaps an X11 overlay window cleanly for toggle visibility.
pub fn set_window_visible(win_id: u64, visible: bool) {
    if win_id == 0 {
        return;
    }
    unsafe {
        let Ok(lib_x11) = libloading::Library::new("libX11.so.6")
            .or_else(|_| libloading::Library::new("libX11.so"))
        else {
            return;
        };
        let Ok(x_open_display) = lib_x11.get::<FnXOpenDisplay>(b"XOpenDisplay\0") else { return; };
        let Ok(x_close_display) = lib_x11.get::<FnXCloseDisplay>(b"XCloseDisplay\0") else { return; };
        let Ok(x_flush) = lib_x11.get::<FnXFlush>(b"XFlush\0") else { return; };

        let dpy = (x_open_display)(std::ptr::null());
        if dpy.is_null() {
            return;
        }
        if visible {
            if let Ok(x_map) = lib_x11.get::<FnXMapWindow>(b"XMapWindow\0") {
                (x_map)(dpy, win_id as Window);
            }
            if let Ok(x_raise) = lib_x11.get::<FnXRaiseWindow>(b"XRaiseWindow\0") {
                (x_raise)(dpy, win_id as Window);
            }
        } else if let Ok(x_unmap) = lib_x11.get::<FnXUnmapWindow>(b"XUnmapWindow\0") {
            (x_unmap)(dpy, win_id as Window);
        }
        (x_flush)(dpy);
        (x_close_display)(dpy);
    }
}

pub fn enforce_always_on_top(target_title: &str, click_through: bool, target_pos: Option<(i32, i32)>) -> bool {
    configure_overlay_window(None, target_title, click_through, target_pos).is_some()
}

/// Sets the Linux X11 window to allow all mouse events to pass directly through to games.
pub fn apply_x11_click_through(win_id: u64) -> bool {
    unsafe {
        let lib_x11 = match libloading::Library::new("libX11.so.6")
            .or_else(|_| libloading::Library::new("libX11.so"))
        {
            Ok(lib) => lib,
            Err(_) => return false,
        };

        let lib_xfixes = match libloading::Library::new("libXfixes.so.3")
            .or_else(|_| libloading::Library::new("libXfixes.so"))
        {
            Ok(lib) => lib,
            Err(_) => return false,
        };

        let x_open_display: libloading::Symbol<FnXOpenDisplay> = match lib_x11.get(b"XOpenDisplay\0") {
            Ok(s) => s,
            Err(_) => return false,
        };
        let x_close_display: libloading::Symbol<FnXCloseDisplay> = match lib_x11.get(b"XCloseDisplay\0") {
            Ok(s) => s,
            Err(_) => return false,
        };
        let x_flush: libloading::Symbol<FnXFlush> = match lib_x11.get(b"XFlush\0") {
            Ok(s) => s,
            Err(_) => return false,
        };
        let x_fixes_create_region: libloading::Symbol<FnXFixesCreateRegion> = match lib_xfixes.get(b"XFixesCreateRegion\0") {
            Ok(s) => s,
            Err(_) => return false,
        };
        let x_fixes_set_shape: libloading::Symbol<FnXFixesSetWindowShapeRegion> = match lib_xfixes.get(b"XFixesSetWindowShapeRegion\0") {
            Ok(s) => s,
            Err(_) => return false,
        };
        let x_fixes_destroy_region: libloading::Symbol<FnXFixesDestroyRegion> = match lib_xfixes.get(b"XFixesDestroyRegion\0") {
            Ok(s) => s,
            Err(_) => return false,
        };

        let dpy = (x_open_display)(std::ptr::null());
        if dpy.is_null() {
            return false;
        }

        let region = (x_fixes_create_region)(dpy, std::ptr::null_mut(), 0);
        (x_fixes_set_shape)(dpy, win_id as Window, SHAPE_INPUT, 0, 0, region);
        (x_fixes_destroy_region)(dpy, region);
        (x_flush)(dpy);
        (x_close_display)(dpy);
        true
    }
}

type FnXDefaultScreen = unsafe extern "C" fn(*mut Display) -> c_int;
type FnXDisplayWidth = unsafe extern "C" fn(*mut Display, c_int) -> c_int;
type FnXDisplayHeight = unsafe extern "C" fn(*mut Display, c_int) -> c_int;

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: f32,
    pub height: f32,
    pub is_primary: bool,
}

/// Parses `xrandr --query` to enumerate connected monitors (primary monitor first).
pub fn get_monitors() -> Vec<MonitorInfo> {
    let mut monitors = Vec::new();
    if let Ok(output) = std::process::Command::new("xrandr").arg("--query").output() {
        if let Ok(text) = String::from_utf8(output.stdout) {
            for line in text.lines() {
                if !line.contains(" connected ") {
                    continue;
                }
                let parts: Vec<&str> = line.split_whitespace().collect();
                let name = match parts.first() {
                    Some(n) => (*n).to_string(),
                    None => continue,
                };
                let is_primary = parts.iter().any(|&p| p == "primary");

                // Find geometry token like "2560x1440+1366+0"
                for part in &parts {
                    if let Some((wh, xy)) = part.split_once('+') {
                        if let (Some((w_s, h_s)), Some((x_s, y_s))) =
                            (wh.split_once('x'), xy.split_once('+'))
                        {
                            if let (Ok(w), Ok(h), Ok(x), Ok(y)) = (
                                w_s.parse::<f32>(),
                                h_s.parse::<f32>(),
                                x_s.parse::<i32>(),
                                y_s.parse::<i32>(),
                            ) {
                                if w > 0.0 && h > 0.0 {
                                    monitors.push(MonitorInfo {
                                        name,
                                        x,
                                        y,
                                        width: w,
                                        height: h,
                                        is_primary,
                                    });
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if monitors.is_empty() {
        let (w, h) = get_screen_resolution();
        monitors.push(MonitorInfo {
            name: "default".to_string(),
            x: 0,
            y: 0,
            width: w,
            height: h,
            is_primary: true,
        });
    } else {
        // Keep primary monitor at index 0, then sort remaining left-to-right
        monitors.sort_by(|a, b| {
            b.is_primary
                .cmp(&a.is_primary)
                .then_with(|| a.x.cmp(&b.x))
                .then_with(|| a.y.cmp(&b.y))
        });
    }

    monitors
}

/// Queries the primary Linux X11 display resolution.
pub fn get_screen_resolution() -> (f32, f32) {
    unsafe {
        if let Ok(lib_x11) = libloading::Library::new("libX11.so.6")
            .or_else(|_| libloading::Library::new("libX11.so"))
        {
            if let (Ok(x_open_display), Ok(x_close_display), Ok(x_default_screen), Ok(x_display_width), Ok(x_display_height)) = (
                lib_x11.get::<FnXOpenDisplay>(b"XOpenDisplay\0"),
                lib_x11.get::<FnXCloseDisplay>(b"XCloseDisplay\0"),
                lib_x11.get::<FnXDefaultScreen>(b"XDefaultScreen\0"),
                lib_x11.get::<FnXDisplayWidth>(b"XDisplayWidth\0"),
                lib_x11.get::<FnXDisplayHeight>(b"XDisplayHeight\0"),
            ) {
                let dpy = (x_open_display)(std::ptr::null());
                if !dpy.is_null() {
                    let screen = (x_default_screen)(dpy);
                    let w = (x_display_width)(dpy, screen) as f32;
                    let h = (x_display_height)(dpy, screen) as f32;
                    (x_close_display)(dpy);
                    if w > 0.0 && h > 0.0 {
                        return (w, h);
                    }
                }
            }
        }
    }
    (2560.0, 1440.0)
}

/// Queries the primary Linux X11 active display refresh rate (Hz).
pub fn get_monitor_refresh_rate() -> f32 {
    if let Ok(output) = std::process::Command::new("xrandr").output() {
        if let Ok(text) = String::from_utf8(output.stdout) {
            for line in text.lines() {
                if line.contains('*') {
                    for part in line.split_whitespace() {
                        if part.ends_with('*') || part.ends_with("*+") {
                            let clean = part.trim_end_matches('*').trim_end_matches('+');
                            if let Ok(rate) = clean.parse::<f32>() {
                                if rate > 0.0 {
                                    return rate;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    180.0
}
