// SPDX-License-Identifier: MIT OR Apache-2.0

wit_bindgen::generate!({
    path: "../../../schemas/codemod/wit",
    world: "code-mod",
});

struct Hello;

impl Guest for Hello {
    fn init() -> Result<(), String> {
        use nvforever::api::{codemod, game_time, log, random};

        let id = codemod::self_id();
        let version = codemod::is_loaded(&id).unwrap_or_default();
        log::write(
            log::Level::Info,
            &format!(
                "Hello from {id} {version} (API {}, frame {}, hour {}, roll {})",
                codemod::api_version(),
                game_time::frame(),
                game_time::game_hour(),
                random::next_u32(),
            ),
        );
        Ok(())
    }

    fn on_visual_tick(_: f32) {}
    fn on_config_changed(_: String) {}
    fn on_shutdown() {}
}

export!(Hello);
