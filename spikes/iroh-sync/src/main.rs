//! NUKE-254 spike: sync a key-value replica between two machines with
//! iroh + iroh-docs, using only our own infrastructure.
//!
//! On the LAN, peers find each other with mDNS. No n0 relay or DNS server is
//! used: the endpoint starts from `presets::Minimal` with relays disabled.
//!
//! ```text
//! desktop$ iroh-sync-spike --data /tmp/q-a create      # prints a ticket
//! laptop$  iroh-sync-spike --data /tmp/q-b join <TICKET>
//! either$  iroh-sync-spike --data <dir> open           # reopen after a restart
//! ```
//!
//! Once running, type `set <key> <value>`, `get <key>`, `ls`, `peers`, `sync` or `quit`.
//! While no peer is connected, the node redials its known peers every 10 s.

use std::{
    collections::HashSet,
    path::PathBuf,
    str::FromStr,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use iroh::{Endpoint, PublicKey, RelayMode, SecretKey, endpoint::presets, protocol::Router};
use iroh_blobs::{BlobsProtocol, store::fs::FsStore};
use iroh_docs::{
    ContentStatus, DocTicket, NamespaceId,
    api::{
        Doc,
        protocol::{AddrInfoOptions, ShareMode},
    },
    engine::LiveEvent,
    protocol::Docs,
    store::Query,
};
use iroh_gossip::net::Gossip;
use iroh_mdns_address_lookup::MdnsAddressLookup;
use n0_future::StreamExt;
use tokio::io::{AsyncBufReadExt, BufReader};

#[derive(Parser)]
struct Cli {
    /// Folder for this node's key, replica store and blobs.
    #[arg(long)]
    data: PathBuf,
    /// Put this node's direct addresses in the ticket, not only its id.
    /// Without it, the joining side must find the node over mDNS.
    #[arg(long)]
    addrs: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a new replica and print a ticket to join it.
    Create,
    /// Join a replica from a ticket.
    Join { ticket: String },
    /// Reopen the replica saved in --data and sync with its known peers.
    Open,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    // Warnings from iroh show why a dial or sync failed. Set RUST_LOG=debug for more.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .with_ansi(false)
        .with_writer(std::io::stderr)
        .init();
    std::fs::create_dir_all(&cli.data)?;

    let started = Instant::now();
    let node = Node::start(&cli.data).await?;
    println!("node id   {}", node.endpoint.id());
    println!("started   {:?}", started.elapsed());

    let doc = match cli.cmd {
        Cmd::Create => {
            let doc = node.docs.create().await?;
            save_doc_id(&cli.data, doc.id())?;
            let addr = if cli.addrs {
                AddrInfoOptions::Addresses
            } else {
                AddrInfoOptions::Id
            };
            let ticket = doc.share(ShareMode::Write, addr).await?;
            println!("doc id    {}", doc.id());
            println!("ticket    {ticket}");
            doc
        }
        Cmd::Join { ticket } => {
            let ticket = DocTicket::from_str(&ticket).context("bad ticket")?;
            let doc = node.docs.import(ticket).await?;
            save_doc_id(&cli.data, doc.id())?;
            println!("joined    {}", doc.id());
            doc
        }
        Cmd::Open => {
            let id = load_doc_id(&cli.data)?;
            let doc = node
                .docs
                .open(id)
                .await?
                .context("replica not in the store")?;
            let known = doc.get_sync_peers().await?.unwrap_or_default().len();
            println!("reopened  {} with {known} known peer(s)", doc.id());
            // Adds the peers stored for this replica and dials them.
            doc.start_sync(vec![]).await?;
            doc
        }
    };

    run(&node, doc, started).await?;
    node.router.shutdown().await?;
    Ok(())
}

struct Node {
    endpoint: Endpoint,
    blobs: FsStore,
    docs: Docs,
    router: Router,
}

impl Node {
    async fn start(data: &std::path::Path) -> Result<Self> {
        let endpoint = Endpoint::builder(presets::Minimal)
            .secret_key(load_or_create_key(data)?)
            .relay_mode(RelayMode::Disabled)
            .address_lookup(MdnsAddressLookup::builder())
            .bind()
            .await?;
        let blobs = FsStore::load(data.join("blobs")).await?;
        let gossip = Gossip::builder().spawn(endpoint.clone());
        let docs = Docs::persistent(data.to_path_buf())
            .spawn(endpoint.clone(), (*blobs).clone(), gossip.clone())
            .await?;
        let router = Router::builder(endpoint.clone())
            .accept(iroh_blobs::ALPN, BlobsProtocol::new(&blobs, None))
            .accept(iroh_gossip::ALPN, gossip)
            .accept(iroh_docs::ALPN, docs.clone())
            .spawn();
        Ok(Self {
            endpoint,
            blobs,
            docs,
            router,
        })
    }
}

async fn run(node: &Node, doc: Doc, started: Instant) -> Result<()> {
    let author = node.docs.author_default().await?;
    let mut events = doc.subscribe().await?;
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    println!("ready     type: {HELP}");
    println!(
        "addrs     {:?}",
        node.endpoint.addr().ip_addrs().collect::<Vec<_>>()
    );

    // iroh-docs dials known peers once, when the replica opens. If that dial
    // fails (say an mDNS answer is lost on Wi-Fi), it does not try again.
    // So while no peer is connected, retry every few seconds.
    let mut connected: HashSet<PublicKey> = HashSet::new();
    let mut retry = tokio::time::interval(RETRY_EVERY);
    retry.tick().await;

    loop {
        tokio::select! {
            event = events.next() => {
                let Some(event) = event else { break };
                let event = event?;
                match &event {
                    LiveEvent::NeighborUp(peer) => { connected.insert(*peer); }
                    LiveEvent::NeighborDown(peer) => { connected.remove(peer); }
                    _ => {}
                }
                print_event(node, event, started).await;
            }
            _ = retry.tick(), if connected.is_empty() => {
                resync(&doc, started).await;
            }
            line = lines.next_line() => {
                let Some(line) = line? else { break };
                let mut parts = line.trim().splitn(3, ' ');
                match (parts.next(), parts.next(), parts.next()) {
                    (Some("set"), Some(key), Some(value)) => {
                        doc.set_bytes(author, key.to_owned(), value.to_owned()).await?;
                    }
                    (Some("get"), Some(key), None) => {
                        let entry = doc.get_one(Query::single_latest_per_key().key_exact(key)).await?;
                        match entry {
                            Some(entry) => println!("{key} = {}", value_of(node, entry.content_hash()).await),
                            None => println!("{key} not found"),
                        }
                    }
                    (Some("ls"), None, None) => {
                        let mut entries = std::pin::pin!(doc.get_many(Query::single_latest_per_key()).await?);
                        while let Some(entry) = entries.next().await {
                            let entry = entry?;
                            let key = String::from_utf8_lossy(entry.key());
                            println!("  {key} = {}", value_of(node, entry.content_hash()).await);
                        }
                    }
                    (Some("peers"), None, None) => {
                        let known = doc.get_sync_peers().await?.unwrap_or_default();
                        println!("{} known peer(s), {} connected", known.len(), connected.len());
                    }
                    (Some("sync"), None, None) => resync(&doc, started).await,
                    (Some("quit"), None, None) => break,
                    (Some(""), None, None) => {}
                    _ => println!("?  {HELP}"),
                }
            }
            _ = tokio::signal::ctrl_c() => break,
        }
    }
    Ok(())
}

const HELP: &str = "set <key> <value> | get <key> | ls | peers | sync | quit";
const RETRY_EVERY: Duration = Duration::from_secs(10);

/// Dials the replica's known peers again.
async fn resync(doc: &Doc, started: Instant) {
    let at = format!("[{:>8.2?}]", started.elapsed());
    match doc.start_sync(vec![]).await {
        Ok(()) => println!("{at} retrying sync with known peers"),
        Err(e) => println!("{at} retry failed: {e}"),
    }
}

async fn print_event(node: &Node, event: LiveEvent, started: Instant) {
    let at = format!("[{:>8.2?}]", started.elapsed());
    match event {
        LiveEvent::InsertLocal { entry } => {
            println!("{at} local   {}", String::from_utf8_lossy(entry.key()));
        }
        LiveEvent::InsertRemote {
            from,
            entry,
            content_status,
        } => {
            let key = String::from_utf8_lossy(entry.key()).into_owned();
            let value = match content_status {
                ContentStatus::Complete => value_of(node, entry.content_hash()).await,
                _ => "(content pending)".to_owned(),
            };
            println!("{at} remote  {key} = {value}  from {}", from.fmt_short());
        }
        LiveEvent::ContentReady { hash } => {
            println!(
                "{at} content {} = {}",
                hash.fmt_short(),
                value_of(node, hash).await
            );
        }
        LiveEvent::NeighborUp(peer) => println!("{at} peer up   {}", peer.fmt_short()),
        LiveEvent::NeighborDown(peer) => println!("{at} peer down {}", peer.fmt_short()),
        LiveEvent::SyncFinished(sync) => println!(
            "{at} synced with {} ({:?})",
            sync.peer.fmt_short(),
            sync.result.map(|_| "ok").map_err(|e| e.to_string())
        ),
        LiveEvent::PendingContentReady => {}
    }
}

async fn value_of(node: &Node, hash: iroh_blobs::Hash) -> String {
    match node.blobs.get_bytes(hash).await {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => "(content missing)".to_owned(),
    }
}

fn load_or_create_key(data: &std::path::Path) -> Result<SecretKey> {
    let path = data.join("secret.key");
    if let Ok(bytes) = std::fs::read(&path) {
        let bytes: [u8; 32] = bytes
            .try_into()
            .map_err(|_| anyhow::anyhow!("bad key file"))?;
        return Ok(SecretKey::from_bytes(&bytes));
    }
    let key = SecretKey::generate();
    std::fs::write(&path, key.to_bytes())?;
    Ok(key)
}

fn save_doc_id(data: &std::path::Path, id: NamespaceId) -> Result<()> {
    std::fs::write(data.join("doc.id"), id.to_string())?;
    Ok(())
}

fn load_doc_id(data: &std::path::Path) -> Result<NamespaceId> {
    let text = std::fs::read_to_string(data.join("doc.id"))
        .context("no replica saved; run create or join first")?;
    match NamespaceId::from_str(text.trim()) {
        Ok(id) => Ok(id),
        Err(e) => bail!("bad doc.id: {e}"),
    }
}
