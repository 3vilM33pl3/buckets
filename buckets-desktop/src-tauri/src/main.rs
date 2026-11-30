// SPDX-License-Identifier: MIT
// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    nvidia_wayland_workaround();
    buckets_desktop_lib::run()
}

/// WebKitGTK's GPU renderer fails on NVIDIA under Wayland with "Error 71
/// (Protocol error)" because of explicit sync. Turning explicit sync off keeps
/// the GPU renderer (smooth at 4K); the older workaround,
/// WEBKIT_DISABLE_DMABUF_RENDERER=1, paints in software and is slow on large
/// screens. Runs before any thread starts, and only when nothing was chosen
/// by hand.
fn nvidia_wayland_workaround() {
    #[cfg(target_os = "linux")]
    {
        let unset = |k: &str| std::env::var_os(k).is_none();
        if unset("__NV_DISABLE_EXPLICIT_SYNC")
            && unset("WEBKIT_DISABLE_DMABUF_RENDERER")
            && std::env::var_os("WAYLAND_DISPLAY").is_some()
            && std::path::Path::new("/proc/driver/nvidia").exists()
        {
            std::env::set_var("__NV_DISABLE_EXPLICIT_SYNC", "1");
        }
    }
}
