//! Plugins: programs in `~/.kyde/plugins/<name>/` that Kyde keeps running while it's open.
//!
//! Each folder's executable `run` starts with Kyde, in its folder, with `KYDE_BIN` (this
//! binary) in its environment to hand Kyde work with — `"$KYDE_BIN" pr review <url>` (see
//! `pr_cli`). What it prints goes to `run.log` beside it. One that stops is started again a
//! minute later, and all of them are stopped when Kyde quits. A plugin should also exit by
//! itself once its parent process is gone, in case Kyde couldn't stop it (a crash).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Where plugins live: `~/.kyde/plugins`, beside the agents' folder (so a throwaway
/// `$KYDE_AGENTS_DIR` moves it too).
pub(crate) fn plugins_dir() -> PathBuf {
    kyde_config::agents::agents_dir().with_file_name("plugins")
}

/// How long a plugin that stopped waits before it's started again, in seconds.
const RESTART_AFTER_SECS: u32 = 60;

/// A plugin's log is started afresh once it's grown past this.
const LOG_MAX: u64 = 1 << 20;

/// The plugins Kyde started, for [`Plugins::stop`] at quit.
#[derive(Clone, Default)]
pub(crate) struct Plugins {
    /// Each running plugin's process (and process group).
    running: Arc<Mutex<Vec<(PathBuf, u32)>>>,
    quitting: Arc<AtomicBool>,
}

impl Plugins {
    /// Start every plugin in [`plugins_dir`] — each kept running by a thread of its own.
    pub(crate) fn start() -> Self {
        let plugins = Self::default();
        let Ok(entries) = std::fs::read_dir(plugins_dir()) else {
            return plugins;
        };
        for dir in entries.flatten().map(|e| e.path()) {
            if !is_executable(&dir.join("run")) {
                continue;
            }
            let name = dir.file_name().map(|n| n.to_string_lossy().into_owned());
            let keeper = plugins.clone();
            let _ = std::thread::Builder::new()
                .name(format!("kyde-plugin-{}", name.unwrap_or_default()))
                .spawn(move || keeper.keep_running(&dir));
        }
        plugins
    }

    fn running(&self) -> MutexGuard<'_, Vec<(PathBuf, u32)>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Run plugin `dir` until Kyde quits: started again [`RESTART_AFTER_SECS`] after each stop.
    fn keep_running(&self, dir: &Path) {
        use std::os::unix::process::CommandExt;
        let exe = std::env::current_exe().unwrap_or_default();
        let log_path = dir.join("run.log");
        while !self.quitting.load(Ordering::Relaxed) {
            if std::fs::metadata(&log_path).is_ok_and(|m| m.len() > LOG_MAX) {
                let _ = std::fs::remove_file(&log_path);
            }
            let log = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log_path);
            let mut cmd = std::process::Command::new(dir.join("run"));
            cmd.current_dir(dir)
                .env("KYDE_BIN", &exe)
                .env("KYDE_PLUGIN_DIR", dir)
                .stdin(std::process::Stdio::null())
                // Its own group, so stopping it stops what it started too.
                .process_group(0);
            if let Ok((out, err)) = log.and_then(|l| Ok((l.try_clone()?, l))) {
                cmd.stdout(out).stderr(err);
            }
            match cmd.spawn() {
                Ok(mut child) => {
                    self.running().push((dir.to_path_buf(), child.id()));
                    let _ = child.wait();
                    self.running().retain(|(d, _)| d != dir);
                }
                Err(e) => note(&log_path, &format!("couldn't start run: {e}")),
            }
            for _ in 0..RESTART_AFTER_SECS {
                if self.quitting.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            note(&log_path, "run stopped — started again");
        }
    }

    /// Stop every plugin (at quit): a TERM to each one's process group.
    pub(crate) fn stop(&self) {
        self.quitting.store(true, Ordering::Relaxed);
        for &(_, pid) in self.running().iter() {
            // Never 0: `kill(0, …)` would signal Kyde's own group.
            if let Some(group) = i32::try_from(pid).ok().filter(|&p| p > 0) {
                // SAFETY: `kill` takes plain integers and touches no memory; a group that's
                // already gone just makes it fail.
                unsafe {
                    libc::kill(-group, libc::SIGTERM);
                }
            }
        }
    }
}

/// Whether `path` is a file its owner may run.
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o100 != 0)
}

/// Add a line of Kyde's own to a plugin's log.
fn note(log: &Path, what: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
    {
        let _ = writeln!(f, "kyde: {what}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plugin starts with `KYDE_BIN` set and its output in `run.log`, and `stop` ends it —
    /// what it started too (its process group), not Kyde.
    #[test]
    fn a_plugin_runs_logs_and_stops() {
        crate::gpui_smoke_tests::isolate_history();
        let dir = plugins_dir().join("echo");
        std::fs::create_dir_all(&dir).unwrap();
        let run = dir.join("run");
        std::fs::write(
            &run,
            "#!/bin/sh\necho \"bin=$KYDE_BIN\"\nsleep 30 &\nwait\n",
        )
        .unwrap();
        std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let plugins = Plugins::start();
        let log = dir.join("run.log");
        let started = std::time::Instant::now();
        while !std::fs::read_to_string(&log).is_ok_and(|l| l.contains("bin=/")) {
            assert!(started.elapsed() < Duration::from_secs(5), "it never ran");
            std::thread::sleep(Duration::from_millis(20));
        }
        while plugins.running().is_empty() {
            std::thread::sleep(Duration::from_millis(20));
        }
        plugins.stop();
        while !plugins.running().is_empty() {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "it was never stopped"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
