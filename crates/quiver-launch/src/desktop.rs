//! Freedesktop lookups: `mimeapps.list` defaults and `.desktop` `Exec` lines.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::env::Environment;

const HTTPS_HANDLER: &str = "x-scheme-handler/https";

/// Desktop ids registered as the `https` handler, highest precedence first.
/// Only ids with an installed desktop file are returned. Falls back to
/// `xdg-settings get default-web-browser` when no `mimeapps.list` names one.
pub(crate) fn default_handlers(env: &Environment) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for list in mimeapps_lists(env) {
        let Ok(text) = std::fs::read_to_string(&list) else {
            continue;
        };
        let value = ini_value(&text, "Default Applications", HTTPS_HANDLER).unwrap_or_default();
        for id in value.split(';').map(str::trim).filter(|id| !id.is_empty()) {
            if !ids.iter().any(|seen| seen == id) {
                ids.push(id.to_owned());
            }
        }
    }
    ids.retain(|id| find_desktop_file(env, id).is_some());
    if ids.is_empty()
        && let Some(id) = xdg_settings_default(env)
        && find_desktop_file(env, &id).is_some()
    {
        ids.push(id);
    }
    ids
}

/// `mimeapps.list` files in Freedesktop lookup order: in each directory,
/// `<desktop>-mimeapps.list` for each `$XDG_CURRENT_DESKTOP` entry, then
/// `mimeapps.list`.
fn mimeapps_lists(env: &Environment) -> impl Iterator<Item = PathBuf> + '_ {
    std::iter::once(env.config_home.clone())
        .chain(env.config_dirs.iter().cloned())
        .chain(env.application_dirs())
        .flat_map(move |dir| {
            env.desktops
                .iter()
                .map(|desktop| format!("{desktop}-mimeapps.list"))
                .chain(std::iter::once("mimeapps.list".to_owned()))
                .map(move |name| dir.join(name))
                .collect::<Vec<_>>()
        })
}

fn xdg_settings_default(env: &Environment) -> Option<String> {
    let program = env.find_program("xdg-settings")?;
    let output = Command::new(program)
        .args(["get", "default-web-browser"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let id = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (output.status.success() && !id.is_empty()).then_some(id)
}

/// Finds `<id>` in the `applications/` directories.
pub(crate) fn find_desktop_file(env: &Environment, id: &str) -> Option<PathBuf> {
    if id.contains('/') {
        return None;
    }
    env.application_dirs()
        .map(|dir| dir.join(id))
        .find(|path| path.is_file())
}

/// The `Exec` command of a desktop file, split into arguments, with field
/// codes (`%u`, `%U`, …) and Flatpak `@@` markers removed.
pub(crate) fn exec_command(path: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(path).ok()?;
    let command = split_exec(&ini_value(&text, "Desktop Entry", "Exec")?);
    (!command.is_empty()).then_some(command)
}

/// The value of `key` in `[section]`, first occurrence.
fn ini_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut in_section = false;
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_section = name == section;
        } else if in_section
            && let Some((k, v)) = line.split_once('=')
            && k.trim() == key
        {
            return Some(v.trim().to_owned());
        }
    }
    None
}

/// Splits an `Exec` value per the Desktop Entry spec quoting rules.
pub(crate) fn split_exec(exec: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut quoted = false;
    let mut chars = exec.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            '\\' if quoted => {
                if let Some(next) = chars.next_if(|n| matches!(n, '"' | '`' | '$' | '\\')) {
                    current.push(next);
                } else {
                    current.push(c);
                }
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    args.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            _ => {
                current.push(c);
                started = true;
            }
        }
    }
    if started {
        args.push(current);
    }

    args.into_iter()
        .filter(|arg| !is_field_code(arg) && !arg.starts_with("@@"))
        .map(|arg| arg.replace("%%", "%"))
        .collect()
}

fn is_field_code(arg: &str) -> bool {
    let mut chars = arg.chars();
    chars.next() == Some('%') && chars.next().is_some_and(|c| c != '%') && chars.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_exec_drops_field_codes_and_keeps_flags() {
        assert_eq!(
            split_exec("brave --ozone-platform=wayland %U"),
            ["brave", "--ozone-platform=wayland"]
        );
    }

    #[test]
    fn split_exec_honours_quotes_and_escapes() {
        assert_eq!(
            split_exec(r#""/opt/my browser/bin" --name="a b" "say \"hi\"" 100%% %u"#),
            ["/opt/my browser/bin", "--name=a b", r#"say "hi""#, "100%"]
        );
    }

    #[test]
    fn split_exec_drops_flatpak_file_forwarding_markers() {
        assert_eq!(
            split_exec(
                "/usr/bin/flatpak run --branch=stable --command=brave --file-forwarding com.brave.Browser @@u %U @@"
            ),
            [
                "/usr/bin/flatpak",
                "run",
                "--branch=stable",
                "--command=brave",
                "--file-forwarding",
                "com.brave.Browser",
            ]
        );
    }
}
