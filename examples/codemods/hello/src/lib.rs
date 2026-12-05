// SPDX-License-Identifier: MIT OR Apache-2.0

wit_bindgen::generate!({
    path: "../../../schemas/codemod/wit",
    world: "code-mod-with-functions",
});

use nvforever::api::{script, storage};
use std::cell::Cell;

struct Hello;

thread_local! {
    static ADD_ID: Cell<Option<u32>> = const { Cell::new(None) };
}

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
        let params = ["a", "b"].map(|name| script::Param {
            name: name.into(),
            kind: script::ParamType::Int,
            optional: false,
        });
        let id = script::register("Hello_Add", &params, script::ParamType::Int)
            .map_err(|e| e.message)?;
        ADD_ID.set(Some(id));
        Ok(())
    }

    fn call_function(id: u32, args: Vec<Value>, _: script::CallCtx) -> Result<Value, String> {
        if ADD_ID.get() != Some(id) {
            return Err("unknown function ID".into());
        }
        let [Value::Int(a), Value::Int(b)] = args.as_slice() else {
            return Err("Hello_Add expects two integers".into());
        };
        let total = a.checked_add(*b).ok_or("integer overflow")?;
        let counter = match storage::get("calls") {
            Some(bytes) => {
                u64::from_le_bytes(bytes.try_into().map_err(|_| "invalid saved call counter")?)
            }
            None => 0,
        };
        let count = counter.checked_add(1).ok_or("call counter overflow")?;
        storage::set("calls", &count.to_le_bytes()).map_err(|e| e.message)?;
        Ok(Value::Int(total))
    }

    fn on_visual_tick(_: f32) {}
    fn on_config_changed(_: String) {}
    fn on_shutdown() {}
}

export!(Hello);
