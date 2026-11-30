//! Crash logs. These programs have no console, so a crash (a Rust panic) used to close them without a trace. Each one
//! is now written to a text file first, in `crashes` in Canopy's profile folder (`%APPDATA%\Canopy`, or
//! `CANOPY_PROFILE`): what broke, which app was drawing, and what was running. Logs stay on this computer.

use canopy_core::files::unique_name;
use canopy_core::settings::profile_dir;
use std::cell::Cell;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// The newest logs kept.
const KEEP: usize = 20;

thread_local! {
    static DRAWING: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// Draws `app` (its name) or ticks it, so a crash meanwhile says whose it was: where it happened is often in code every
/// app shares, or in Rust's own.
pub fn drawing<R>(app: &'static str, draw: impl FnOnce() -> R) -> R {
    let before = DRAWING.replace(Some(app));
    let drawn = draw();
    DRAWING.set(before);
    drawn
}

/// Writes a log of every crash in this program from now on.
pub fn log_crashes(program: &'static str) {
    log_crashes_in(program, profile_dir().join("crashes"));
}

fn log_crashes_in(program: &'static str, dir: PathBuf) {
    let before = std::panic::take_hook();
    // A crash that keeps happening (in background work that's tried again) is logged once.
    let logged = Mutex::new(Vec::new());
    std::panic::set_hook(Box::new(move |info| {
        let what = info.to_string();
        let new = logged.lock().is_ok_and(|mut logged| {
            let new = !logged.contains(&what);
            if new {
                logged.push(what);
            }
            new
        });
        if new {
            write(&dir, program, &report(program, info));
        }
        before(info);
    }));
}

fn report(program: &str, info: &PanicHookInfo) -> String {
    let thread = std::thread::current();
    let name = thread.name().unwrap_or("in the background");
    let outcome = if name == "main" { "It closed" } else { "It kept running" };
    let app = DRAWING.get().map_or(String::new(), |app| format!("App: {app}\n"));
    // Every build has the same version number, so the exe's date says which one this was.
    let exe = std::env::current_exe().unwrap_or_default();
    let built = std::fs::metadata(&exe).and_then(|meta| meta.modified()).map_or("unknown".into(), local_time);
    format!(
        "{program} crashed on {now}. {outcome}.\n\n{app}Thread: {name}\nProgram: {exe}\nBuilt: {built}\n\n{info}\n\nWhat was running, newest first:\n{stack}\n",
        now = local_time(SystemTime::now()),
        exe = exe.display(),
        stack = std::backtrace::Backtrace::force_capture(),
    )
}

/// Saves a log, quietly (there's nobody to tell), and clears all but the newest.
fn write(dir: &Path, program: &str, report: &str) {
    let name = format!("{program} {}.txt", local_time(SystemTime::now()).replace(':', "-"));
    if std::fs::create_dir_all(dir).is_err() || std::fs::write(dir.join(unique_name(dir, &name)), report).is_err() {
        return;
    }
    let mut logs: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|e| e == "txt"))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    logs.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, old) in logs.iter().skip(KEEP) {
        let _ = std::fs::remove_file(old);
    }
}

/// A moment on this computer's clock: "2026-11-30 10:21:31".
#[cfg(windows)]
fn local_time(at: SystemTime) -> String {
    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct Clock {
        year: u16,
        month: u16,
        weekday: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FileTimeToSystemTime(time: *const FileTime, utc: *mut Clock) -> i32;
        fn SystemTimeToTzSpecificLocalTime(zone: *const std::ffi::c_void, utc: *const Clock, local: *mut Clock) -> i32;
    }
    /// Windows counts in 100 ns steps from 1601, 11,644,473,600 s before 1970.
    const TO_1970: u64 = 11_644_473_600;
    let since_1970 = at.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let ticks = (since_1970 + TO_1970) * 10_000_000;
    let time = FileTime { low: ticks as u32, high: (ticks >> 32) as u32 };
    let (mut utc, mut local) = (Clock::default(), Clock::default());
    // SAFETY: both fill structures we own (FILETIME and SYSTEMTIME); no zone means the computer's own.
    let known = unsafe {
        FileTimeToSystemTime(&time, &mut utc) != 0 && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) != 0
    };
    let c = if known { local } else { utc };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", c.year, c.month, c.day, c.hour, c.minute, c.second)
}

#[cfg(not(windows))]
fn local_time(at: SystemTime) -> String {
    let seconds = at.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    format!("{seconds} s since 1970")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn logs(dir: &Path) -> Vec<String> {
        let mut paths: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
        paths.sort();
        paths.iter().map(|path| std::fs::read_to_string(path).unwrap()).collect()
    }

    /// The crash that made these necessary: its place is in Rust's own code, so only the app's name and what was
    /// running say where it came from.
    #[inline(never)]
    fn clamp_with_crossed_limits(value: f64) -> f64 {
        value.clamp(std::hint::black_box(0.1), std::hint::black_box(0.0))
    }

    #[test]
    fn a_crash_says_what_broke_whose_it_was_and_what_was_running() {
        let dir = std::env::temp_dir().join(format!("canopy-crash-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        log_crashes_in("Canopy", dir.clone());
        for _ in 0..2 {
            let crash = std::thread::Builder::new().name("main".into()).spawn(|| {
                drawing("Folio", || ());
                drawing("StreamCuts", || clamp_with_crossed_limits(4.0))
            });
            assert!(crash.unwrap().join().is_err());
        }
        assert!(std::thread::spawn(|| panic!("something in the background")).join().is_err());
        let _ = std::panic::take_hook();

        let logs = logs(&dir);
        let crash = logs.iter().find(|log| log.contains("min > max")).expect("the crash was logged");
        for wanted in [
            "Canopy crashed on 20",
            ". It closed.",
            "App: StreamCuts\n",
            "Thread: main\n",
            "Built: 20",
            "min = 0.1, max = 0.0",
            "clamp_with_crossed_limits",
        ] {
            assert!(crash.contains(wanted), "{wanted:?} isn't in:\n{crash}");
        }
        assert_eq!(logs.iter().filter(|log| log.contains("min > max")).count(), 1, "the same crash is logged once");
        let background = logs.iter().find(|log| log.contains("something in the background")).expect("logged too");
        assert!(background.contains("It kept running.") && !background.contains("App:"), "{background}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_the_newest_logs_are_kept() {
        let dir = std::env::temp_dir().join(format!("canopy-crash-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes.md"), "not a log").unwrap();
        // Logs from the last days, the first the oldest.
        let now = SystemTime::now();
        for n in 0..KEEP + 4 {
            let path = dir.join(format!("{n}.txt"));
            std::fs::write(&path, format!("crash {n}")).unwrap();
            let day = std::time::Duration::from_secs(24 * 60 * 60);
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(now - day * (KEEP + 4 - n) as u32).unwrap();
        }
        write(&dir, "Canopy", "the newest");
        let kept = logs(&dir);
        assert_eq!(kept.len(), KEEP + 1, "{KEEP} logs, and what isn't one");
        let has = |text: &str| kept.iter().any(|log| log == text);
        assert!(has("the newest") && has("crash 5") && !has("crash 4") && has("not a log"), "{kept:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn times_are_written_to_sort_and_read() {
        let time = local_time(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_796_000_000));
        assert!(time.starts_with("2026-11-") && time.len() == 19, "{time}");
    }
}
