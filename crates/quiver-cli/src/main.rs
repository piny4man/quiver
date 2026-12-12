//! `quiver` command line. Only `open` for now; the full CLI (clap, `list`,
//! `add`, `--browser`) arrives in NUKE-257.

use std::path::PathBuf;
use std::process::ExitCode;

use quiver_core::{Store, TabSet};
use quiver_launch::Environment;

const USAGE: &str = "usage: quiver open <name>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => {
            println!("quiver {}\n{USAGE}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        ["open", name] => match open(name) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("quiver: {message}");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn open(name: &str) -> Result<(), String> {
    let set = find_set(name)?;
    let browser =
        quiver_launch::launch(&Environment::from_env(), &set).map_err(|e| e.to_string())?;
    println!(
        "opened {:?} ({} tabs) in {}",
        set.name,
        set.tabs.len(),
        browser.kind
    );
    Ok(())
}

fn find_set(name: &str) -> Result<TabSet, String> {
    let path = database_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let sets = runtime
        .block_on(async { Store::open(&path).await?.list().await })
        .map_err(|e| e.to_string())?;
    let wanted = name.to_lowercase();
    sets.into_iter()
        .find(|set| set.name.to_lowercase() == wanted)
        .ok_or_else(|| format!("no tab set named {name:?}"))
}

/// `$XDG_DATA_HOME/quiver/quiver.db`.
fn database_path() -> PathBuf {
    let var = |key| {
        std::env::var_os(key)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    var("XDG_DATA_HOME")
        .or_else(|| var("HOME").map(|home| home.join(".local/share")))
        .unwrap_or_else(|| PathBuf::from(".local/share"))
        .join("quiver/quiver.db")
}
