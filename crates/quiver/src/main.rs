//! `quiver` command line: list, open, add and capture tab sets.

use std::io::{BufRead, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::str::FromStr;
use std::time::Duration;

use clap::{Args, Parser, Subcommand, ValueEnum};
use quiver_app::desktop;
use quiver_core::{BrowserKind, Keep, LaunchTarget, NewTabSet, Peer, Store, TabEntry, TabSet};
use quiver_launch::Environment;
use quiver_sync::{
    EndpointId, EndpointKey, INVITE_TTL, KeyringTokens, PairTicket, SyncConfig, SyncService,
};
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
    /// Save the tabs of an open browser window as a new set. Reads the
    /// browser's session file; Firefox, Zen and Brave are supported.
    Capture {
        /// Name for the new set.
        name: String,
        /// Read this browser instead of the system default. The set is
        /// pinned to it.
        #[arg(long, value_enum)]
        browser: Option<Browser>,
        /// Read this Firefox/Zen profile instead of the one used last. The
        /// set is pinned to it.
        #[arg(long)]
        profile: Option<String>,
        /// Window number from the list printed when several are open.
        #[arg(long)]
        window: Option<usize>,
    },
    /// Pair this device with another one. Without a ticket, print a ticket
    /// for the other device and wait for it; with one, join that device.
    /// Close the app first: both would use the same device id.
    Pair {
        /// A ticket from the other device (QUIVER-...).
        ticket: Option<String>,
    },
    /// List sets that two devices changed differently while apart. Until
    /// one is settled, this device shows its own version.
    Conflicts {
        #[command(subcommand)]
        command: Option<ConflictCommands>,
    },
    /// Devices to sync with, by hand.
    #[command(hide = true, subcommand)]
    Peer(PeerCommands),
    /// Add Quiver to the app launcher, or take it out. The app adds itself
    /// when it starts.
    #[command(subcommand)]
    Desktop(DesktopCommands),
    /// Update Quiver to the latest release and refresh the launcher entry.
    /// Runs the install script, so it needs curl or wget.
    Update,
    /// Remove `quiver`, `quiver-app` and the launcher entry. The saved sets
    /// stay unless `--purge` is given.
    Uninstall {
        /// Also delete the saved sets and sync settings, and the relay token
        /// and device key in the keyring.
        #[arg(long)]
        purge: bool,
    },
}

#[derive(Subcommand)]
enum ConflictCommands {
    /// Settle every conflict of a set, on every device it syncs with.
    Resolve {
        /// The set's id from `quiver conflicts`, or the start of it.
        id: String,
        #[command(flatten)]
        keep: KeepChoice,
    },
}

#[derive(Args)]
#[group(required = true, multiple = false)]
struct KeepChoice {
    /// Keep this device's version.
    #[arg(long)]
    mine: bool,
    /// Keep the other device's version. Brings back a set deleted here.
    #[arg(long)]
    theirs: bool,
    /// Keep this device's version and save the other as a new set.
    #[arg(long)]
    both: bool,
}

impl From<KeepChoice> for Keep {
    fn from(choice: KeepChoice) -> Self {
        if choice.mine {
            Self::Mine
        } else if choice.theirs {
            Self::Theirs
        } else {
            Self::Both
        }
    }
}

#[derive(Subcommand)]
enum DesktopCommands {
    /// Add the launcher entry and icons for the `quiver-app` next to `quiver`.
    Install,
    /// Remove the launcher entry and icons.
    Remove,
}

#[derive(Subcommand)]
enum PeerCommands {
    /// Print this device's id, for `quiver peer add` on the other device.
    Id,
    /// List the devices this one syncs with.
    List,
    /// Sync with a device. Both devices must add each other.
    Add {
        endpoint_id: String,
        #[arg(long)]
        name: Option<String>,
        /// The relay the device uses, when it is not our own.
        #[arg(long)]
        relay: Option<String>,
    },
    /// Remove a device from the sync group, on every member, and change the
    /// group key.
    Remove { endpoint_id: String },
    /// Sync with every device once and report how it went. Close the app
    /// first: both would use the same device id.
    Sync,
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
    // These never touch the store.
    let command = match command {
        Commands::Desktop(command) => return desktop(command),
        Commands::Uninstall { purge } => return uninstall(purge),
        Commands::Update => return update(),
        command => command,
    };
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
            Commands::Capture {
                name,
                browser,
                profile,
                window,
            } => {
                let target = LaunchTarget {
                    browser: browser.map(BrowserKind::from),
                    profile,
                };
                capture(&store, &name, target, window).await
            }
            Commands::Conflicts { command: None } => conflicts(&store).await,
            Commands::Conflicts {
                command: Some(ConflictCommands::Resolve { id, keep }),
            } => resolve(&store, &id, keep.into()).await,
            Commands::Pair { ticket } => pair(&store, ticket.as_deref()).await,
            Commands::Peer(command) => peer(&store, command).await,
            Commands::Desktop(_) | Commands::Uninstall { .. } | Commands::Update => {
                unreachable!("handled above")
            }
        }
    })
}

async fn peer(store: &Store, command: PeerCommands) -> Result<()> {
    match command {
        PeerCommands::Id => {
            let key = blocking(|| EndpointKey::open()?.load_or_create()).await?;
            println!("{}", key.public());
            Ok(())
        }
        PeerCommands::List => {
            for peer in store.peers().await.map_err(|e| e.to_string())? {
                let name = peer.name.as_deref().unwrap_or("-");
                let relay = peer.relay.as_ref().map_or("-", Url::as_str);
                println!("{}  {name}  {relay}", peer.endpoint_id);
            }
            Ok(())
        }
        PeerCommands::Add {
            endpoint_id,
            name,
            relay,
        } => {
            let id = EndpointId::from_str(&endpoint_id)
                .map_err(|_| format!("{endpoint_id:?} is not a device id"))?;
            let relay = relay
                .map(|r| Url::parse(&r).map_err(|e| format!("invalid relay URL {r:?}: {e}")))
                .transpose()?;
            let peer = Peer {
                endpoint_id: id.to_string(),
                name,
                relay,
            };
            store.add_peer(&peer).await.map_err(|e| e.to_string())
        }
        PeerCommands::Remove { endpoint_id } => {
            if store
                .remove_peer(&endpoint_id)
                .await
                .map_err(|e| e.to_string())?
            {
                Ok(())
            } else {
                Err(format!("no such peer: {endpoint_id}"))
            }
        }
        PeerCommands::Sync => sync_once(store).await,
    }
}

/// Starts the sync service with the saved settings and waits until the relay,
/// if any, can reach it.
async fn start_sync(store: &Store) -> Result<SyncService> {
    let settings = store.sync_settings().await.map_err(|e| e.to_string())?;
    if !settings.enabled {
        return Err("sync is off; turn it on in the app's settings".into());
    }
    let (key, token) = blocking(|| {
        let key = EndpointKey::open()?.load_or_create()?;
        let token = KeyringTokens::open()?.get()?;
        Ok((key, token))
    })
    .await?;
    let config = SyncConfig {
        key,
        relay: settings.relay.clone(),
        token,
        lan: true,
        every: Duration::from_secs(3600),
        name: quiver_sync::device_name(),
        queue: settings.queue.clone(),
    };
    let service = SyncService::start(store.clone(), config)
        .await
        .map_err(|e| e.to_string())?;
    if settings.relay.is_some() {
        // Without the relay the first dial would miss peers off the LAN.
        let _ = tokio::time::timeout(Duration::from_secs(10), service.online()).await;
    }
    Ok(service)
}

async fn sync_once(store: &Store) -> Result<()> {
    let service = start_sync(store).await?;
    let queued = service.sync_queue_now().await;
    let report = service.sync_now().await;
    service.shutdown().await;
    let queue_failed = match &queued {
        Some(result) => {
            println!("{}", queue_line(result));
            result.is_err()
        }
        None => false,
    };
    print_report(report)?;
    if queue_failed {
        return Err("the change queue did not sync".into());
    }
    Ok(())
}

/// One line on a round with the change queue.
fn queue_line(
    result: &std::result::Result<quiver_sync::queue::QueueSynced, quiver_sync::queue::QueueError>,
) -> String {
    match result {
        Ok(done) => format!(
            "queue  sent {}, got {}, rejected {}, waiting {}",
            done.uploaded, done.applied, done.rejected, done.waiting
        ),
        Err(e) => format!("queue  {}", e.summary()),
    }
}

async fn pair(store: &Store, ticket: Option<&str>) -> Result<()> {
    let ticket = ticket
        .map(PairTicket::from_str)
        .transpose()
        .map_err(|e| e.to_string())?;
    let service = start_sync(store).await?;
    let result = match ticket {
        Some(ticket) => join(&service, &ticket).await,
        None => invite(store, &service).await,
    };
    service.shutdown().await;
    result
}

/// Redeems the other device's ticket, then syncs once.
async fn join(service: &SyncService, ticket: &PairTicket) -> Result<()> {
    let peer = service.join(ticket).await.map_err(|e| e.to_string())?;
    println!(
        "Paired with {}.",
        peer.name.as_deref().unwrap_or("the device")
    );
    print_report(service.sync_now().await)
}

/// Prints a ticket and waits until a device redeems it and has synced.
async fn invite(store: &Store, service: &SyncService) -> Result<()> {
    let mut statuses = service.statuses();
    let before: Vec<String> = statuses.borrow_and_update().keys().cloned().collect();
    println!(
        "On the other device, run:\n\n    quiver pair {}\n",
        service.invite()
    );
    println!("or paste the ticket in Settings > Sync. It works once, for 10 minutes.");
    let synced = tokio::time::timeout(
        INVITE_TTL,
        statuses.wait_for(|all| {
            all.iter()
                .any(|(id, status)| !before.contains(id) && status.last_sync.is_some())
        }),
    )
    .await
    .map_err(|_| "the ticket expired before a device used it".to_string())?
    .map_err(|e| e.to_string())?
    .iter()
    .find(|(id, status)| !before.contains(id) && status.last_sync.is_some())
    .map(|(id, _)| id.clone());
    let peers = store.peers().await.map_err(|e| e.to_string())?;
    let name = peers
        .iter()
        .find(|peer| Some(&peer.endpoint_id) == synced.as_ref())
        .and_then(|peer| peer.name.as_deref())
        .unwrap_or("the device");
    println!("Paired and synced with {name}.");
    Ok(())
}

fn print_report(report: Vec<quiver_sync::PeerSync>) -> Result<()> {
    let mut failed = false;
    for peer in report {
        match peer.result {
            Ok(done) => println!(
                "{}  sent {}, got {}, rejected {}",
                peer.endpoint_id, done.sent, done.applied, done.rejected
            ),
            Err(e) => {
                failed = true;
                println!("{}  {e}", peer.endpoint_id);
            }
        }
    }
    if failed {
        Err("some devices did not sync".into())
    } else {
        Ok(())
    }
}

/// Runs a keyring call, which blocks on D-Bus, off the async thread.
async fn blocking<T: Send + 'static>(
    call: impl FnOnce() -> std::result::Result<T, quiver_sync::TokenError> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(call)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

async fn conflicts(store: &Store) -> Result<()> {
    let all = store.conflicts().await.map_err(|e| e.to_string())?;
    if all.is_empty() {
        println!("No conflicts.");
        return Ok(());
    }
    for entry in &all {
        println!("{}  {}", short_id(entry.set.id), entry.set.name);
        for conflict in &entry.conflicts {
            println!("    {conflict}");
        }
    }
    println!("\nSettle one with: quiver conflicts resolve <id> --mine|--theirs|--both");
    Ok(())
}

/// The first 8 characters of a set id: enough to tell sets apart.
fn short_id(id: uuid::Uuid) -> String {
    id.to_string()[..8].to_owned()
}

async fn resolve(store: &Store, id: &str, keep: Keep) -> Result<()> {
    let wanted = id.to_lowercase();
    let all = store.conflicts().await.map_err(|e| e.to_string())?;
    let matches: Vec<_> = all
        .iter()
        .filter(|entry| entry.set.id.to_string().starts_with(&wanted))
        .collect();
    let entry = match matches.as_slice() {
        [entry] if !wanted.is_empty() => entry,
        [] | [_] => return Err(format!("no set with conflicts matches {id:?}")),
        _ => {
            return Err(format!(
                "{id:?} matches more than one set; give more of the id"
            ));
        }
    };
    let copy = store
        .resolve(entry.set.id, keep)
        .await
        .map_err(|e| e.to_string())?;
    if let Some(copy) = copy {
        println!("Saved their version as {:?}.", copy.name);
    }
    Ok(())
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
        let tabs = tab_count(set.tabs.len());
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
    let settings = store.launch_settings().await.map_err(|e| e.to_string())?;
    let launched = quiver_launch::launch(&Environment::from_env(), &set, &settings)
        .map_err(|e| e.to_string())?;
    let fallback = match &launched.instead_of {
        Some(BrowserKind::Other(name)) => format!(": {name} is not supported"),
        Some(kind) => format!(": {kind} is not supported"),
        None => String::new(),
    };
    println!(
        "opened {:?} ({}) in {}{fallback}",
        set.name,
        tab_count(set.tabs.len()),
        launched.browser.kind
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
    println!("{:?} now has {}", saved.name, tab_count(saved.tabs.len()));
    Ok(())
}

async fn capture(
    store: &Store,
    name: &str,
    target: LaunchTarget,
    window: Option<usize>,
) -> Result<()> {
    if find(store, name).await?.is_some() {
        return Err(format!(
            "a set named {name:?} already exists; pick another name"
        ));
    }
    let mut windows =
        quiver_launch::capture(&Environment::from_env(), &target).map_err(|e| e.to_string())?;
    if windows.is_empty() {
        return Err("no open window has web pages to capture".into());
    }
    let number = match window {
        Some(number) => number,
        None if windows.len() == 1 => 1,
        None => pick_window(&windows)?,
    };
    if number == 0 || number > windows.len() {
        return Err(format!(
            "no window {number}: {} windows are open",
            windows.len()
        ));
    }
    let picked = windows.swap_remove(number - 1);
    let saved = store
        .create(NewTabSet {
            name: name.to_owned(),
            tabs: picked.tabs,
            target,
            ..Default::default()
        })
        .await
        .map_err(|e| e.to_string())?;
    println!("{:?} now has {}", saved.name, tab_count(saved.tabs.len()));
    Ok(())
}

/// Lists the windows on stderr. On a terminal, asks for a number;
/// otherwise fails with a hint to pass `--window`.
fn pick_window(windows: &[quiver_launch::Window]) -> Result<usize> {
    eprintln!("Open windows:");
    for (number, window) in (1..).zip(windows) {
        let tabs = tab_count(window.tabs.len());
        let focused = if window.focused { "  [focused]" } else { "" };
        eprintln!("  {number}  {} ({tabs}){focused}", window.title);
    }
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        return Err("several windows are open; pick one with --window <number>".into());
    }
    eprint!("Window number: ");
    std::io::stderr().flush().ok();
    let mut line = String::new();
    stdin
        .lock()
        .read_line(&mut line)
        .map_err(|e| format!("reading stdin: {e}"))?;
    line.trim()
        .parse()
        .map_err(|_| format!("not a window number: {:?}", line.trim()))
}

/// "1 tab", "3 tabs".
fn tab_count(count: usize) -> String {
    format!("{count} {}", if count == 1 { "tab" } else { "tabs" })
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
    data_home().join("quiver/quiver.db")
}

/// `$XDG_DATA_HOME`, or `~/.local/share`.
fn data_home() -> PathBuf {
    let var = |key| {
        std::env::var_os(key)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    var("XDG_DATA_HOME")
        .or_else(|| var("HOME").map(|home| home.join(".local/share")))
        .unwrap_or_else(|| PathBuf::from(".local/share"))
}

/// The folder `quiver` runs from, where the installer put both programs.
fn install_dir() -> Result<PathBuf> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find quiver itself: {e}"))?;
    exe.parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| format!("{} has no folder", exe.display()))
}

fn desktop(command: DesktopCommands) -> Result<()> {
    let data = data_home();
    match command {
        DesktopCommands::Install => {
            let app = install_dir()?.join("quiver-app");
            if !app.is_file() {
                return Err(format!(
                    "{} is missing: the launcher entry needs it",
                    app.display()
                ));
            }
            desktop::install(&data, &app).map_err(|e| e.to_string())?;
            println!("Quiver is in the app launcher.");
        }
        DesktopCommands::Remove => {
            desktop::uninstall(&data).map_err(|e| e.to_string())?;
            println!("Quiver is out of the app launcher.");
        }
    }
    Ok(())
}

const INSTALL_SCRIPT_URL: &str =
    "https://raw.githubusercontent.com/piny4man/quiver/main/install.sh";

/// Runs `install.sh` for the folder this `quiver` is in. The script prints
/// what it does and exits non-zero when it fails.
fn update() -> Result<()> {
    let url = std::env::var("QUIVER_INSTALL_SCRIPT_URL")
        .unwrap_or_else(|_| INSTALL_SCRIPT_URL.to_owned());
    // Download the whole script before running it, so a broken download
    // never runs half a script.
    let script = r#"set -eu
if command -v curl >/dev/null 2>&1; then
    script=$(curl -fsSL "$1")
elif command -v wget >/dev/null 2>&1; then
    script=$(wget -qO- "$1")
else
    echo "quiver update: needs curl or wget" >&2
    exit 1
fi
printf '%s\n' "$script" | sh"#;
    let status = std::process::Command::new("sh")
        .args(["-c", script, "sh", &url])
        .env("QUIVER_INSTALL_DIR", install_dir()?)
        .status()
        .map_err(|e| format!("cannot run sh: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("the update failed".into())
    }
}

fn uninstall(purge: bool) -> Result<()> {
    let data = data_home();
    let mut removed = desktop::uninstall(&data).map_err(|e| e.to_string())?;
    // `quiver` last: Linux lets a running program delete itself.
    let dir = install_dir()?;
    for name in ["quiver-app", "quiver"] {
        let path = dir.join(name);
        match std::fs::remove_file(&path) {
            Ok(()) => removed.push(path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    let sets = data.join("quiver");
    if purge {
        match std::fs::remove_dir_all(&sets) {
            Ok(()) => removed.push(sets.clone()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", sets.display())),
        }
        if let Err(e) = clear_keyring() {
            eprintln!(
                "quiver: could not clear the keyring, so the relay token and device key may remain: {e}"
            );
        }
    }
    for path in removed {
        println!("Removed {}", path.display());
    }
    if !purge && sets.exists() {
        println!(
            "Your sets are kept in {}. Delete that folder to remove them.",
            sets.display()
        );
    }
    Ok(())
}

fn clear_keyring() -> std::result::Result<(), quiver_sync::TokenError> {
    KeyringTokens::open()?.clear()?;
    EndpointKey::open()?.clear()
}

#[cfg(test)]
mod tests {
    use quiver_sync::queue::{QueueError, QueueSynced};

    use super::queue_line;

    #[test]
    fn a_queue_round_says_what_it_moved() {
        let done = QueueSynced {
            uploaded: 2,
            applied: 3,
            rejected: 1,
            waiting: 4,
            ..Default::default()
        };
        assert_eq!(
            queue_line(&Ok(done)),
            "queue  sent 2, got 3, rejected 1, waiting 4"
        );
    }

    #[test]
    fn a_failed_queue_round_says_why() {
        assert_eq!(
            queue_line(&Err(QueueError::Unreachable("refused".into()))),
            "queue  offline or out of reach"
        );
    }
}
