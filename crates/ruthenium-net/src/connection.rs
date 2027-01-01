//! A connection to a server for playing, from the handshake into play, on a thread of its
//! own (research 01 §3, §12.1).
//!
//! The thread does what vanilla does on its Netty thread: framing, compression and
//! encryption ([`crate::transport`]); the whole login (`ClientHandshakePacketListenerImpl`,
//! whose handlers don't move to the main thread), with the session join on a blocking
//! thread; keep-alive replies, at once, in every phase after it (`handleKeepAlive`); and
//! disconnect packets, and the chunk batch acknowledgements (`handleChunkBatchStart` and
//! `handleChunkBatchFinished` also stay on vanilla's Netty thread, timing the batch as
//! it is decoded). Every other configuration and play packet is decoded here and
//! handed on, in order, as an [`Event`] for the game thread, which answers through
//! [`Connection::send`].
//!
//! Play packets between two bundle delimiters are held back and handed on together as one
//! [`Event::Bundle`] once the closing delimiter has arrived (`PacketBundlePacker`), so
//! the game thread handles a bundle in one go however its bytes were split. As vanilla
//! runs a bundle's packets on its main thread (`handleBundlePacket`), the keep-alives,
//! chunk batch packets and disconnects inside one are handled when it closes, in order.
//!
//! A terminal packet (`finish_configuration`, `start_configuration`) stops decoding,
//! as vanilla's `ProtocolSwapHandler` does, until the game thread has handled it and
//! called [`Connection::switch`] with its acknowledgement: that packet goes out in the
//! old protocol, then both directions use the new one and decoding resumes with the bytes
//! already received.
//!
//! What waits for the game thread is bounded ([`queue`]): when it is very far behind,
//! nothing more is read until it has caught up by half, while packets still go out and
//! [`Connection::close`] still closes. Keep-alives wait in the socket meanwhile, so the
//! bound is far above what play has waiting even when no frame runs for some minutes.
//!
//! A transfer (`ClientboundTransferPacket`) is the game thread's to follow: it opens a
//! new connection with [`ConnectOptions::transfer`], whose handshake says TRANSFER and
//! whose login answers cookie requests from the cookies the last server stored
//! (`ClientHandshakePacketListenerImpl`, `TransferState`).

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use ruthenium_data::v26_3::version::PROTOCOL_VERSION;
use ruthenium_protocol::nbt::Tag;
use ruthenium_protocol::packets::login::{self, Intent};
use ruthenium_protocol::packets::{ClientInformation, Common, GameProfile, configuration, play};
use ruthenium_protocol::wire::{Reader, WireError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::address::ServerAddress;
use crate::crypt;
use crate::resolve::Resolver;
use crate::transport::Transport;

mod queue;

pub use queue::{Budget, Events};
use queue::{EventSender, Limits};

/// Netty's default connect timeout and vanilla's read timeout (`Connection.java`).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// The handshake's host field limit (`ClientIntentionPacket`).
const MAX_HOST: usize = 255;
/// The most packets a bundle may hold (`BundlerInfo.BUNDLE_SIZE_LIMIT`).
const BUNDLE_SIZE_LIMIT: usize = 4096;

/// The phases after the login, whose packets the game thread handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Configuration,
    Play,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Login,
    After(Protocol),
}

/// Who logs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    pub id: u128,
}

/// Joins the server's session for an online-mode login (`MinecraftSessionService.joinServer`):
/// blocks on the network, and says why if it fails.
pub trait SessionJoin: Send + Sync + 'static {
    fn join(&self, server_hash: &str) -> Result<(), String>;
}

pub enum Auth {
    /// No session (development builds only, PLAN D3): servers that authenticate are
    /// refused.
    #[cfg(any(test, feature = "dev-offline"))]
    Offline,
    Online(std::sync::Arc<dyn SessionJoin>),
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            #[cfg(any(test, feature = "dev-offline"))]
            Auth::Offline => "Offline",
            Auth::Online(_) => "Online",
        })
    }
}

#[derive(Debug)]
pub struct ConnectOptions {
    /// The server's address: as typed ([`ServerAddress::parse`]), or where a transfer
    /// sends the client ([`ServerAddress::from_parts`]).
    pub address: ServerAddress,
    pub identity: Identity,
    pub auth: Auth,
    /// Sent in `minecraft:brand` once the login is done. Nothing else is sent on a
    /// channel this early: a proxy (Velocity) passes any other on to a server it may
    /// not be connected to yet, and closes the connection when it is not.
    pub brand: String,
    pub information: ClientInformation,
    /// Refuse servers that aren't on this machine or the local network.
    pub local_only: bool,
    /// What a transfer carries here (`TransferState`); `None` for a join.
    pub transfer: Option<TransferState>,
}

/// What a transfer carries from one server to the next (`TransferState`): the cookies
/// the servers before stored, by key (`ClientCommonPacketListenerImpl.serverCookies`).
/// They live only as long as the session and the transfers that follow from it; nothing
/// keeps them on disk. With one, the handshake's intent is TRANSFER
/// (`Connection.initiateServerboundPlayConnection`, `ConnectScreen.java:141`) and the
/// login answers cookie requests from it (`ClientHandshakePacketListenerImpl.java:242`).
///
/// Vanilla's also holds the players seen (for the Social Interactions screen, which
/// Ruthenium doesn't have) and whether the insecure-chat warning was shown, which
/// vanilla's own login drops (`ClientHandshakePacketListenerImpl.java:194` passes
/// `false` on).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransferState {
    pub cookies: HashMap<String, Vec<u8>>,
    /// The address of the server that sent the transfer, if known: whether it was itself
    /// off the public internet decides where it may send the client
    /// ([`transfer_allowed`]).
    pub from: Option<IpAddr>,
}

/// Whether a transfer from the server at `from` may connect to `to`. Vanilla goes
/// wherever a transfer says, checking only Mojang's blocked servers. Here a server can't
/// send the client to this computer or its network (loopback, private, link-local,
/// CGNAT, unique-local...: whatever a pack download may not reach either), so it can't
/// point the player's client at their router or a service listening on their machine. A
/// server that is itself off the public internet may: transfers between servers on one
/// network keep working. An unknown sender counts as public.
pub fn transfer_allowed(from: Option<IpAddr>, to: IpAddr) -> bool {
    use crate::server_pack::is_public;
    is_public(to) || from.is_some_and(|f| !is_public(f))
}

/// Where the login is, for the connecting screen (vanilla's `connect.*` messages).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Connecting,
    /// Connecting after a transfer (`connect.transferring`, `ConnectScreen.java:77`):
    /// the first stage instead of [`Stage::Connecting`].
    Transferring,
    Authorizing,
    Encrypting,
    Negotiating,
    Joining,
}

/// Why the connection closed.
#[derive(Debug, Clone, PartialEq)]
pub enum Reason {
    /// The server's reason during the login, as JSON text.
    Json(String),
    /// The server's reason after the login, as NBT text.
    Text(Tag),
    Local(Local),
}

/// Reasons from this end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Local {
    UnknownHost,
    /// `local_only`, and the server is elsewhere.
    NotLocal,
    /// A transfer from a public server to an address on this computer or its network
    /// ([`transfer_allowed`]).
    TransferNotPublic,
    /// Connecting failed (refused, unreachable...).
    Connect(String),
    TimedOut,
    /// The server closed the connection without a reason.
    EndOfStream,
    /// Reading or writing failed after connecting.
    Io(String),
    /// A packet that doesn't parse, or one not allowed where it came.
    Protocol(String),
    /// An offline login and a server that authenticates players.
    OnlineMode,
    /// The session join failed.
    Authentication(String),
    /// The client itself broke (a bug): the session can't go on.
    Internal,
    /// [`Connection::close`].
    Closed,
}

impl std::fmt::Display for Local {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Local::UnknownHost => f.write_str("Unknown host"),
            Local::NotLocal => f.write_str(
                "Development builds only join servers on this computer or the local network",
            ),
            Local::TransferNotPublic => f.write_str(
                "The server tried to send you to an address on your computer or local network",
            ),
            Local::Connect(e) | Local::Io(e) => f.write_str(e),
            Local::TimedOut => f.write_str("Timed out"),
            Local::EndOfStream => f.write_str("End of stream"),
            Local::Protocol(e) => write!(f, "Network protocol error: {e}"),
            Local::OnlineMode => f.write_str(
                "This server checks accounts; development builds only join offline-mode servers",
            ),
            Local::Authentication(e) => write!(f, "Failed to log in: {e}"),
            Local::Internal => {
                f.write_str("Ruthenium ran into a problem and had to leave the server")
            }
            Local::Closed => f.write_str("Disconnected"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Closed {
    /// Closed before the login finished (vanilla's "Failed to connect to the server"
    /// rather than "Connection Lost").
    pub during_login: bool,
    pub reason: Reason,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Stage(Stage),
    /// The login is done and the configuration has begun.
    LoggedIn {
        profile: GameProfile,
        /// The server's address, as connected to.
        peer: Option<IpAddr>,
    },
    Configuration(configuration::Clientbound),
    Play(play::Clientbound),
    /// The play packets of one bundle, in order (`ClientboundBundlePacket`): handled
    /// together, as one task. Never empty.
    Bundle(Vec<play::Clientbound>),
    /// `ClientboundPongResponsePacket` outside a bundle, and when this thread read it:
    /// vanilla handles it on its network thread (`handlePongResponse`,
    /// ClientPacketListener.java:2491-2493), so its time is the read's, not the game
    /// thread's.
    Pong {
        time: i64,
        read: std::time::Instant,
    },
    /// The last event.
    Closed(Closed),
}

enum Command {
    Send(Vec<u8>),
    Switch { to: Protocol, ack: Vec<u8> },
    ReadSections { biome_bits: u32 },
    Close,
}

/// What went over a connection so far, counted as it goes.
#[derive(Debug, Default)]
pub struct Traffic {
    /// Packets sent and received since they were last taken.
    pub sent: AtomicU32,
    pub received: AtomicU32,
    /// Bytes received since they were last taken, as they came (`BandwidthDebugMonitor`).
    pub bytes: AtomicU32,
}

/// A connection on its own thread. Dropping it closes the connection.
pub struct Connection {
    traffic: Arc<Traffic>,
    commands: mpsc::UnboundedSender<Command>,
    events: Events,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection").finish_non_exhaustive()
    }
}

impl Connection {
    pub fn open(options: ConnectOptions) -> std::io::Result<Connection> {
        Connection::open_with(options, Limits::default())
    }

    fn open_with(options: ConnectOptions, limits: Limits) -> std::io::Result<Connection> {
        let (commands, rx) = mpsc::unbounded_channel();
        let (tx, events) = queue::channel(limits);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let traffic = Arc::new(Traffic::default());
        let counted = traffic.clone();
        let thread = std::thread::Builder::new()
            .name("connection".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let mut rx = rx;
                    let mut during_login = true;
                    let reason =
                        run(options, limits, counted, &mut rx, &tx, &mut during_login).await;
                    let closed = Closed {
                        during_login,
                        reason,
                    };
                    tx.send(Event::Closed(closed), 0);
                });
                runtime.shutdown_background();
            })?;
        Ok(Connection {
            traffic,
            commands,
            events,
            thread: Some(thread),
        })
    }

    /// A connection with nothing behind it, and its other end: whatever is put into
    /// the [`Remote`] arrives as the connection's events, and what the connection is
    /// told to send can be read back there. For driving a session without a server.
    pub fn detached() -> (Connection, Remote) {
        let (commands, rx) = mpsc::unbounded_channel();
        let (tx, events) = queue::channel(Limits::default());
        (
            Connection {
                traffic: Arc::default(),
                commands,
                events,
                thread: None,
            },
            Remote {
                events: tx,
                commands: rx,
            },
        )
    }

    /// The packets and bytes counted.
    pub fn traffic(&self) -> &Traffic {
        &self.traffic
    }

    /// Sends a packet (its id and fields) in the current protocol.
    pub fn send(&self, packet: Vec<u8>) {
        let _ = self.commands.send(Command::Send(packet));
    }

    /// After a terminal packet: sends `ack` in the old protocol, then switches both
    /// directions to `to` and goes on decoding.
    pub fn switch(&self, to: Protocol, ack: Vec<u8>) {
        let _ = self.commands.send(Command::Switch { to, ack });
    }

    /// From now on, chunk packets come with their sections read, at this biome palette
    /// width (`ceillog2` of the biome registry's size): see
    /// [`ruthenium_protocol::chunk`]. Sent before the switch to play that ends a
    /// configuration, it holds for every chunk of that play phase, as the connection
    /// reads nothing in between. Without it, sections stay as they came.
    pub fn read_sections(&self, biome_bits: u32) {
        let _ = self.commands.send(Command::ReadSections { biome_bits });
    }

    /// Closes the connection; a [`Local::Closed`] event follows.
    pub fn close(&self) {
        let _ = self.commands.send(Command::Close);
    }

    /// What happened, in order; the last is [`Event::Closed`].
    pub fn events(&self) -> &Events {
        &self.events
    }
}

/// The far end of a [`Connection::detached`].
pub struct Remote {
    events: EventSender,
    commands: mpsc::UnboundedReceiver<Command>,
}

impl std::fmt::Debug for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Remote").finish_non_exhaustive()
    }
}

/// What a detached connection was told to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Sent {
    Packet(Vec<u8>),
    Switch {
        to: Protocol,
        ack: Vec<u8>,
    },
    /// [`Connection::read_sections`] (there is no thread to read them on: the events
    /// the far end makes are handed on as they are).
    ReadSections {
        biome_bits: u32,
    },
    Close,
}

impl Remote {
    /// Makes the connection report `event`.
    pub fn event(&self, event: Event) {
        self.event_of(event, 0);
    }

    /// [`Remote::event`], of packets that weigh `bytes`.
    pub fn event_of(&self, event: Event, bytes: usize) {
        self.events.send(event, bytes);
    }

    /// What the connection was told to send or do since the last call, in order.
    pub fn sent(&mut self) -> Vec<Sent> {
        let mut out = Vec::new();
        while let Ok(c) = self.commands.try_recv() {
            out.push(match c {
                Command::Send(p) => Sent::Packet(p),
                Command::Switch { to, ack } => Sent::Switch { to, ack },
                Command::ReadSections { biome_bits } => Sent::ReadSections { biome_bits },
                Command::Close => Sent::Close,
            });
        }
        out
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.close();
        // The thread ends once the socket closes; don't wait for it.
        drop(self.thread.take());
    }
}

/// Whether `ip` is this machine or the local network: loopback, private IPv4, link-local,
/// IPv6 unique-local, or IPv4 mapped into IPv6 that is one of those.
pub fn is_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_local(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            v6.is_loopback() || (first & 0xFE00) == 0xFC00 || (first & 0xFFC0) == 0xFE80
        }
    }
}

struct Net<'a> {
    traffic: Arc<Traffic>,
    read: OwnedReadHalf,
    write: OwnedWriteHalf,
    transport: Transport,
    state: State,
    /// After a terminal packet, until the game thread switches the protocol.
    paused: bool,
    events: &'a EventSender,
    /// What the packet being handled weighs, its bytes and what it takes besides them once
    /// read, or the packets of the bundle being handed on, for the events made of them.
    handled: usize,
    /// The login has seen the server's hello.
    hello_seen: bool,
    chunk_batches: ChunkBatchSize,
    /// The server's address.
    peer: Option<IpAddr>,
    /// The packets of the bundle being read, once its opening delimiter has arrived.
    bundle: Option<Gathered>,
    /// The most a bundle may weigh ([`Limits::bundle`]).
    bundle_limit: usize,
    /// The biome palette width chunk sections are read at, once the game thread has
    /// said ([`Connection::read_sections`]).
    biome_bits: Option<u32>,
}

/// A bundle being read.
#[derive(Default)]
struct Gathered {
    packets: Vec<play::Clientbound>,
    /// What they weigh, as they would one by one.
    weight: usize,
}

/// How many chunks a tick the client asks for (`ChunkBatchSizeCalculator`): the time
/// from a batch's start to its end over its chunks, clamped to a third to three times
/// the running average, averaged with up to 49 earlier samples' weight.
#[derive(Debug, Clone)]
pub struct ChunkBatchSize {
    nanos_per_chunk: f64,
    old_samples_weight: i32,
    started: std::time::Instant,
}

impl Default for ChunkBatchSize {
    fn default() -> ChunkBatchSize {
        ChunkBatchSize {
            nanos_per_chunk: 2_000_000.0,
            old_samples_weight: 1,
            started: std::time::Instant::now(),
        }
    }
}

impl ChunkBatchSize {
    pub fn start(&mut self, now: std::time::Instant) {
        self.started = now;
    }

    pub fn finish(&mut self, batch_size: i32, now: std::time::Instant) {
        if batch_size > 0 {
            let duration = now.saturating_duration_since(self.started).as_nanos() as f64;
            let per_chunk = duration / f64::from(batch_size);
            // `Mth.clamp`: the lower bound wins if the bounds cross.
            let lo = self.nanos_per_chunk / 3.0;
            let hi = self.nanos_per_chunk * 3.0;
            let clamped = if per_chunk < lo {
                lo
            } else if per_chunk > hi {
                hi
            } else {
                per_chunk
            };
            let w = f64::from(self.old_samples_weight);
            self.nanos_per_chunk = (self.nanos_per_chunk * w + clamped) / (w + 1.0);
            self.old_samples_weight = (self.old_samples_weight + 1).min(49);
        }
    }

    pub fn desired_chunks_per_tick(&self) -> f32 {
        (7_000_000.0 / self.nanos_per_chunk) as f32
    }
}

impl Net<'_> {
    async fn send(&mut self, packet: &[u8]) -> Result<(), Reason> {
        self.traffic.sent.fetch_add(1, Ordering::Relaxed);
        let bytes = self
            .transport
            .encode(packet)
            .map_err(|e| Reason::Local(Local::Protocol(e.to_string())))?;
        self.write
            .write_all(&bytes)
            .await
            .map_err(|e| Reason::Local(Local::Io(e.to_string())))
    }

    fn event(&self, e: Event) {
        self.events.send(e, self.handled);
    }

    /// Handles one received packet.
    async fn packet(&mut self, options: &Opened, packet: &[u8]) -> Result<(), Reason> {
        self.traffic.received.fetch_add(1, Ordering::Relaxed);
        self.handled = packet.len();
        let protocol = |e: WireError| Reason::Local(Local::Protocol(e.to_string()));
        let mut r = Reader::new(packet);
        let id = r.varint().map_err(protocol)? as u32;
        let body = r.rest();
        match self.state {
            State::Login => self.login(options, id, body).await,
            State::After(Protocol::Configuration) => {
                let (p, taken) =
                    configuration::Clientbound::decode_weighed(id, body).map_err(protocol)?;
                self.handled += taken;
                match p {
                    configuration::Clientbound::Common(Common::KeepAlive { id }) => {
                        self.send(&configuration::keep_alive(id)).await
                    }
                    configuration::Clientbound::Common(Common::Disconnect { reason }) => {
                        Err(Reason::Text(reason))
                    }
                    p => {
                        self.paused = p.is_terminal();
                        self.event(Event::Configuration(p));
                        Ok(())
                    }
                }
            }
            State::After(Protocol::Play) => {
                let (mut p, taken) =
                    play::Clientbound::decode_weighed(id, body).map_err(protocol)?;
                self.handled += taken;
                if let Some(bits) = self.biome_bits {
                    self.handled += p.read_sections(bits);
                }
                let bundle_error = |m: &str| Err(Reason::Local(Local::Protocol(m.into())));
                if let Some(bundle) = &mut self.bundle {
                    if p.is_terminal() {
                        return bundle_error("Terminal message received in bundle");
                    }
                    if p != play::Clientbound::BundleDelimiter {
                        if bundle.packets.len() >= BUNDLE_SIZE_LIMIT {
                            return bundle_error("Too many packets in a bundle");
                        }
                        bundle.weight += queue::PACKET + self.handled;
                        if bundle.weight > self.bundle_limit {
                            return bundle_error("Too much data in a bundle");
                        }
                        bundle.packets.push(p);
                        return Ok(());
                    }
                    let bundle = self.bundle.take().unwrap_or_default();
                    return self.bundle_end(bundle).await;
                }
                if p == play::Clientbound::BundleDelimiter {
                    self.bundle = Some(Gathered::default());
                    return Ok(());
                }
                self.play(p).await
            }
        }
    }

    /// A bundle's closing delimiter: what this thread handles itself is handled now, in
    /// order, and the rest goes to the game thread as one event.
    async fn bundle_end(&mut self, bundle: Gathered) -> Result<(), Reason> {
        self.handled = bundle.weight;
        let mut rest = Vec::with_capacity(bundle.packets.len());
        for p in bundle.packets {
            if let Some(p) = self.net_play(p).await? {
                rest.push(p);
            }
        }
        if !rest.is_empty() {
            self.event(Event::Bundle(rest));
        }
        Ok(())
    }

    /// A play packet outside a bundle.
    async fn play(&mut self, p: play::Clientbound) -> Result<(), Reason> {
        if let Some(p) = self.net_play(p).await? {
            self.paused = p.is_terminal();
            if let play::Clientbound::PongResponse { time } = p {
                let read = std::time::Instant::now();
                self.event(Event::Pong { time, read });
            } else {
                self.event(Event::Play(p));
            }
        }
        Ok(())
    }

    /// Handles a play packet if it is one this thread handles; otherwise gives it back.
    async fn net_play(
        &mut self,
        p: play::Clientbound,
    ) -> Result<Option<play::Clientbound>, Reason> {
        match p {
            play::Clientbound::Common(Common::KeepAlive { id }) => {
                self.send(&play::keep_alive(id)).await?;
            }
            play::Clientbound::Common(Common::Disconnect { reason }) => {
                return Err(Reason::Text(reason));
            }
            play::Clientbound::ChunkBatchStart => {
                self.chunk_batches.start(std::time::Instant::now());
            }
            play::Clientbound::ChunkBatchFinished { batch_size } => {
                self.chunk_batches
                    .finish(batch_size, std::time::Instant::now());
                let desired = self.chunk_batches.desired_chunks_per_tick();
                self.send(&play::chunk_batch_received(desired)).await?;
            }
            p => return Ok(Some(p)),
        }
        Ok(None)
    }

    async fn login(&mut self, o: &Opened, id: u32, body: &[u8]) -> Result<(), Reason> {
        let protocol = |e: String| Reason::Local(Local::Protocol(e));
        let p = login::Clientbound::decode(id, body).map_err(|e| protocol(e.to_string()))?;
        match p {
            login::Clientbound::Disconnect { reason } => Err(Reason::Json(reason)),
            login::Clientbound::Hello(hello) => {
                if self.hello_seen {
                    return Err(protocol("a second encryption request".into()));
                }
                self.hello_seen = true;
                self.event(Event::Stage(Stage::Authorizing));
                let secret = crypt::secret().map_err(protocol)?;
                let key = crypt::rsa_encrypt(&hello.public_key, &secret).map_err(protocol)?;
                let challenge =
                    crypt::rsa_encrypt(&hello.public_key, &hello.challenge).map_err(protocol)?;
                if hello.should_authenticate {
                    let hash = crypt::server_hash(&hello.server_id, &secret, &hello.public_key);
                    let Some(join) = o.join.clone() else {
                        return Err(Reason::Local(Local::OnlineMode));
                    };
                    tokio::task::spawn_blocking(move || join.join(&hash))
                        .await
                        .map_err(|e| Reason::Local(Local::Authentication(e.to_string())))?
                        .map_err(|e| Reason::Local(Local::Authentication(e)))?;
                }
                self.event(Event::Stage(Stage::Encrypting));
                self.send(&login::key(&key, &challenge)).await?;
                // Everything after the key packet is encrypted, both ways.
                self.transport.set_encryption(&secret);
                Ok(())
            }
            login::Clientbound::Finished { profile, .. } => {
                self.event(Event::Stage(Stage::Joining));
                self.send(&login::login_acknowledged()).await?;
                self.state = State::After(Protocol::Configuration);
                self.send(&configuration::brand(&o.brand)).await?;
                self.send(&configuration::client_information(&o.information))
                    .await?;
                let peer = self.peer;
                self.event(Event::LoggedIn { profile, peer });
                Ok(())
            }
            login::Clientbound::Compression { threshold } => {
                self.transport.set_compression(threshold);
                Ok(())
            }
            login::Clientbound::CustomQuery { transaction_id, .. } => {
                self.event(Event::Stage(Stage::Negotiating));
                self.send(&login::custom_query_answer(transaction_id)).await
            }
            // Only a transfer brings cookies to the login; it can't store any.
            login::Clientbound::CookieRequest { key } => {
                let payload = o.cookies.get(&key).map(Vec::as_slice);
                self.send(&login::cookie_response(&key, payload)).await
            }
        }
    }
}

/// What the login needs from the options.
struct Opened {
    brand: String,
    information: ClientInformation,
    /// `None`: an offline login.
    join: Option<std::sync::Arc<dyn SessionJoin>>,
    /// A transfer's cookies (none for a join).
    cookies: HashMap<String, Vec<u8>>,
}

async fn run(
    options: ConnectOptions,
    limits: Limits,
    traffic: Arc<Traffic>,
    commands: &mut mpsc::UnboundedReceiver<Command>,
    events: &EventSender,
    during_login: &mut bool,
) -> Reason {
    let ConnectOptions {
        address,
        identity,
        auth,
        brand,
        information,
        local_only,
        transfer,
    } = options;
    let transferring = transfer.is_some();
    let transfer_from = transfer.as_ref().map(|t| t.from);
    let opened = Opened {
        brand,
        information,
        join: match auth {
            #[cfg(any(test, feature = "dev-offline"))]
            Auth::Offline => None,
            Auth::Online(j) => Some(j),
        },
        cookies: transfer.map(|t| t.cookies).unwrap_or_default(),
    };
    let first = if transferring {
        Stage::Transferring
    } else {
        Stage::Connecting
    };
    events.send(Event::Stage(first), 0);
    let resolver = Resolver::new();
    let connect = async {
        let Some((host, socket)) = resolver.resolve_named(&address).await else {
            return Err(Reason::Local(Local::UnknownHost));
        };
        if local_only && !is_local(socket.ip()) {
            return Err(Reason::Local(Local::NotLocal));
        }
        // Judged on the address connected to, after SRV and DNS.
        if let Some(from) = transfer_from
            && !transfer_allowed(from, socket.ip())
        {
            return Err(Reason::Local(Local::TransferNotPublic));
        }
        let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(socket))
            .await
            .map_err(|_| Reason::Local(Local::TimedOut))?
            .map_err(|e| Reason::Local(Local::Connect(connect_message(&e, &host, socket))))?;
        Ok((host, socket, stream))
    };
    // Closing while connecting gives up at once.
    let (host, socket, stream) = tokio::select! {
        r = connect => match r {
            Ok(c) => c,
            Err(reason) => return reason,
        },
        _ = closed(commands) => return Reason::Local(Local::Closed),
    };
    let _ = stream.set_nodelay(true);
    let (read, write) = stream.into_split();
    let mut net = Net {
        traffic,
        read,
        write,
        transport: Transport::new(),
        state: State::Login,
        paused: false,
        events,
        handled: 0,
        hello_seen: false,
        chunk_batches: ChunkBatchSize::default(),
        peer: Some(socket.ip()),
        bundle: None,
        bundle_limit: limits.bundle,
        biome_bits: None,
    };
    let mut host = host;
    if host.encode_utf16().count() > MAX_HOST {
        host = host.chars().take(MAX_HOST).collect();
    }
    // The intention and the hello go out together, without waiting (`ConnectScreen`).
    let opening = [
        login::intention(
            PROTOCOL_VERSION,
            &host,
            socket.port(),
            if transferring {
                Intent::Transfer
            } else {
                Intent::Login
            },
        ),
        login::hello(&identity.name, identity.id),
    ];
    for p in &opening {
        if let Err(r) = net.send(p).await {
            return r;
        }
    }
    let result = drive(&mut net, &opened, commands).await;
    *during_login = net.state == State::Login;
    result
}

/// Waits for a close command (or the handle going away).
async fn closed(commands: &mut mpsc::UnboundedReceiver<Command>) {
    loop {
        match commands.recv().await {
            Some(Command::Close) | None => return,
            Some(_) => {}
        }
    }
}

fn connect_message(e: &std::io::Error, host: &str, socket: SocketAddr) -> String {
    // Vanilla shows Java's message, e.g. "Connection refused: localhost/127.0.0.1:25565".
    match e.kind() {
        // Java writes the host before the slash only when it is a name.
        std::io::ErrorKind::ConnectionRefused if host.parse::<IpAddr>().is_ok() => {
            format!("Connection refused: /{socket}")
        }
        std::io::ErrorKind::ConnectionRefused => {
            format!("Connection refused: {host}/{socket}")
        }
        _ => e.to_string(),
    }
}

/// Reads, decodes and handles packets, and carries out commands, until the end.
async fn drive(
    net: &mut Net<'_>,
    opened: &Opened,
    commands: &mut mpsc::UnboundedReceiver<Command>,
) -> Reason {
    let mut buf = vec![0u8; 64 * 1024];
    let mut deadline = Instant::now() + READ_TIMEOUT;
    // The game thread is far behind: what has come waits, and nothing more is read.
    let mut held = false;
    loop {
        if std::mem::replace(&mut held, net.events.held()) && !held {
            // The server couldn't send while it was held back.
            deadline = Instant::now() + READ_TIMEOUT;
        }
        while !net.paused && !held {
            match net.transport.next_packet() {
                Ok(Some(p)) => {
                    if let Err(r) = net.packet(opened, &p).await {
                        return r;
                    }
                    held = net.events.held();
                }
                Ok(None) => break,
                Err(e) => return Reason::Local(Local::Protocol(e.to_string())),
            }
        }
        let reading = !net.paused && !held;
        tokio::select! {
            biased;
            command = commands.recv() => match command {
                Some(Command::Send(p)) => {
                    if let Err(r) = net.send(&p).await {
                        return r;
                    }
                }
                Some(Command::Switch { to, ack }) => {
                    if !net.paused || net.state == State::Login {
                        return Reason::Local(Local::Protocol("protocol switch without a terminal packet".into()));
                    }
                    if let Err(r) = net.send(&ack).await {
                        return r;
                    }
                    net.state = State::After(to);
                    net.paused = false;
                    deadline = Instant::now() + READ_TIMEOUT;
                }
                Some(Command::ReadSections { biome_bits }) => net.biome_bits = Some(biome_bits),
                Some(Command::Close) | None => return Reason::Local(Local::Closed),
            },
            // (Looked at again when there is room, or at any command before.)
            () = net.events.room(), if held => {}
            n = net.read.read(&mut buf), if reading => match n {
                Ok(0) => return Reason::Local(Local::EndOfStream),
                Ok(n) => {
                    net.traffic.bytes.fetch_add(n as u32, Ordering::Relaxed);
                    net.transport.receive(&buf[..n]);
                    deadline = Instant::now() + READ_TIMEOUT;
                }
                Err(e) => return Reason::Local(Local::Io(e.to_string())),
            },
            _ = tokio::time::sleep_until(deadline), if reading => {
                return Reason::Local(Local::TimedOut);
            }
        }
    }
}

#[cfg(test)]
mod tests;
