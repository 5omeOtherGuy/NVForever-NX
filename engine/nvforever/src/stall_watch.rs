//! When the main loop stops drawing frames (#5370). A player's game froze for 30 s near
//! Goodsprings and was then closed from Windows' "not responding" prompt (exit code
//! 0xCFFFFFFF); its run log only showed a 30 s gap, with nothing to say what the main thread
//! was doing.
//!
//! A thread of its own watches the frame count the main loop raises each frame ([`tick`],
//! in `Last`). When it has not moved for [`STALL_SECS`], the thread logs once that the main
//! loop has drawn no frame since, and, once a run, asks the exit watcher (exit_watch.rs, a
//! process of its own) for a minidump of the game: it writes `<run log>.hang`, holding the
//! dump's path. The watcher writes the dump from outside, as native_crash.rs names a native
//! crash's (`crash-<stamp>-<pid>.dmp`), so a run the player then ends sends it as a native
//! end sends its dump (reports/mod.rs `finish_earlier`; only with reports on). When frames
//! come again, the thread logs how long they stopped.
//!
//! Out of process because a dump written by a thread of the game suspends every other
//! thread first, and the stalled one may hold a lock the dump writer then waits on (the
//! heap's, the loader's): a stall the game would have come out of would become a hang of
//! its own making [documented: Microsoft, "MiniDumpWriteDump": "MiniDumpWriteDump should be
//! called from a separate process if at all possible"]. Writing the request file and the
//! log line can wait on such a lock too; then only this thread waits.
//!
//! A load that keeps the main loop from drawing for longer than [`STALL_SECS`] is logged
//! and dumped as a stall too; the dump stays on the player's PC unless the run then ends
//! uncleanly.
//!
//! A run that dumped on a stall and later crashes natively has one dump file for both (the
//! same `crash-<stamp>-<pid>.dmp` path): the crash's wins. native_crash.rs opens the path
//! with `File::create`, which empties the stall's dump and writes the crash's over it; the
//! exit watcher writes only to a path that is not there yet (exit_watch.rs `may_dump`,
//! `File::create_new`) and once a run, so it never writes over a crash's dump. When the
//! crash's dump cannot be written after the file was opened, the stall's is lost with it.
//!
//! Test aid `NVF_PLAY_TEST_STALL=<seconds>:<length>`: the main thread sleeps `length`
//! seconds once, `seconds` after the first frame, as a frozen main loop would.

use bevy::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How long the main loop may draw no frame before it is a stall [our choice: longer than
/// any frame a running game has (the loading screen draws), well under the 30 s report].
pub const STALL_SECS: f32 = 10.0;

/// The frames drawn so far.
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// The request file's name for a run log: `<run log>.hang`.
pub fn request_path(log: &Path) -> PathBuf {
    let mut s = log.as_os_str().to_owned();
    s.push(".hang");
    PathBuf::from(s)
}

/// Start the watch for this run: `log` is its run log, `dump` where a dump of it goes.
pub fn install(log: &Path, dump: PathBuf) {
    if std::env::var("NVF_EXIT_WATCH").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    let request = request_path(log);
    let _ = std::thread::Builder::new().name("nvf-stall-watch".into()).spawn(move || watch(&request, &dump));
}

/// One frame drawn (a `Last` system).
pub fn tick() {
    FRAMES.fetch_add(1, Ordering::Relaxed);
}

/// What the watch says when frames stop and when they come again, by the frame count.
#[derive(Debug, Default)]
struct Watch {
    seen: u64,
    since: Option<Instant>,
    stalled: bool,
    asked: bool,
}

/// What happened this look: a stall began (seconds since the last frame), or ended
/// (seconds it lasted).
#[derive(Debug, PartialEq)]
enum Turn {
    Stalled(f32),
    Over(f32),
}

impl Watch {
    fn look(&mut self, frames: u64, now: Instant) -> Option<Turn> {
        if frames != self.seen {
            self.seen = frames;
            let lasted = self.since.replace(now).map(|t| now.duration_since(t).as_secs_f32());
            return std::mem::take(&mut self.stalled).then(|| Turn::Over(lasted.unwrap_or(0.0)));
        }
        // Before the first frame: the start's own loading, not a stall.
        let since = self.since?;
        let gap = now.duration_since(since).as_secs_f32();
        (!self.stalled && gap >= STALL_SECS).then(|| {
            self.stalled = true;
            Turn::Stalled(gap)
        })
    }
}

fn watch(request: &Path, dump: &Path) {
    let mut w = Watch::default();
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let frames = FRAMES.load(Ordering::Relaxed);
        match w.look(frames, Instant::now()) {
            Some(Turn::Stalled(gap)) => {
                let ask = cfg!(windows) && !std::mem::replace(&mut w.asked, true);
                let asked = ask && std::fs::write(request, dump.as_os_str().to_string_lossy().as_bytes()).is_ok();
                warn!(
                    "stall: the main loop has drawn no frame for {gap:.0} s (after frame {frames}){}",
                    if asked { format!("; the exit watcher is asked for a dump of the game ({})", dump.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()) } else { String::new() }
                );
            }
            Some(Turn::Over(lasted)) => {
                // Not taken yet: no dump wanted of a game that runs again.
                let _ = std::fs::remove_file(request);
                warn!("stall: frames again after {lasted:.1} s without one");
            }
            None => {}
        }
    }
}

/// [`tick`], and the test aid's sleep.
pub fn frame(mut aid: Local<Option<Option<(f32, f32)>>>, mut first: Local<Option<Instant>>) {
    tick();
    let start = *first.get_or_insert_with(Instant::now);
    let at = aid.get_or_insert_with(|| {
        let v = std::env::var("NVF_PLAY_TEST_STALL").ok()?;
        let (a, b) = v.split_once(':')?;
        Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
    });
    if let Some((after, length)) = *at {
        if start.elapsed().as_secs_f32() >= after {
            warn!("test aid NVF_PLAY_TEST_STALL: the main thread sleeps {length} s");
            *aid = Some(None);
            std::thread::sleep(Duration::from_secs_f32(length.max(0.0)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stall_is_told_once_and_its_end_with_its_length() {
        let t0 = Instant::now();
        let at = |s: f32| t0 + Duration::from_secs_f32(s);
        let mut w = Watch::default();
        assert_eq!(w.look(0, at(30.0)), None, "before the first frame: the start's loading");
        assert_eq!(w.look(1, at(31.0)), None);
        assert_eq!(w.look(1, at(31.0 + STALL_SECS - 0.5)), None, "not yet");
        assert_eq!(w.look(1, at(31.0 + STALL_SECS)), Some(Turn::Stalled(STALL_SECS)));
        assert_eq!(w.look(1, at(60.0)), None, "told once");
        assert_eq!(w.look(2, at(61.0)), Some(Turn::Over(30.0)));
        assert_eq!(w.look(3, at(61.1)), None, "frames as usual");
    }

    #[test]
    fn the_request_sits_beside_the_run_log() {
        assert_eq!(request_path(Path::new("logs/nvforever-1-7.log")), PathBuf::from("logs/nvforever-1-7.log.hang"));
    }
}
