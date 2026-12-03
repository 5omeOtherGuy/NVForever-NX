//! Desktop entry point; Android starts the same engine through NativeActivity.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(target_os = "horizon"))]
fn main() -> bevy::app::AppExit {
    nvforever::run()
}

/// The Switch: bevy-horizon's logging and the port's arguments (`nvforever::run_horizon`).
#[cfg(target_os = "horizon")]
fn main() -> bevy::app::AppExit {
    nvforever::run_horizon()
}
