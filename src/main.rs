mod config;
mod ipc;
mod platform;
mod telemetry;

use clap::Parser;
use config::AppConfig;
use slint::ComponentHandle;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use telemetry::TelemetryEngine;

slint::include_modules!();

#[derive(Parser, Debug)]
#[command(name = "nv-overlay-slint")]
#[command(author = "Antigravity Team")]
#[command(version = "1.2.0")]
#[command(about = "NVIDIA Performance Overlay (Slint / Zero-GPU Edition)")]
struct CliArgs {
    /// Toggle overlay visibility (used by global hotkey Alt+R)
    #[arg(short, long)]
    toggle: bool,

    /// Cycle overlay layout presets (Basic -> Advanced -> Bandwidth/Stream -> FPS Only)
    #[arg(short, long)]
    cycle: bool,

    /// Switch overlay to the next connected monitor
    #[arg(short, long)]
    monitor: bool,

    /// Move overlay to the next screen corner (Top-Right -> Top-Left -> Bottom-Right -> Bottom-Left)
    #[arg(short, long)]
    position: bool,

    /// Terminate the running background daemon
    #[arg(short, long)]
    quit: bool,
}

fn get_preset_width(preset: i32) -> f32 {
    match preset {
        0 => 430.0, // Basic
        1 => 820.0, // Advanced
        2 => 660.0, // Bandwidth & Streaming
        3 => 160.0, // FPS Only
        _ => 430.0,
    }
}

#[cfg(target_family = "unix")]
fn get_x11_window_id(window: &OverlayWindow) -> Option<u64> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let binding = window.window().window_handle();
    let handle = binding.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Xlib(h) => Some(h.window as u64),
        RawWindowHandle::Xcb(h) => Some(h.window.get() as u64),
        _ => None,
    }
}

#[cfg(target_family = "unix")]
fn compute_monitor_pos(
    monitor_idx: usize,
    preset: i32,
    corner: i32,
    scale_factor: f32,
) -> (i32, i32, String) {
    let monitors = platform::x11::get_monitors();
    let idx = monitor_idx % monitors.len().max(1);
    let mon = &monitors[idx];
    let scale = scale_factor.max(1.0);
    let physical_w = get_preset_width(preset) * scale;
    let physical_h = 30.0 * scale;

    let (pos_x, pos_y) = match corner % 4 {
        1 => (mon.x + 8, mon.y + 48), // Top-Left
        2 => (
            mon.x + (mon.width - physical_w - 16.0).max(0.0) as i32,
            mon.y + (mon.height - physical_h - 48.0).max(0.0) as i32,
        ), // Bottom-Right
        3 => (
            mon.x + 8,
            mon.y + (mon.height - physical_h - 48.0).max(0.0) as i32,
        ), // Bottom-Left
        _ => (
            mon.x + (mon.width - physical_w - 16.0).max(0.0) as i32,
            mon.y + 48,
        ), // Top-Right
    };

    (pos_x, pos_y, format!("{} ({}x{})", mon.name, mon.width as i32, mon.height as i32))
}

#[cfg(target_family = "unix")]
fn reposition_overlay(
    w: &OverlayWindow,
    wid_ref: &Arc<AtomicU64>,
    monitor_idx: usize,
    preset: i32,
    corner: i32,
) -> (i32, i32, String) {
    let (new_x, new_y, mon_label) =
        compute_monitor_pos(monitor_idx, preset, corner, w.window().scale_factor());
    w.set_align_left(corner % 4 == 1 || corner % 4 == 3);
    w.window().set_position(slint::PhysicalPosition::new(new_x, new_y));
    let wid = wid_ref.load(Ordering::SeqCst);
    if wid != 0 {
        platform::x11::move_and_raise_window(wid, Some((new_x, new_y)));
    } else if let Some(id) = platform::x11::configure_overlay_window(
        get_x11_window_id(w),
        "NV-Overlay HUD",
        true,
        Some((new_x, new_y)),
    ) {
        wid_ref.store(id, Ordering::SeqCst);
    }
    (new_x, new_y, mon_label)
}

fn main() -> Result<(), slint::PlatformError> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let args = CliArgs::parse();

    // 1. Handle CLI commands sent from global hotkeys
    if args.toggle {
        match ipc::send_ipc_command(ipc::IpcCommand::Toggle) {
            Ok(res) => println!("{}", res),
            Err(e) => eprintln!("Error sending toggle command to overlay: {}", e),
        }
        return Ok(());
    }

    if args.cycle {
        match ipc::send_ipc_command(ipc::IpcCommand::Cycle) {
            Ok(res) => println!("{}", res),
            Err(e) => eprintln!("Error sending cycle command to overlay: {}", e),
        }
        return Ok(());
    }

    if args.monitor {
        match ipc::send_ipc_command(ipc::IpcCommand::Monitor) {
            Ok(res) => println!("{}", res),
            Err(e) => eprintln!("Error sending monitor command to overlay: {}", e),
        }
        return Ok(());
    }

    if args.position {
        match ipc::send_ipc_command(ipc::IpcCommand::Position) {
            Ok(res) => println!("{}", res),
            Err(e) => eprintln!("Error sending position command to overlay: {}", e),
        }
        return Ok(());
    }

    if args.quit {
        match ipc::send_ipc_command(ipc::IpcCommand::Quit) {
            Ok(res) => println!("{}", res),
            Err(e) => eprintln!("Error sending quit command to overlay: {}", e),
        }
        return Ok(());
    }

    // 2. Single-Instance Check: If daemon is already running, do NOT launch a second one
    if let Ok(res) = ipc::send_ipc_command(ipc::IpcCommand::Ping) {
        if res.contains("PONG") {
            println!("NV-Overlay is already running in background (press Alt+R to toggle).");
            return Ok(());
        }
    }

    #[cfg(target_os = "linux")]
    let _instance_lock = match ipc::acquire_instance_lock() {
        Some(lock) => lock,
        None => {
            println!("NV-Overlay is already running in background (press Alt+R to toggle).");
            return Ok(());
        }
    };

    // Avoid fractional DPI scaling artifacts on X11 softbuffer transparent windows
    if std::env::var_os("SLINT_SCALE_FACTOR").is_none() {
        std::env::set_var("SLINT_SCALE_FACTOR", "1");
    }

    log::info!("Starting NV-Overlay (Slint / Zero-GPU Edition - 100% Real Hardware Metrics)...");

    platform::init_linux_platform();

    let config = AppConfig::load();

    // Calculate initial position using saved monitor, preset, and corner BEFORE creating the window
    #[cfg(target_family = "unix")]
    let (pos_x, pos_y, init_mon_name) =
        compute_monitor_pos(config.monitor, config.preset, config.position, 1.0);
    #[cfg(not(target_family = "unix"))]
    let (pos_x, pos_y, init_mon_name) = (16, 48, "default".to_string());
    log::info!("Positioning overlay on monitor {} at ({}, {})", init_mon_name, pos_x, pos_y);

    // Configure winit backend so the X11 window is born with override_redirect=true, Dock type,
    // and exact top-right position (prevents taskbar icon flash and center-of-screen spawn).
    {
        let mut event_loop_builder = winit::event_loop::EventLoop::with_user_event();
        #[cfg(target_family = "unix")]
        if std::env::var("DISPLAY").map(|d| !d.is_empty()).unwrap_or(false) {
            use winit::platform::x11::EventLoopBuilderExtX11;
            event_loop_builder.with_x11();
        }

        let backend = i_slint_backend_winit::Backend::builder()
            .with_renderer_name("software")
            .with_event_loop_builder(event_loop_builder)
            .with_window_attributes_hook(move |attrs| {
                let attrs = attrs.with_position(winit::dpi::PhysicalPosition::new(pos_x, pos_y));
                #[cfg(target_family = "unix")]
                let attrs = {
                    use winit::platform::x11::{WindowAttributesExtX11, WindowType};
                    attrs
                        .with_override_redirect(true)
                        .with_x11_window_type(vec![WindowType::Dock])
                };
                attrs
            })
            .build()?;
        let _ = slint::platform::set_platform(Box::new(backend));
    }

    let (telemetry_engine, _rx) = TelemetryEngine::new(&config);
    let engine_rc = Rc::new(telemetry_engine);

    // Create the Slint overlay window
    let window = OverlayWindow::new()?;
    let window_handle = window.as_weak();
    window.set_preset_mode(config.preset);
    window.set_align_left(config.position % 4 == 1 || config.position % 4 == 3);

    // Shared state for IPC callbacks
    let visible_state = Arc::new(AtomicBool::new(true));
    let preset_state = Arc::new(AtomicI32::new(config.preset));
    let monitor_state = Arc::new(AtomicUsize::new(config.monitor));
    let position_state = Arc::new(AtomicI32::new(config.position));
    let x11_win_id = Arc::new(AtomicU64::new(0));

    window.window().set_position(slint::PhysicalPosition::new(pos_x, pos_y));

    // 3. Start IPC Server to handle toggle, preset cycle, monitor switch, and corner move
    {
        let win_weak = window.as_weak();
        let vis = Arc::clone(&visible_state);
        let pre = Arc::clone(&preset_state);
        let mon = Arc::clone(&monitor_state);
        let pos = Arc::clone(&position_state);
        let win_id_ref = Arc::clone(&x11_win_id);

        ipc::start_ipc_server(move |cmd| match cmd {
            ipc::IpcCommand::Toggle => {
                let current = vis.load(Ordering::SeqCst);
                let new_val = !current;
                vis.store(new_val, Ordering::SeqCst);

                let win_clone = win_weak.clone();
                let wid_ref = Arc::clone(&win_id_ref);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = win_clone.upgrade() {
                        w.set_overlay_visible(new_val);
                        #[cfg(target_family = "unix")]
                        {
                            let wid = wid_ref.load(Ordering::SeqCst);
                            platform::x11::set_window_visible(wid, new_val);
                        }
                    }
                });

                log::info!("IPC Toggle: Overlay visibility is now {}", new_val);
                format!("Toggled overlay to {}", new_val)
            }
            ipc::IpcCommand::Cycle => {
                let current = pre.load(Ordering::SeqCst);
                let next_preset = (current + 1) % 4; // Cycle 0 -> 1 -> 2 -> 3 -> 0
                pre.store(next_preset, Ordering::SeqCst);
                let cur_mon = mon.load(Ordering::SeqCst);
                let cur_corner = pos.load(Ordering::SeqCst);
                AppConfig::save_state(next_preset, cur_mon, cur_corner);

                let win_clone = win_weak.clone();
                let wid_ref = Arc::clone(&win_id_ref);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = win_clone.upgrade() {
                        w.set_preset_mode(next_preset);
                        #[cfg(target_family = "unix")]
                        {
                            reposition_overlay(&w, &wid_ref, cur_mon, next_preset, cur_corner);
                        }
                    }
                });

                log::info!("IPC Cycle: Cycled preset to {}", next_preset);
                format!("Cycled preset to {}", next_preset)
            }
            ipc::IpcCommand::Monitor => {
                #[cfg(target_family = "unix")]
                let mon_count = platform::x11::get_monitors().len().max(1);
                #[cfg(not(target_family = "unix"))]
                let mon_count = 1usize;

                let next_mon = (mon.load(Ordering::SeqCst) + 1) % mon_count;
                mon.store(next_mon, Ordering::SeqCst);
                let cur_preset = pre.load(Ordering::SeqCst);
                let cur_corner = pos.load(Ordering::SeqCst);
                AppConfig::save_state(cur_preset, next_mon, cur_corner);

                let win_clone = win_weak.clone();
                let wid_ref = Arc::clone(&win_id_ref);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = win_clone.upgrade() {
                        #[cfg(target_family = "unix")]
                        {
                            let (new_x, new_y, mon_label) =
                                reposition_overlay(&w, &wid_ref, next_mon, cur_preset, cur_corner);
                            log::info!("IPC Monitor: Moved overlay to {} at ({}, {})", mon_label, new_x, new_y);
                        }
                    }
                });

                format!("Switched to monitor index {}", next_mon)
            }
            ipc::IpcCommand::Position => {
                let next_corner = (pos.load(Ordering::SeqCst) + 1) % 4;
                pos.store(next_corner, Ordering::SeqCst);
                let cur_mon = mon.load(Ordering::SeqCst);
                let cur_preset = pre.load(Ordering::SeqCst);
                AppConfig::save_state(cur_preset, cur_mon, next_corner);

                let win_clone = win_weak.clone();
                let wid_ref = Arc::clone(&win_id_ref);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = win_clone.upgrade() {
                        #[cfg(target_family = "unix")]
                        {
                            let (new_x, new_y, mon_label) =
                                reposition_overlay(&w, &wid_ref, cur_mon, cur_preset, next_corner);
                            log::info!("IPC Position: Moved overlay to corner {} on {} at ({}, {})", next_corner, mon_label, new_x, new_y);
                        }
                    }
                });

                let corner_name = match next_corner {
                    0 => "Top-Right",
                    1 => "Top-Left",
                    2 => "Bottom-Right",
                    _ => "Bottom-Left",
                };
                format!("Moved overlay to {}", corner_name)
            }
            ipc::IpcCommand::Quit => {
                log::info!("IPC Quit command received. Exiting.");
                std::process::exit(0);
            }
            ipc::IpcCommand::Settings => "Settings not implemented in Slint edition".to_string(),
            ipc::IpcCommand::Ping => "PONG".to_string(),
        });
    }

    // Periodic 1 FPS (1000ms) timer for zero GPU footprint
    let timer = slint::Timer::default();
    let engine_for_timer = Rc::clone(&engine_rc);
    let win_id_for_timer = Arc::clone(&x11_win_id);
    let vis_for_timer = Arc::clone(&visible_state);

    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(1000),
        move || {
            if let Some(w) = window_handle.upgrade() {
                let m = engine_for_timer.get_latest();

                let fps_str = if m.fps > 0.0 {
                    format!("{:.0}", m.fps)
                } else {
                    "N/A".to_string()
                };
                let lat_str = if m.render_latency > 0.0 {
                    format!("{:.1}", m.render_latency)
                } else {
                    "N/A".to_string()
                };

                let data = TelemetryData {
                    fps: fps_str.into(),
                    latency: lat_str.into(),
                    gpu_util: format!("{:.0}", m.gpu_util).into(),
                    gpu_mem_util: format!("{:.0}", m.gpu_mem_util).into(),
                    gpu_encoder_util: format!("{:.0}", m.gpu_encoder_util).into(),
                    gpu_temp: format!("{:.0}", m.gpu_temp).into(),
                    gpu_clock: format!("{}", m.gpu_clock).into(),
                    gpu_mem_clock: format!("{}", m.gpu_mem_clock).into(),
                    gpu_power: format!("{:.0}", m.gpu_power).into(),
                    gpu_fan: format!("{}", m.gpu_fan_speed).into(),
                    vram_used: format!("{:.1}", m.vram_used).into(),
                    cpu_util: format!("{:.0}", m.cpu_util).into(),
                    cpu_temp: format!("{:.0}", m.cpu_temp).into(),
                    ram_used: format!("{:.1}", m.ram_used).into(),
                };

                w.set_data(data);

                #[cfg(target_family = "unix")]
                if vis_for_timer.load(Ordering::Relaxed) {
                    let wid = win_id_for_timer.load(Ordering::SeqCst);
                    if wid != 0 {
                        platform::x11::move_and_raise_window(wid, None);
                    } else if let Some(id) = platform::x11::configure_overlay_window(
                        get_x11_window_id(&w),
                        "NV-Overlay HUD",
                        true,
                        Some((pos_x, pos_y)),
                    ) {
                        win_id_for_timer.store(id, Ordering::SeqCst);
                    }
                }
            }
        },
    );

    // Apply X11 override-redirect, click-through, and always-on-top docking once window is created
    let win_handle_clone = window.as_weak();
    let win_id_for_init = Arc::clone(&x11_win_id);
    slint::Timer::single_shot(std::time::Duration::from_millis(150), move || {
        if let Some(w) = win_handle_clone.upgrade() {
            #[cfg(target_family = "unix")]
            if let Some(id) = platform::x11::configure_overlay_window(
                get_x11_window_id(&w),
                "NV-Overlay HUD",
                true,
                Some((pos_x, pos_y)),
            ) {
                win_id_for_init.store(id, Ordering::SeqCst);
            }
        }
    });

    window.run()
}
