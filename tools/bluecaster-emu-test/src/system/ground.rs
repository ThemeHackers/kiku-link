//! BlueCaster and its helper in a folder of their own, run as a user without
//! rights.

use std::fmt::Write;
use std::os::unix::fs::{PermissionsExt, chown};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use regex::Regex;

use super::Helper;
use crate::process::{Command, Running, wait_for};
use crate::stage::{Outcome, Stage};
use crate::{os, read_text, regex};

static COLORS: LazyLock<Regex> = LazyLock::new(|| regex(r"\x1b\[[0-9;]*m"));

/// The user "nobody"
pub const NOBODY: u32 = 65534;

pub struct Ground<'a> {
    pub stage: &'a Stage<'a>,
    folder: PathBuf,
    core: PathBuf,
    /// The core's user may write here
    pub user: PathBuf,
    /// The log of the core that was started last
    log: PathBuf,
    pub outcome: Outcome,
}

fn copy(program: &Path, folder: &Path) -> Result<PathBuf, String> {
    let to = folder.join(program.file_name().unwrap_or_default());
    std::fs::copy(program, &to).map_err(|e| format!("{}: {e}", program.display()))?;
    Ok(to)
}

impl<'a> Ground<'a> {
    pub fn new(stage: &'a Stage<'a>, helper: Helper) -> Result<Ground<'a>, String> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let name = format!("bluecaster-test-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
        let folder = std::env::temp_dir().join(name);
        let failed = |e: std::io::Error| format!("{}: {e}", folder.display());
        let user = folder.join("user");
        std::fs::create_dir_all(&user).map_err(failed)?;
        // The core's user must reach it
        std::fs::set_permissions(&folder, PermissionsExt::from_mode(0o755)).map_err(failed)?;
        std::fs::set_permissions(&user, PermissionsExt::from_mode(0o700)).map_err(failed)?;
        chown(&user, Some(NOBODY), Some(NOBODY)).map_err(failed)?;
        let ground = Ground {
            stage,
            core: folder.join(stage.options.bluecaster.file_name().unwrap_or_default()),
            log: user.join("bluecaster.log"),
            user,
            folder,
            outcome: Outcome::default(),
        };
        copy(&stage.options.bluecaster, &ground.folder)?;
        if helper != Helper::None {
            let program = copy(&stage.options.hci_open, &ground.folder)?;
            if let Helper::With(capabilities) = helper {
                let status = Command::new("setcap").args([capabilities]).args([program]).status()?;
                if !status.success() {
                    return Err("setcap failed".into());
                }
            }
        }
        Ok(ground)
    }

    /// The core with these arguments, as the user without rights
    pub fn command(&self, args: &[String]) -> Command {
        Command::new(&self.core)
            .args(args)
            .only_env()
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C.UTF-8")
            .env("HOME", &self.user)
            .env("XDG_RUNTIME_DIR", &self.user)
            .env("BLUECASTER_CONFIG_DIR", self.user.join("config"))
            .folder(&self.user)
            .user(NOBODY)
    }

    /// The core that keeps running asks GitHub for a newer release when it
    /// starts. A test's does not.
    pub fn no_update_check(&self) -> Result<(), String> {
        let folder = self.user.join("config");
        let file = folder.join("settings.json");
        if file.exists() {
            return Ok(());
        }
        let failed = |e: std::io::Error| format!("{}: {e}", folder.display());
        std::fs::create_dir_all(&folder).map_err(failed)?;
        std::fs::write(&file, r#"{"check_updates_on_startup": false}"#).map_err(failed)?;
        for path in [&folder, &file] {
            std::os::unix::fs::chown(path, Some(NOBODY), Some(NOBODY)).map_err(failed)?;
        }
        Ok(())
    }

    /// Where that core has its socket
    pub fn socket(&self, instance: &str) -> PathBuf {
        os::socket(instance, &self.user, &self.user.join("config"))
    }

    /// Starts the core; its output is `<name>.log`
    pub fn start(&mut self, name: &str, command: &Command) -> Result<Running, String> {
        self.log = self.user.join(format!("{name}.log"));
        self.stage.programs.start(command, &self.log)
    }

    /// What the core says, for a core that logs to files: `text`
    pub fn set_log(&mut self, name: &str, text: &str) -> Result<(), String> {
        self.log = self.user.join(format!("{name}.log"));
        std::fs::write(&self.log, text).map_err(|e| format!("{name}.log: {e}"))
    }

    /// Without the colors of its lines
    pub fn log(&self) -> String {
        COLORS.replace_all(&read_text(&self.log), "").into_owned()
    }

    pub fn check(&mut self, ok: bool, failure: impl FnOnce() -> String) -> bool {
        if !ok {
            self.outcome.failures.push(failure());
        }
        ok
    }

    pub fn note(&mut self, text: &str) {
        let between = if self.outcome.detail.is_empty() { "" } else { "\n          " };
        let _ = write!(self.outcome.detail, "{between}{text}");
    }

    /// Whether this comes true before the time is over and before the core
    /// ends
    pub fn until(
        &mut self,
        core: &mut Running,
        limit: u64,
        what: &str,
        mut true_now: impl FnMut(&Ground) -> bool,
    ) -> bool {
        let came =
            wait_for(
                Duration::from_secs(limit),
                || {
                    if true_now(self) { Some(true) } else { core.ended().map(|_| false) }
                },
            );
        self.check(came == Some(true), || format!("{what}: not within {limit} s"))
    }

    /// The core's files, and what it says, to the case's folder
    pub fn keep_files(&self) {
        for entry in std::fs::read_dir(&self.user).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "pklg" || e == "log" || e == "jsonl") {
                let _ = std::fs::copy(&path, self.stage.out.join(entry.file_name()));
            }
        }
    }
}

impl Drop for Ground<'_> {
    fn drop(&mut self) {
        self.keep_files();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
