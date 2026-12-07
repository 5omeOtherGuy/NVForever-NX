use super::{
    nvforever::api::{events, hooks, script::CallCtx},
    types, Game, Host, Tier, XVal,
};
use fnv_game::functions::codemod::ParamKind;
use std::future::{poll_fn, Future};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

type Task = Box<dyn FnOnce(&mut Host, Option<&mut Game<'_>>) + Send>;

/// A pending import yields its operation to the caller holding the game borrow.
/// This keeps borrowed game state out of Wasmtime stores and permits calls into
/// a different store while the caller's Wasm stack is suspended.
#[derive(Clone, Default)]
pub(super) struct Bridge(Arc<Mutex<Option<Task>>>);

// A cancelled or unwound guest future must not retain an import or its reply.
struct PendingImport<'a>(&'a Bridge);

impl Drop for PendingImport<'_> {
    fn drop(&mut self) {
        self.0.take();
    }
}

impl Bridge {
    fn take(&self) -> Option<Task> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    pub(super) async fn request<R: Send + 'static>(
        &self,
        task: impl FnOnce(&mut Host, Option<&mut Game<'_>>) -> R + Send + 'static,
    ) -> R {
        let response = Arc::new(Mutex::new(None));
        let output = Arc::clone(&response);
        let previous = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(Box::new(move |host, game| {
                let result = task(host, game);
                *output.lock().unwrap() = Some(result);
            }));
        assert!(
            previous.is_none(),
            "only one gameplay import can run per store"
        );
        poll_fn(|_| match response.lock().unwrap().take() {
            Some(result) => Poll::Ready(result),
            None => Poll::Pending,
        })
        .await
    }

    pub(super) fn drive<T>(
        &self,
        host: &mut Host,
        mut game: Option<&mut Game<'_>>,
        future: impl Future<Output = wasmtime::Result<T>>,
    ) -> wasmtime::Result<T> {
        let _pending = PendingImport(self);
        let mut future = std::pin::pin!(future);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            match future.as_mut().poll(&mut cx) {
                Poll::Ready(result) => return result,
                Poll::Pending => {
                    let task = self.take().ok_or_else(|| {
                        wasmtime::Error::msg("guest yielded without a pending gameplay import")
                    })?;
                    task(host, game.as_deref_mut());
                }
            }
        }
    }

    pub(super) fn without_game<T>(
        future: impl Future<Output = wasmtime::Result<T>>,
    ) -> wasmtime::Result<T> {
        let mut future = std::pin::pin!(future);
        match future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(result) => result,
            Poll::Pending => Err(wasmtime::Error::msg("visual guest yielded unexpectedly")),
        }
    }
}

pub type ErrorCode = types::ErrorCode;

#[derive(Debug)]
pub struct GuestError {
    pub code: ErrorCode,
    pub message: String,
}

impl GuestError {
    pub(super) fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for GuestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for GuestError {}

impl From<String> for GuestError {
    fn from(message: String) -> Self {
        Self::new(ErrorCode::Failed, message)
    }
}

impl From<GuestError> for types::Error {
    fn from(error: GuestError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

pub(super) fn from_wit(value: types::Value) -> XVal {
    match value {
        types::Value::None => XVal::Ref(0),
        types::Value::Int(n) => XVal::Num(f64::from(n)),
        types::Value::Number(n) => XVal::Num(n),
        types::Value::Form(r) => XVal::Ref(r),
        types::Value::Text(s) => XVal::Str(s),
    }
}

pub(super) fn to_wit(value: XVal, kind: ParamKind) -> Result<types::Value, GuestError> {
    Ok(match value {
        XVal::Num(n) if kind == ParamKind::Int => types::Value::Int(n as i32),
        XVal::Num(n) => types::Value::Number(n),
        XVal::Ref(0) => types::Value::None,
        XVal::Ref(r) => types::Value::Form(r),
        XVal::Str(s) => types::Value::Text(s),
        XVal::Array(_) => {
            return Err(GuestError::new(
                ErrorCode::WrongType,
                "array values are not supported by the code-mod API",
            ));
        }
    })
}

pub(super) type FunctionArgs = (u32, Vec<types::Value>, CallCtx);
pub(super) enum GuestOutput {
    Unit,
    Function(Result<types::Value, String>),
    Hook(Vec<u8>),
}

pub(super) enum GuestCall<'a> {
    Config(&'a str),
    Event(events::Event),
    Hook(hooks::Hook, Vec<u8>),
    Shutdown,
    Function {
        id: u32,
        args: &'a [types::Value],
        context: &'a CallCtx,
    },
}

impl GuestCall<'_> {
    pub(super) async fn run(self, tier: &mut Tier) -> wasmtime::Result<GuestOutput> {
        match self {
            Self::Config(key) => {
                if let Some(f) = tier.on_config {
                    f.call_async(&mut tier.store, (key.to_owned(),)).await?;
                }
            }
            Self::Event(event) => {
                if let Some(f) = tier.on_event {
                    f.call_async(&mut tier.store, (event,)).await?;
                }
            }
            Self::Hook(hook, input) => {
                let f = tier.on_hook.expect("registered hook has an export");
                let (value,) = f.call_async(&mut tier.store, (hook, input)).await?;
                return Ok(GuestOutput::Hook(value));
            }
            Self::Shutdown => tier.bindings.call_on_shutdown(&mut tier.store).await?,
            Self::Function { id, args, context } => {
                let f = tier
                    .call_function
                    .ok_or_else(|| wasmtime::Error::msg("guest call-function export is missing"))?;
                let (value,) = f
                    .call_async(&mut tier.store, (id, args.to_vec(), context.clone()))
                    .await?;
                return Ok(GuestOutput::Function(value));
            }
        }
        Ok(GuestOutput::Unit)
    }
}
