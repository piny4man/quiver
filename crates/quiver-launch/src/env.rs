//! Process environment the launcher reads. Injectable so tests can point it
//! at a temporary home with fake browsers.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// How to wait for the first Zen or Firefox window before adding the other
/// tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowWait {
    /// Sleep for a fixed time.
    Fixed(Duration),
    /// Poll `hyprctl` until a window that did not exist before the launch
    /// has focus, up to the timeout. If none does, or focus leaves it before
    /// the last tab, the launch stops with [`crate::Error::IncompleteLaunch`]
    /// and the remaining URLs are not sent.
    Hyprland { timeout: Duration },
}

#[derive(Debug, Clone)]
pub struct Environment {
    pub home: PathBuf,
    /// `$XDG_CONFIG_HOME`.
    pub config_home: PathBuf,
    /// `$XDG_CONFIG_DIRS`.
    pub config_dirs: Vec<PathBuf>,
    /// `$XDG_DATA_HOME`.
    pub data_home: PathBuf,
    /// `$XDG_DATA_DIRS`.
    pub data_dirs: Vec<PathBuf>,
    /// `$PATH`, used to find bare program names.
    pub path: Vec<PathBuf>,
    /// `$XDG_CURRENT_DESKTOP`, lowercased, for `<desktop>-mimeapps.list`.
    pub desktops: Vec<String>,
    pub window_wait: WindowWait,
}

impl Environment {
    /// Reads the real process environment, with XDG Base Directory defaults.
    pub fn from_env() -> Self {
        let var = |key: &str| std::env::var_os(key).filter(|v| !v.is_empty());
        let home = var("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into());
        let list = |key: &str, default: &str| -> Vec<PathBuf> {
            let raw = var(key).unwrap_or_else(|| default.into());
            std::env::split_paths(&raw)
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        };
        let hyprland = var("HYPRLAND_INSTANCE_SIGNATURE").is_some()
            && find_program(&list("PATH", ""), "hyprctl").is_some();

        Self {
            config_home: var("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config")),
            config_dirs: list("XDG_CONFIG_DIRS", "/etc/xdg"),
            data_home: var("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local/share")),
            data_dirs: list("XDG_DATA_DIRS", "/usr/local/share:/usr/share"),
            path: list("PATH", "/usr/local/bin:/usr/bin:/bin"),
            desktops: var("XDG_CURRENT_DESKTOP")
                .map(|v| {
                    v.to_string_lossy()
                        .split(':')
                        .filter(|d| !d.is_empty())
                        .map(str::to_lowercase)
                        .collect()
                })
                .unwrap_or_default(),
            window_wait: if hyprland {
                WindowWait::Hyprland {
                    timeout: Duration::from_secs(8),
                }
            } else {
                WindowWait::Fixed(Duration::from_millis(1500))
            },
            home,
        }
    }

    /// Resolves `program` to an executable: as given when it contains a `/`,
    /// else the first match on [`Self::path`].
    pub fn find_program(&self, program: &str) -> Option<PathBuf> {
        find_program(&self.path, program)
    }

    /// `applications/` directories in lookup order: data home, then data dirs.
    pub(crate) fn application_dirs(&self) -> impl Iterator<Item = PathBuf> + '_ {
        std::iter::once(&self.data_home)
            .chain(&self.data_dirs)
            .map(|dir| dir.join("applications"))
    }
}

fn find_program(path: &[PathBuf], program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        let candidate = Path::new(program);
        return is_executable(candidate).then(|| candidate.to_path_buf());
    }
    path.iter()
        .map(|dir| dir.join(program))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}
