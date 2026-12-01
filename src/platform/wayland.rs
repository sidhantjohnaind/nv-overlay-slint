use std::env;

/// Checks if running under a Linux Wayland compositor (KDE Plasma Wayland, GNOME Wayland, Hyprland, Sway, Gamescope).
pub fn is_wayland_session() -> bool {
    let session_type = env::var("XDG_SESSION_TYPE").unwrap_or_default().to_lowercase();
    session_type == "wayland" || env::var("WAYLAND_DISPLAY").is_ok()
}

/// Optimizes environment variables for Linux Wayland and Gamescope compatibility.
/// On Wayland sessions with XWayland (`DISPLAY` set), prefers the X11 backend so
/// override-redirect, top-right positioning, skip-taskbar, and XFixes click-through work.
pub fn setup_wayland_env() {
    if is_wayland_session() {
        let has_xwayland = env::var("DISPLAY").map(|d| !d.is_empty()).unwrap_or(false);
        if env::var("WINIT_UNIX_BACKEND").is_err() {
            if has_xwayland {
                log::info!("Linux Wayland session with XWayland detected. Using X11 backend for overlay positioning & click-through.");
                env::set_var("WINIT_UNIX_BACKEND", "x11");
            } else {
                log::info!("Linux Wayland session detected (no XWayland). Using Wayland backend.");
                env::set_var("WINIT_UNIX_BACKEND", "wayland,x11");
            }
        }
    }
}
