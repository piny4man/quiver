//! `quiver` command line: list, open and add tab sets.

use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use quiver_core::{BrowserKind, NewTabSet, Store, TabEntry, TabSet};
use quiver_launch::Environment;
use url::Url;

#[derive(Parser)]
#[command(name = "quiver", version, about = "Open sets of tabs in your browser")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// List tab sets.
    List {
        /// Print only the names, one per line (for pickers such as rofi).
        #[arg(long)]
        names: bool,
    },
    /// Open every tab of a set in one new browser window.
    Open {
        /// Set name (case-insensitive).
        name: String,
        /// Use this browser instead of the set's or the system default.
        #[arg(long, value_enum)]
        browser: Option<Browser>,
    },
    /// Add URLs to a set, creating it if needed. Without URLs, reads a
    /// pasted list from stdin (whitespace-separated, `#` starts a comment).
    Add {
        /// Set name (case-insensitive when the set exists).
        name: String,
        /// URLs to append; `https://` is assumed when the scheme is missing.
        urls: Vec<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Browser {
    Brave,
    Zen,
    Firefox,
}

impl From<Browser> for BrowserKind {
    fn from(browser: Browser) -> Self {
        match browser {
            Browser::Brave => Self::Brave,
            Browser::Zen => Self::Zen,
            Browser::Firefox => Self::Firefox,
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli.command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("quiver: {message}");
            ExitCode::FAILURE
        }
    }
}

type Result<T> = std::result::Result<T, String>;

fn run(command: Commands) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let store = open_store().await?;
        match command {
            Commands::List { names } => list(&store, names).await,
            Commands::Open { name, browser } => open(&store, &name, browser).await,
            Commands::Add { name, urls } => add(&store, &name, urls).await,
        }
    })
}

async fn list(store: &Store, names_only: bool) -> Result<()> {
    let sets = store.list().await.map_err(|e| e.to_string())?;
    if names_only {
        for set in &sets {
            println!("{}", set.name);
        }
        return Ok(());
    }
    let width = sets
        .iter()
        .map(|s| s.name.chars().count())
        .max()
        .unwrap_or(0);
    for set in &sets {
        let count = set.tabs.len();
        let tabs = format!("{count} {}", if count == 1 { "tab" } else { "tabs" });
        let browser = set
            .target
            .browser
            .as_ref()
            .map_or_else(|| "default".to_owned(), ToString::to_string);
        println!("{:<width$}  {tabs:>8}  {browser}", set.name);
    }
    Ok(())
}

async fn open(store: &Store, name: &str, browser: Option<Browser>) -> Result<()> {
    let mut set = find(store, name)
        .await?
        .ok_or_else(|| format!("no tab set named {name:?}"))?;
    if let Some(browser) = browser.map(BrowserKind::from) {
        // A pinned profile belongs to the pinned browser; drop it on a switch.
        if set.target.browser.as_ref() != Some(&browser) {
            set.target.profile = None;
        }
        set.target.browser = Some(browser);
    }
    let used = quiver_launch::launch(&Environment::from_env(), &set).map_err(|e| e.to_string())?;
    println!(
        "opened {:?} ({} tabs) in {}",
        set.name,
        set.tabs.len(),
        used.kind
    );
    Ok(())
}

async fn add(store: &Store, name: &str, args: Vec<String>) -> Result<()> {
    let raw = if args.is_empty() {
        read_pasted_list()?
    } else {
        args
    };
    let urls = raw
        .iter()
        .map(|token| parse_url(token))
        .collect::<Result<Vec<_>>>()?;
    if urls.is_empty() {
        return Err("no URLs given".into());
    }
    let tabs = urls.into_iter().map(TabEntry::new);

    let saved = match find(store, name).await? {
        Some(mut set) => {
            set.tabs.extend(tabs);
            store.update(&set).await
        }
        None => {
            store
                .create(NewTabSet {
                    name: name.to_owned(),
                    tabs: tabs.collect(),
                    ..Default::default()
                })
                .await
        }
    }
    .map_err(|e| e.to_string())?;
    println!("{:?} now has {} tabs", saved.name, saved.tabs.len());
    Ok(())
}

/// Whitespace-separated tokens from stdin; `#` comments out the rest of a line.
fn read_pasted_list() -> Result<Vec<String>> {
    let mut stdin = std::io::stdin();
    if stdin.is_terminal() {
        eprintln!("Paste URLs, then press Ctrl-D:");
    }
    let mut text = String::new();
    stdin
        .read_to_string(&mut text)
        .map_err(|e| format!("reading stdin: {e}"))?;
    Ok(text
        .lines()
        .map(|line| line.split('#').next().unwrap_or_default())
        .flat_map(str::split_whitespace)
        .map(str::to_owned)
        .collect())
}

/// Parses a URL, assuming `https://` when the scheme is missing.
fn parse_url(token: &str) -> Result<Url> {
    let candidate = if token.contains("://") {
        token.to_owned()
    } else {
        format!("https://{token}")
    };
    Url::parse(&candidate).map_err(|e| format!("invalid URL {token:?}: {e}"))
}

async fn find(store: &Store, name: &str) -> Result<Option<TabSet>> {
    let wanted = name.to_lowercase();
    let sets = store.list().await.map_err(|e| e.to_string())?;
    Ok(sets
        .into_iter()
        .find(|set| set.name.to_lowercase() == wanted))
}

async fn open_store() -> Result<Store> {
    let path = database_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    Store::open(&path)
        .await
        .map_err(|e| format!("{}: {e}", path.display()))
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
