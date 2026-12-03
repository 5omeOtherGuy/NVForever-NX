//! The program icon on the game window, on Horizon: nothing to set. The console has no title
//! bar, taskbar or window switcher, and no winit window to give an icon to; the NRO carries its
//! own icon for the HOME menu. Same plugin name as the desktop module (`window_icon.rs`).

use bevy::prelude::*;

pub struct WindowIconPlugin;

impl Plugin for WindowIconPlugin {
    fn build(&self, _app: &mut App) {}
}
