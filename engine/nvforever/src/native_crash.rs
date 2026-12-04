//! Native crash dumps (docs/design/player-reports.md §3.2; #1425, #1825): a crash no Rust
//! code sees (an access violation in a driver or in the game, a fault while shutting down)
//! leaves `<home>\logs\crash-<UTC time>-<pid>.dmp`, a small Windows minidump (thread stacks
//! and the module list, no heap: `MiniDumpNormal`, usually well under 1 MB), beside the run
//! log, which gets a line naming it and the module the code was in, with the offset (a crash
//! inside a known overlay, such as RTSS's hook, gets a second line saying so: #4958). Written whether or not the player sends reports (it
//! helps players who send files by hand); sent only with reports on (reports/upload.rs).
//!
//! An unhandled-exception filter (`SetUnhandledExceptionFilter`): it runs only for an
//! exception nothing else handled, writes the dump, and lets the process end as Windows
//! would have ended it. Rust panics never reach it (crash.rs's panic hook has those). A stack
//! overflow does (Rust's own handler prints its message and lets the exception go on), but on
//! a stack with no room left, so the filter returns at once for one: no dump, no line.
//!
//! Limits [our notes]: the dump is written on the crashing thread, as is common; after heap
//! corruption creating the file or `MiniDumpWriteDump` itself can fail or hang there (a
//! watcher thread that writes the dump for the crashing one would avoid that, later). A
//! driver or library that calls `SetUnhandledExceptionFilter` after us replaces this filter
//! without telling us; such a crash then leaves no dump, only the run log's `native` end.
//!
//! Test aid `NVF_PLAY_TEST_NATIVE_CRASH=<seconds>`: a thread of its own causes an access
//! violation that long after the first frame, so the dump can be checked.

use std::path::PathBuf;
use std::sync::OnceLock;

/// Where this run's dump goes, decided at the start (nothing is worked out mid-crash).
static DUMP_PATH: OnceLock<PathBuf> = OnceLock::new();

/// Where this run's dump goes (set by [`install`]); a stall's dump goes there too
/// (stall_watch.rs).
pub fn dump_path() -> Option<PathBuf> {
    DUMP_PATH.get().cloned()
}

/// Dumps kept in the logs folder, the newest ones [our choice: they are larger than reports].
pub const KEEP_DUMPS: usize = 5;

/// Set the filter; `dir` is the logs folder and `stamp` this run's time stamp.
pub fn install(dir: &std::path::Path, stamp: &str) {
    let _ = DUMP_PATH.set(dir.join(format!("crash-{stamp}-{}.dmp", std::process::id())));
    #[cfg(windows)]
    win::install();
    test_crash();
}

fn test_crash() {
    let Some(secs) = std::env::var("NVF_PLAY_TEST_NATIVE_CRASH").ok().and_then(|v| v.trim().parse::<f32>().ok()) else { return };
    let _ = std::thread::Builder::new().name("nvf-test-native-crash".into()).spawn(move || {
        while crate::crash::place_text().is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        std::thread::sleep(std::time::Duration::from_secs_f32(secs.max(0.0)));
        bevy::log::warn!("test aid NVF_PLAY_TEST_NATIVE_CRASH: an access violation now");
        // An access violation, on purpose: a write to an address no process maps.
        // SAFETY: none; this is the test aid's crash.
        unsafe { std::ptr::without_provenance_mut::<u32>(16).write_volatile(1) };
    });
}

#[cfg(windows)]
mod win {
    use super::DUMP_PATH;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Diagnostics::Debug::{
        MiniDumpNormal, MiniDumpWriteDump, SetUnhandledExceptionFilter, EXCEPTION_POINTERS, MINIDUMP_EXCEPTION_INFORMATION,
    };
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId};

    /// Let the exception go on to Windows' own handling (the process ends).
    const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
    /// STATUS_STACK_OVERFLOW [documented: Microsoft's NTSTATUS values, ntstatus.h].
    const EXCEPTION_STACK_OVERFLOW: u32 = 0xC000_00FD;

    pub fn install() {
        // SAFETY: setting a process-wide filter; `filter` has the signature Windows calls.
        unsafe { SetUnhandledExceptionFilter(Some(filter)) };
    }

    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        let Some(path) = DUMP_PATH.get() else { return EXCEPTION_CONTINUE_SEARCH };
        // SAFETY: Windows passes a valid EXCEPTION_POINTERS; both pointers are checked.
        let (code, address): (u32, usize) = if info.is_null() || unsafe { (*info).ExceptionRecord.is_null() } {
            (0, 0)
        } else {
            let r = unsafe { &*(*info).ExceptionRecord };
            (r.ExceptionCode as u32, r.ExceptionAddress as usize)
        };
        // A stack overflow: no stack left to write a file with (module notes).
        if code == EXCEPTION_STACK_OVERFLOW {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let written = std::fs::File::create(path).ok().is_some_and(|file| {
            let ex = MINIDUMP_EXCEPTION_INFORMATION { ThreadId: unsafe { GetCurrentThreadId() }, ExceptionPointers: info as *mut _, ClientPointers: 0 };
            // SAFETY: the handle is a file opened for writing above; `ex` lives across the call.
            unsafe {
                MiniDumpWriteDump(GetCurrentProcess(), GetCurrentProcessId(), file.as_raw_handle(), MiniDumpNormal, &ex, std::ptr::null(), std::ptr::null()) != 0
            }
        });
        let mut name = [0u16; 260];
        let module = module_at(address, &mut name);
        let module_name = module.map(|(_, len)| String::from_utf16_lossy(&name[..len]));
        // The file name only: a module's folder can be the player's (crash.rs, Privacy).
        let at = module.zip(module_name.as_deref()).map(|((base, _), m)| crate::crash::FaultAt {
            address,
            module: m.rsplit(['\\', '/']).next().unwrap_or(m),
            offset: address.wrapping_sub(base),
        });
        crate::crash::native_crash_line(code, written.then_some(path.as_path()), at.as_ref());
        EXCEPTION_CONTINUE_SEARCH
    }

    /// The module whose code holds `address`: its base and its path's length in `name`
    /// (#4958). A loader lookup that takes no reference and no lock of ours; None for code
    /// outside every module (made at run time) or an address of 0.
    fn module_at(address: usize, name: &mut [u16; 260]) -> Option<(usize, usize)> {
        if address == 0 {
            return None;
        }
        let mut module = std::ptr::null_mut();
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        // SAFETY: with FROM_ADDRESS the "name" is an address the call only compares against
        // the loaded modules' ranges; `module` is written on success.
        if unsafe { GetModuleHandleExW(flags, address as *const u16, &mut module) } == 0 {
            return None;
        }
        // SAFETY: `name` holds 260 UTF-16 units, the size passed.
        let len = unsafe { GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32) } as usize;
        (len > 0).then_some((module as usize, len.min(name.len())))
    }
}
