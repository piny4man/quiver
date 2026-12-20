//! Spawns a [`Plan`].

use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use quiver_core::BrowserKind;

use crate::env::{Environment, WindowWait};
use crate::plan::{Plan, Step};
use crate::{Error, Result};

const REMOTE_CALL_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) fn execute(env: &Environment, plan: &Plan) -> Result<()> {
    // Resolve every program first, so a missing one fails before anything opens.
    let mut resolved = Vec::with_capacity(plan.steps.len());
    for step in &plan.steps {
        resolved.push(match step {
            Step::Run(argv) => {
                let (program, args) = argv
                    .split_first()
                    .ok_or_else(|| Error::ProgramNotFound(String::new()))?;
                let path = env
                    .find_program(program)
                    .ok_or_else(|| Error::ProgramNotFound(program.clone()))?;
                Some((path, program, args))
            }
            Step::WaitForNewWindow => None,
        });
    }

    let total = resolved.iter().filter(|step| step.is_some()).count();
    let before = clients(env);
    // The window that receives the later calls, when Hyprland can tell.
    let mut target: Option<String> = None;
    let mut opened = 0;
    // The first call may start the browser itself, which keeps running.
    // After the window wait the browser is up, so each later call only hands
    // its URL to it and exits; waiting for that keeps the tabs in order.
    let mut sequential = false;
    for step in resolved {
        match step {
            Some((path, program, args)) => {
                // A `--new-tab` goes to the focused window: stop if that is
                // no longer the new one.
                if let Some(target) = &target
                    && active_window(env).as_deref() != Some(target.as_str())
                {
                    return Err(Error::IncompleteLaunch { opened, total });
                }
                let child = spawn_detached(&path, program, args)?;
                opened += 1;
                if sequential {
                    wait_for_exit(child);
                } else {
                    reap_in_background(child);
                }
            }
            None => {
                target = wait_for_new_window(env, before.as_deref())
                    .ok_or(Error::IncompleteLaunch { opened, total })?;
                sequential = true;
            }
        }
    }
    Ok(())
}

/// Waits up to [`REMOTE_CALL_TIMEOUT`] for a remote call to exit.
fn wait_for_exit(mut child: Child) {
    let deadline = Instant::now() + REMOTE_CALL_TIMEOUT;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            _ => return,
        }
    }
    reap_in_background(child);
}

/// Reaps the child on a background thread so it never lingers as a zombie.
fn reap_in_background(mut child: Child) {
    std::thread::spawn(move || child.wait());
}

/// Starts the program in its own process group with no stdio.
fn spawn_detached(path: &std::path::Path, program: &str, args: &[String]) -> Result<Child> {
    Command::new(path)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|source| Error::Spawn {
            program: program.to_owned(),
            source,
        })
}

/// Waits for the window the first call opened. With Hyprland, that is a
/// client that did not exist before the launch and has focus; returns its
/// address, or `None` when none shows up in time. A fixed wait cannot check,
/// so it returns `Some(None)`.
fn wait_for_new_window(env: &Environment, before: Option<&[String]>) -> Option<Option<String>> {
    match env.window_wait {
        WindowWait::Fixed(delay) => {
            std::thread::sleep(delay);
            Some(None)
        }
        WindowWait::Hyprland { timeout } => {
            // Without the earlier client list, no window can be shown to be new.
            let before = before?;
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(100));
                let Some(active) = active_window(env) else {
                    continue;
                };
                let is_new = !before.contains(&active)
                    && clients(env).is_some_and(|now| now.contains(&active));
                if is_new {
                    // Give the new window a moment to accept remote commands.
                    std::thread::sleep(Duration::from_millis(300));
                    return Some(Some(active));
                }
            }
            None
        }
    }
}

/// Whether Hyprland shows a window of `kind`. Without Hyprland waits it
/// cannot tell, and says no.
pub(crate) fn has_window(env: &Environment, kind: &BrowserKind) -> bool {
    let Some(json) = hyprctl(env, "clients") else {
        return false;
    };
    json.as_array().into_iter().flatten().any(|client| {
        let class = client["class"].as_str().unwrap_or_default();
        match kind {
            // Flatpak Zen reports its app id; older releases `zen-beta` etc.
            BrowserKind::Zen => class.starts_with("zen") || class == "app.zen_browser.zen",
            _ => false,
        }
    })
}

/// Addresses of all windows from `hyprctl clients`, when Hyprland waits are on.
fn clients(env: &Environment) -> Option<Vec<String>> {
    let json = hyprctl(env, "clients")?;
    Some(
        json.as_array()?
            .iter()
            .filter_map(|client| client["address"].as_str().map(str::to_owned))
            .collect(),
    )
}

/// The focused window's address from `hyprctl`, when Hyprland waits are on.
fn active_window(env: &Environment) -> Option<String> {
    hyprctl(env, "activewindow")?["address"]
        .as_str()
        .map(str::to_owned)
}

/// `hyprctl <command> -j` as JSON, when Hyprland waits are on.
fn hyprctl(env: &Environment, command: &str) -> Option<serde_json::Value> {
    if !matches!(env.window_wait, WindowWait::Hyprland { .. }) {
        return None;
    }
    let output = Command::new(env.find_program("hyprctl")?)
        .args([command, "-j"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    serde_json::from_slice(&output.stdout).ok()
}
