//! Desktop entry point; Android starts the same engine through NativeActivity.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> bevy::app::AppExit {
    nvforever::run()
}
