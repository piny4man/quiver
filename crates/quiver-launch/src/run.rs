//! Spawns a [`Plan`].

use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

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

    let before = active_window(env);
    // The first call may start the browser itself, which keeps running.
    // After the window wait the browser is up, so each later call only hands
    // its URL to it and exits; waiting for that keeps the tabs in order.
    let mut sequential = false;
    for step in resolved {
        match step {
            Some((path, program, args)) => {
                let child = spawn_detached(&path, program, args)?;
                if sequential {
                    wait_for_exit(child);
                } else {
                    reap_in_background(child);
                }
            }
            None => {
                wait_for_new_window(env, before.as_deref());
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

fn wait_for_new_window(env: &Environment, before: Option<&str>) {
    match env.window_wait {
        WindowWait::Fixed(delay) => std::thread::sleep(delay),
        WindowWait::Hyprland { timeout } => {
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(100));
                let now = active_window(env);
                if now.is_some() && now.as_deref() != before {
                    // Give the new window a moment to accept remote commands.
                    std::thread::sleep(Duration::from_millis(300));
                    return;
                }
            }
        }
    }
}

/// The focused window's address from `hyprctl`, when Hyprland waits are on.
fn active_window(env: &Environment) -> Option<String> {
    if !matches!(env.window_wait, WindowWait::Hyprland { .. }) {
        return None;
    }
    let output = Command::new(env.find_program("hyprctl")?)
        .args(["activewindow", "-j"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    json["address"].as_str().map(str::to_owned)
}
