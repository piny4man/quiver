//! `install.sh` and `quiver update` against a fake release on disk.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

const VERSION: &str = env!("CARGO_PKG_VERSION");

struct Release {
    dir: TempDir,
}

impl Release {
    /// A home with an empty install folder and a release whose installer
    /// says it is `version`. The fake installer copies the real `quiver` and
    /// a fake `quiver-app` into `QUIVER_INSTALL_DIR`, as the real one does,
    /// and notes in `installer.log` that it ran.
    fn new(version: &str) -> Self {
        let release = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        for sub in ["bin", "data", "release"] {
            fs::create_dir_all(release.path(sub)).unwrap();
        }
        fs::write(
            release.path("release/quiver-installer.sh"),
            format!(
                "#!/bin/sh\nAPP_VERSION=\"{version}\"\n\
                 echo ran >> \"{log}\"\n\
                 cp \"{quiver}\" \"$QUIVER_INSTALL_DIR/quiver\"\n\
                 echo fake > \"$QUIVER_INSTALL_DIR/quiver-app\"\n",
                log = release.path("installer.log").display(),
                quiver = env!("CARGO_BIN_EXE_quiver"),
            ),
        )
        .unwrap();
        release
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    /// Puts this build of `quiver`, and a fake `quiver-app`, in the install
    /// folder, as an earlier install would have.
    fn preinstall(&self) {
        fs::copy(env!("CARGO_BIN_EXE_quiver"), self.path("bin/quiver")).unwrap();
        fs::write(self.path("bin/quiver-app"), "fake").unwrap();
    }

    fn installer_runs(&self) -> usize {
        fs::read_to_string(self.path("installer.log"))
            .map(|log| log.lines().count())
            .unwrap_or(0)
    }

    fn desktop_entry(&self) -> PathBuf {
        self.path("data/applications/dev.pinya.Quiver.desktop")
    }

    fn run(&self, program: &Path, args: &[&str], env: &[(&str, &Path)]) -> Output {
        Command::new(program)
            .args(args)
            .env_clear()
            .env("HOME", self.dir.path())
            .env("PATH", "/usr/bin:/bin")
            .env("XDG_DATA_HOME", self.path("data"))
            .env("QUIVER_DOWNLOAD_URL", file_url(&self.path("release")))
            .env("QUIVER_INSTALL_SCRIPT_URL", file_url(&install_script()))
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    fn install_sh(&self) -> Output {
        self.run(
            Path::new("sh"),
            &[install_script().to_str().unwrap()],
            &[("QUIVER_INSTALL_DIR", &self.path("bin"))],
        )
    }
}

fn install_script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../install.sh")
}

fn file_url(path: &Path) -> String {
    format!("file://{}", path.canonicalize().unwrap().display())
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn assert_launcher_entry_for_the_installed_app(release: &Release) {
    let entry = fs::read_to_string(release.desktop_entry()).unwrap_or_default();
    let exec = format!("Exec=\"{}\"", release.path("bin/quiver-app").display());
    assert!(
        entry.lines().any(|l| l == exec),
        "{exec} missing from:\n{entry}"
    );
}

#[test]
fn a_fresh_install_adds_quiver_to_the_launcher() {
    let release = Release::new(VERSION);

    let out = release.install_sh();

    assert!(out.status.success(), "{out:?}");
    assert!(
        stdout(&out).contains(&format!("Installing Quiver {VERSION}")),
        "{out:?}"
    );
    assert_eq!(release.installer_runs(), 1);
    assert_launcher_entry_for_the_installed_app(&release);
}

#[test]
fn installing_over_an_older_version_updates_it() {
    let release = Release::new("99.0.0");
    release.preinstall();

    let out = release.install_sh();

    assert!(out.status.success(), "{out:?}");
    assert!(
        stdout(&out).contains(&format!("Updating Quiver from {VERSION} to 99.0.0")),
        "{out:?}"
    );
    assert_eq!(release.installer_runs(), 1);
    assert_launcher_entry_for_the_installed_app(&release);
}

#[test]
fn installing_the_same_version_only_refreshes_the_launcher_entry() {
    let release = Release::new(VERSION);
    release.preinstall();

    let out = release.install_sh();

    assert!(out.status.success(), "{out:?}");
    assert!(
        stdout(&out).contains(&format!("Quiver {VERSION} is already the latest version")),
        "{out:?}"
    );
    assert_eq!(release.installer_runs(), 0);
    assert_launcher_entry_for_the_installed_app(&release);
}

#[test]
fn a_missing_release_fails_without_touching_the_install() {
    let release = Release::new(VERSION);
    fs::remove_file(release.path("release/quiver-installer.sh")).unwrap();

    let out = release.install_sh();

    assert!(!out.status.success(), "{out:?}");
    assert!(!release.path("bin/quiver").exists());
    assert!(!release.desktop_entry().exists());
}

#[test]
fn quiver_update_runs_the_install_script_for_its_own_folder() {
    let release = Release::new("99.0.0");
    release.preinstall();

    // No QUIVER_INSTALL_DIR: `quiver update` passes its own folder.
    let out = release.run(&release.path("bin/quiver"), &["update"], &[]);

    assert!(out.status.success(), "{out:?}");
    assert!(
        stdout(&out).contains(&format!("Updating Quiver from {VERSION} to 99.0.0")),
        "{out:?}"
    );
    assert_eq!(release.installer_runs(), 1);
    assert_launcher_entry_for_the_installed_app(&release);
}
