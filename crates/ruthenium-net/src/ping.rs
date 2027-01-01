//! The server list's status ping (`multiplayer/ServerStatusPinger.java`), run on a
//! background thread so the menus never wait on the network.
//!
//! Per server: resolve the address ([`crate::resolve`]); connect; send the handshake
//! (protocol version, the host and port **as typed**, before any SRV redirect, and the
//! status intent) and a status request; read the status response; send a ping request
//! and time the pong. Each step reports as it happens, so the list can show the status
//! before the latency arrives. A second status response is refused, as vanilla does. A
//! server that hangs up between its status and the pong keeps the status it gave
//! (`success` in `ServerStatusPinger.java`).
//!
//! Only [`AT_ONCE`] servers are asked at a time (vanilla's pool has five threads): a home
//! router drops or refuses lookups when hundreds arrive together, and a network
//! with many of the list's servers drops connections, so live servers looked dead. A
//! server slow to answer gives its slot up after [`SLOT_TIME`], so dead ones do not hold
//! up the rest.
//!
//! When the status ping fails after the server was connected to, the legacy ping (`0xFE`, the
//! server list ping of 1.4 to 1.6, `LegacyServerPinger.java`) is tried on the same
//! address, as vanilla does; servers that still answer it report their version, message
//! and player count.

use std::sync::Arc;
use std::sync::mpsc as std_mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ruthenium_data::v26_3::packets::{handshake, status};
use ruthenium_data::v26_3::version::PROTOCOL_VERSION;
use ruthenium_protocol::status::{MAX_RESPONSE, ServerStatus};
use ruthenium_protocol::wire::{self, Reader, WireError};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio::task::JoinSet;

use crate::address::ServerAddress;
use crate::resolve::Resolver;

/// Netty's default connect timeout and vanilla's read timeout (`Connection.java`).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a server may take over a whole exchange once connected, however it splits its
/// answers up. Vanilla has no such end, and a server that sends a byte now and then keeps
/// it waiting for ever. A ping waits for two answers, and each may take [`READ_TIMEOUT`].
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(60);
/// How many servers are asked at the same time: all that show in most windows. Vanilla
/// asks five (`ServerSelectionList.THREAD_POOL`). Each has two lookups under way at once;
/// with 32 servers, a router that takes 50 lookups at a time refused most of them.
pub const AT_ONCE: usize = 16;
/// How long a server that hasn't answered counts as one of them.
const SLOT_TIME: Duration = Duration::from_secs(3);
/// The handshake's intent for a status query (`ClientIntent.STATUS`).
const INTENT_STATUS: i32 = 1;
/// The handshake's host field limit (`ClientIntentionPacket`).
const MAX_HOST: usize = 255;

/// What a ping reports, in order: `Status` then `Pong` or `NoPong`; or `Failed`, and then
/// maybe `Legacy`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PingEvent {
    Status(ServerStatus),
    /// Milliseconds from the ping request to the pong.
    Pong(u64),
    /// The server gave its status, but hung up (or fell silent) before the pong.
    NoPong,
    Failed(PingError),
    /// The server answered the legacy ping.
    Legacy(LegacyStatus),
}

/// A legacy ping's answer (`LegacyServerPinger.Output`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyStatus {
    pub protocol: i32,
    pub version: String,
    /// The message, with legacy `§` codes.
    pub motd: String,
    pub players: i32,
    pub max_players: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PingError {
    /// The host does not resolve.
    UnknownHost,
    /// Connecting, or the exchange, failed.
    Connection(String),
}

impl std::fmt::Display for PingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PingError::UnknownHost => f.write_str("unknown host"),
            PingError::Connection(e) => f.write_str(e),
        }
    }
}

enum Command {
    Ping {
        id: u64,
        address: String,
        slot: OwnedSemaphorePermit,
    },
    CancelAll,
}

/// Pings on a background thread. Dropping it stops every ping in flight.
pub struct Pinger {
    commands: mpsc::UnboundedSender<Command>,
    events: std_mpsc::Receiver<(u64, PingEvent)>,
    slots: Arc<Semaphore>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Pinger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pinger").finish_non_exhaustive()
    }
}

impl Pinger {
    pub fn new() -> std::io::Result<Pinger> {
        let (commands, mut rx) = mpsc::unbounded_channel::<Command>();
        let (tx, events) = std_mpsc::channel();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let thread = std::thread::Builder::new()
            .name("server pinger".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let resolver = Arc::new(Resolver::for_pings());
                    let mut tasks = JoinSet::new();
                    loop {
                        tokio::select! {
                            command = rx.recv() => match command {
                                Some(Command::Ping { id, address, slot }) => {
                                    let (resolver, tx) = (resolver.clone(), tx.clone());
                                    tasks.spawn(async move {
                                        // Dropped with the first event.
                                        let (waiting, answered) = oneshot::channel::<()>();
                                        let mut waiting = Some(waiting);
                                        let ping = ping(&resolver, &address, move |e| {
                                            let _ = tx.send((id, e));
                                            drop(waiting.take());
                                        });
                                        let give_up_slot = async {
                                            let _ =
                                                tokio::time::timeout(SLOT_TIME, answered).await;
                                            drop(slot);
                                        };
                                        tokio::join!(ping, give_up_slot);
                                    });
                                }
                                Some(Command::CancelAll) => tasks.abort_all(),
                                None => break,
                            },
                            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                        }
                    }
                });
                // Blocking lookups still running are left to finish on their own.
                runtime.shutdown_background();
            })?;
        Ok(Pinger {
            commands,
            events,
            slots: Arc::new(Semaphore::new(AT_ONCE)),
            thread: Some(thread),
        })
    }

    /// Starts pinging `address` (as typed); its events come back under `id`. False, and
    /// nothing is started, while [`AT_ONCE`] others are being asked: try again later.
    #[must_use]
    pub fn ping(&self, id: u64, address: &str) -> bool {
        let Ok(slot) = self.slots.clone().try_acquire_owned() else {
            return false;
        };
        let _ = self.commands.send(Command::Ping {
            id,
            address: address.to_owned(),
            slot,
        });
        true
    }

    /// Stops every ping in flight; their remaining events never arrive.
    pub fn cancel_all(&self) {
        let _ = self.commands.send(Command::CancelAll);
        while self.events.try_recv().is_ok() {}
    }

    /// The events that arrived since the last call, oldest first.
    pub fn poll(&self) -> impl Iterator<Item = (u64, PingEvent)> + '_ {
        self.events.try_iter()
    }
}

impl Drop for Pinger {
    fn drop(&mut self) {
        let (closed, _) = mpsc::unbounded_channel();
        drop(std::mem::replace(&mut self.commands, closed));
        // The thread ends as soon as it sees the channel close; don't wait for it.
        drop(self.thread.take());
    }
}

async fn ping(resolver: &Resolver, input: &str, mut report: impl FnMut(PingEvent)) {
    let address = ServerAddress::parse(input);
    match resolver.resolve(&address).await {
        Some(socket) => ask(|| connect(socket), &address, report).await,
        None => report(PingEvent::Failed(PingError::UnknownHost)),
    }
}

/// Runs an exchange for [`EXCHANGE_TIMEOUT`] at most.
async fn in_time<T>(exchange: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::time::timeout(EXCHANGE_TIMEOUT, exchange)
        .await
        .map_err(|_| "timed out".to_owned())?
}

/// Pings the server that `connect` opens a connection to.
async fn ask<S: AsyncRead + AsyncWrite + Unpin, C: Future<Output = Result<S, String>>>(
    connect: impl Fn() -> C,
    address: &ServerAddress,
    mut report: impl FnMut(PingEvent),
) {
    // (No legacy ping for a server that can't be connected to, as in vanilla.)
    let stream = match connect().await {
        Ok(s) => s,
        Err(e) => {
            report(PingEvent::Failed(PingError::Connection(e)));
            return;
        }
    };
    let mut answered = false;
    let done = in_time(exchange(stream, address, |e| {
        answered = true;
        report(e);
    }))
    .await;
    let Err(e) = done else { return };
    if answered {
        report(PingEvent::NoPong);
    } else {
        report(PingEvent::Failed(PingError::Connection(e)));
        if let Ok(stream) = connect().await
            && let Ok(Some(legacy)) = in_time(legacy_ping(stream, address)).await
        {
            report(PingEvent::Legacy(legacy));
        }
    }
}

/// The legacy ping's request: `0xFE 0x01`, then a plugin message (`0xFA`) on
/// `MC|PingHost` with protocol 127, the host and the port.
fn legacy_request(host: &str, port: u16) -> Vec<u8> {
    fn string(out: &mut Vec<u8>, s: &str) {
        let units: Vec<u16> = s.encode_utf16().collect();
        out.extend_from_slice(&(units.len() as u16).to_be_bytes());
        out.extend(units.iter().flat_map(|u| u.to_be_bytes()));
    }
    let mut payload = vec![127];
    string(&mut payload, host);
    payload.extend_from_slice(&i32::from(port).to_be_bytes());
    let mut out = vec![0xFE, 0x01, 0xFA];
    string(&mut out, "MC|PingHost");
    out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    out.extend(payload);
    out
}

/// Reads a legacy answer: `0xFF`, then a string (UTF-16 units, counted) of six fields
/// split by NUL, the first `§1`. `None` until `bytes` holds all of it; `Some(None)` for
/// an answer of another kind.
fn legacy_answer(bytes: &[u8]) -> Option<Option<LegacyStatus>> {
    let (&first, rest) = bytes.split_first()?;
    if first != 0xFF {
        return Some(None);
    }
    let count = i16::from_be_bytes([*rest.first()?, *rest.get(1)?]);
    let Ok(count) = usize::try_from(count) else {
        return Some(None);
    };
    let body = rest.get(2..2 + 2 * count)?;
    let units: Vec<u16> = body
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_be_bytes(*c))
        .collect();
    let text = String::from_utf16_lossy(&units);
    let parts: Vec<&str> = text.splitn(6, '\0').collect();
    if parts.len() < 6 || parts[0] != "§1" {
        return Some(None);
    }
    let int = |s: &str, default| s.parse().unwrap_or(default);
    Some(Some(LegacyStatus {
        protocol: int(parts[1], 0),
        version: parts[2].to_owned(),
        motd: parts[3].to_owned(),
        players: int(parts[4], -1),
        max_players: int(parts[5], -1),
    }))
}

async fn connect(socket: std::net::SocketAddr) -> Result<TcpStream, String> {
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(socket))
        .await
        .map_err(|_| "connection timed out".to_owned())?
        .map_err(|e| e.to_string())?;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

/// The legacy ping: what the server answers, if it answers in kind.
async fn legacy_ping(
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
    address: &ServerAddress,
) -> Result<Option<LegacyStatus>, String> {
    stream
        .write_all(&legacy_request(&address.host_ascii(), address.port()))
        .await
        .map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    loop {
        if let Some(answer) = legacy_answer(&buf) {
            return Ok(answer);
        }
        let mut chunk = [0u8; 4096];
        let n = tokio::time::timeout(READ_TIMEOUT, stream.read(&mut chunk))
            .await
            .map_err(|_| "timed out".to_owned())?
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

async fn exchange(
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
    address: &ServerAddress,
    mut report: impl FnMut(PingEvent),
) -> Result<(), String> {
    let mut host = address.host_ascii();
    if host.encode_utf16().count() > MAX_HOST {
        host = host.chars().take(MAX_HOST).collect();
    }
    let mut out = handshake_packet(&host, address.port());
    out.extend(wire::frame(status::Serverbound::StatusRequest.id(), &[]));
    stream.write_all(&out).await.map_err(|e| e.to_string())?;

    let mut buf = Vec::with_capacity(4096);
    let mut started: Option<Instant> = None;
    loop {
        let frame = next_frame(&mut stream, &mut buf).await?;
        let mut r = Reader::new(&frame);
        let id = r.varint().map_err(wire_error)?;
        match status::Clientbound::from_id(id as u32) {
            Some(status::Clientbound::StatusResponse) if started.is_none() => {
                let json = r.string(MAX_RESPONSE).map_err(wire_error)?;
                report(PingEvent::Status(ServerStatus::parse(json)?));
                let now = Instant::now();
                started = Some(now);
                let millis = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as i64);
                let request =
                    wire::frame(status::Serverbound::PingRequest.id(), &millis.to_be_bytes());
                stream
                    .write_all(&request)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            Some(status::Clientbound::StatusResponse) => {
                return Err("unrequested status response".into());
            }
            Some(status::Clientbound::PongResponse) => {
                let Some(t) = started else {
                    return Err("pong before the status".into());
                };
                report(PingEvent::Pong(t.elapsed().as_millis() as u64));
                return Ok(());
            }
            None => return Err(format!("unknown status packet {id}")),
        }
    }
}

fn wire_error(e: WireError) -> String {
    format!("bad packet: {e}")
}

fn handshake_packet(host: &str, port: u16) -> Vec<u8> {
    let mut body = Vec::with_capacity(host.len() + 10);
    wire::write_varint(&mut body, PROTOCOL_VERSION);
    wire::write_string(&mut body, host);
    body.extend_from_slice(&port.to_be_bytes());
    wire::write_varint(&mut body, INTENT_STATUS);
    wire::frame(handshake::Serverbound::Intention.id(), &body)
}

/// Reads until `buf` starts with a whole frame, then takes it off.
async fn next_frame(
    stream: &mut (impl AsyncRead + Unpin),
    buf: &mut Vec<u8>,
) -> Result<Vec<u8>, String> {
    loop {
        if let Some((frame, used)) = wire::split_frame(buf).map_err(wire_error)? {
            let frame = frame.to_vec();
            buf.drain(..used);
            return Ok(frame);
        }
        let mut chunk = [0u8; 8192];
        let n = tokio::time::timeout(READ_TIMEOUT, stream.read(&mut chunk))
            .await
            .map_err(|_| "timed out".to_owned())?
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("disconnected".into());
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::DuplexStream;
    use tokio::net::TcpListener;

    #[test]
    fn handshake_layout() {
        let p = handshake_packet("localhost", 25565);
        // length, id 0, protocol 777 (0x89 0x06), "localhost", 0x63DD, intent 1.
        let mut want = vec![0x00, 0x89, 0x06, 9];
        want.extend_from_slice(b"localhost");
        want.extend_from_slice(&[0x63, 0xDD, 0x01]);
        assert_eq!(p[0] as usize, want.len());
        assert_eq!(&p[1..], want.as_slice());
    }

    /// A fake server: checks the handshake, answers status and ping.
    async fn serve(listener: TcpListener, json: &'static str) {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut buf = Vec::new();
        let hs = next_frame(&mut s, &mut buf).await.unwrap();
        let mut r = Reader::new(&hs);
        assert_eq!(r.varint().unwrap(), 0);
        assert_eq!(r.varint().unwrap(), PROTOCOL_VERSION);
        assert_eq!(r.string(255).unwrap(), "127.0.0.1");
        let req = next_frame(&mut s, &mut buf).await.unwrap();
        assert_eq!(req, [0]);
        let mut body = Vec::new();
        wire::write_string(&mut body, json);
        s.write_all(&wire::frame(0, &body)).await.unwrap();
        let ping = next_frame(&mut s, &mut buf).await.unwrap();
        assert_eq!((ping[0], ping.len()), (1, 9));
        s.write_all(&wire::frame(1, &ping[1..])).await.unwrap();
    }

    #[test]
    fn pings_a_local_server() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let listener = rt.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let port = listener.local_addr().unwrap().port();
        rt.spawn(serve(
            listener,
            r#"{"description":"Hi","players":{"max":5,"online":1}}"#,
        ));
        let pinger = Pinger::new().unwrap();
        assert!(pinger.ping(7, &format!("127.0.0.1:{port}")));
        let mut got = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while got.len() < 2 && Instant::now() < deadline {
            rt.block_on(async { tokio::time::sleep(Duration::from_millis(5)).await });
            got.extend(pinger.poll());
        }
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(matches!(&got[0], (7, PingEvent::Status(s)) if s.description.plain() == "Hi"));
        assert!(matches!(got[1], (7, PingEvent::Pong(_))));
    }

    /// The events of a ping, how long it took, and the server's ends of its connections as
    /// `serve` gets them. In memory, on a clock that jumps to the next thing to happen.
    async fn asked<F: Future<Output = ()>>(
        serve: impl FnOnce(mpsc::UnboundedReceiver<DuplexStream>) -> F,
    ) -> (Vec<PingEvent>, Duration) {
        let (tx, connections) = mpsc::unbounded_channel();
        let connect = || async {
            let (ours, theirs) = tokio::io::duplex(4096);
            tx.send(theirs).map_err(|e| e.to_string())?;
            Ok(ours)
        };
        let address = ServerAddress::parse("127.0.0.1");
        let mut got = Vec::new();
        let start = tokio::time::Instant::now();
        tokio::select! {
            biased;
            () = ask(connect, &address, |e| got.push(e)) => {}
            () = async { tokio::join!(serve(connections), tokio::time::sleep(HOUR)); } => {
                panic!("the ping goes on");
            }
        }
        (got, start.elapsed())
    }

    const HOUR: Duration = Duration::from_secs(3600);

    /// Sends `start`, then a byte every 20 seconds for as long as it is read.
    async fn trickle(mut s: DuplexStream, start: &[u8]) {
        let mut more = s.write_all(start).await;
        while more.is_ok() {
            tokio::time::sleep(Duration::from_secs(20)).await;
            more = s.write_all(&[0]).await;
        }
    }

    /// A server that keeps sending, but never a whole answer, is given up on, in the
    /// status ping as in the legacy one.
    #[tokio::test(start_paused = true)]
    async fn a_trickling_server_is_given_up_on() {
        let (got, took) = asked(async |mut connections| {
            let status = connections.recv().await.unwrap();
            let legacy = async {
                // An answer of 4096 units.
                trickle(connections.recv().await.unwrap(), &[0xFF, 0x10, 0]).await;
            };
            // A frame of 1000 bytes.
            tokio::join!(trickle(status, &[0xE8, 0x07, 0]), legacy);
        })
        .await;
        let timed_out = PingError::Connection("timed out".into());
        assert_eq!(got, [PingEvent::Failed(timed_out)]);
        assert_eq!(took.as_secs(), 2 * EXCHANGE_TIMEOUT.as_secs());
    }

    /// One that takes almost the read timeout for each answer still gets there.
    #[tokio::test(start_paused = true)]
    async fn a_slow_server_has_time_for_both_answers() {
        let (got, _) = asked(async |mut connections| {
            let mut s = connections.recv().await.unwrap();
            let mut buf = Vec::new();
            next_frame(&mut s, &mut buf).await.unwrap();
            next_frame(&mut s, &mut buf).await.unwrap();
            tokio::time::sleep(Duration::from_secs(29)).await;
            let mut body = Vec::new();
            wire::write_string(&mut body, r#"{"description":"Hi"}"#);
            s.write_all(&wire::frame(0, &body)).await.unwrap();
            let ping = next_frame(&mut s, &mut buf).await.unwrap();
            tokio::time::sleep(Duration::from_secs(29)).await;
            s.write_all(&wire::frame(1, &ping[1..])).await.unwrap();
        })
        .await;
        assert!(
            matches!(got[..], [PingEvent::Status(_), PingEvent::Pong(_)]),
            "{got:?}"
        );
    }

    /// The events of `pinger` until `n` came or ten seconds passed.
    fn events(pinger: &Pinger, n: usize) -> Vec<(u64, PingEvent)> {
        let mut got = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while got.len() < n && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            got.extend(pinger.poll());
        }
        got
    }

    /// A server that hangs up after its status keeps it: no failure, and no legacy ping.
    #[test]
    fn a_status_without_a_pong_is_no_failure() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let listener = rt.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let port = listener.local_addr().unwrap().port();
        let again = rt.spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            next_frame(&mut s, &mut buf).await.unwrap();
            next_frame(&mut s, &mut buf).await.unwrap();
            let mut body = Vec::new();
            wire::write_string(&mut body, r#"{"description":"Hi"}"#);
            s.write_all(&wire::frame(0, &body)).await.unwrap();
            // (The ping request is read, so that closing doesn't reset the connection.)
            next_frame(&mut s, &mut buf).await.unwrap();
            drop(s);
            tokio::time::timeout(Duration::from_millis(300), listener.accept())
                .await
                .is_ok()
        });
        let pinger = Pinger::new().unwrap();
        assert!(pinger.ping(1, &format!("127.0.0.1:{port}")));
        let got = events(&pinger, 2);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(matches!(got[0], (1, PingEvent::Status(_))), "{got:?}");
        assert_eq!(got[1], (1, PingEvent::NoPong));
        assert!(!rt.block_on(again).unwrap(), "it was pinged again");
        assert_eq!(pinger.poll().count(), 0);
    }

    /// The status makes room for another server, though the pong is still awaited.
    #[test]
    fn a_status_makes_room_before_the_pong() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let listener = rt.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (send_status, go) = oneshot::channel::<()>();
        rt.spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let _ = go.await;
            let mut body = Vec::new();
            wire::write_string(&mut body, r#"{"description":"Hi"}"#);
            s.write_all(&wire::frame(0, &body)).await.unwrap();
            // Open and silent from here on.
            std::future::pending::<()>().await;
        });
        let pinger = Pinger::new().unwrap();
        assert!(pinger.ping(1, &format!("127.0.0.1:{port}")));
        assert_eq!(pinger.slots.available_permits(), AT_ONCE - 1);
        let _ = send_status.send(());
        let got = events(&pinger, 1);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(matches!(got[0], (1, PingEvent::Status(_))), "{got:?}");
        let start = Instant::now();
        while pinger.slots.available_permits() < AT_ONCE && start.elapsed() < SLOT_TIME / 2 {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(pinger.slots.available_permits(), AT_ONCE);
        assert_eq!(pinger.poll().count(), 0, "the ping goes on");
    }

    /// No more than [`AT_ONCE`] servers are asked together; an answer, a cancel and time
    /// passing each make room for others.
    #[test]
    fn few_servers_are_asked_at_once() {
        // Connects (the system's backlog) and never answers.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let silent = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
        let pinger = Pinger::new().unwrap();
        let fill = |from: u64| {
            (from..from + 20)
                .filter(|&i| pinger.ping(i, &silent))
                .count()
        };
        let room_within = |time: Duration| {
            let start = Instant::now();
            while pinger.slots.available_permits() < AT_ONCE && start.elapsed() < time {
                std::thread::sleep(Duration::from_millis(5));
            }
            (pinger.slots.available_permits(), start.elapsed())
        };
        assert_eq!(fill(0), AT_ONCE);
        // Cancelled: room at once.
        pinger.cancel_all();
        let (room, took) = room_within(Duration::from_secs(2));
        assert_eq!(room, AT_ONCE);
        assert!(took < SLOT_TIME / 2, "{took:?}");
        // Silent: room after a while, with the pings still under way.
        assert_eq!(fill(100), AT_ONCE);
        assert_eq!(room_within(SLOT_TIME * 3).0, AT_ONCE);
        assert_eq!(pinger.poll().count(), 0, "none of them ended");
        // Answered (here refused): room at once.
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let refused = format!("127.0.0.1:{closed}");
        for i in 0..AT_ONCE as u64 {
            assert!(pinger.ping(200 + i, &refused));
        }
        assert_eq!(events(&pinger, AT_ONCE).len(), AT_ONCE);
        let (room, took) = room_within(Duration::from_secs(2));
        assert_eq!(room, AT_ONCE);
        assert!(took < SLOT_TIME / 2, "{took:?}");
    }

    #[test]
    fn legacy_request_layout() {
        let r = legacy_request("ab", 25565);
        let mut want = vec![0xFE, 0x01, 0xFA, 0, 11];
        for c in "MC|PingHost".encode_utf16() {
            want.extend_from_slice(&c.to_be_bytes());
        }
        // Payload: protocol 127, "ab" (2 units), port as an int.
        want.extend_from_slice(&[
            0,
            1 + 2 + 4 + 4,
            127,
            0,
            2,
            0,
            b'a',
            0,
            b'b',
            0,
            0,
            0x63,
            0xDD,
        ]);
        assert_eq!(r, want);
    }

    fn legacy_bytes(text: &str) -> Vec<u8> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut out = vec![0xFF];
        out.extend_from_slice(&(units.len() as u16).to_be_bytes());
        out.extend(units.iter().flat_map(|u| u.to_be_bytes()));
        out
    }

    #[test]
    fn legacy_answers() {
        let b = legacy_bytes("§1\x00127\x001.6.4\x00§aHi \u{1F600}\x0012\x00x");
        assert_eq!(legacy_answer(&b[..b.len() - 1]), None, "not all there yet");
        assert_eq!(
            legacy_answer(&b),
            Some(Some(LegacyStatus {
                protocol: 127,
                version: "1.6.4".into(),
                motd: "§aHi \u{1F600}".into(),
                players: 12,
                max_players: -1,
            }))
        );
        // Pre-1.4 answers, other packets, too few fields: nothing.
        assert_eq!(legacy_answer(&legacy_bytes("A server§0§20")), Some(None));
        assert_eq!(legacy_answer(&[0x00, 1, 2]), Some(None));
        assert_eq!(
            legacy_answer(&legacy_bytes("§2\x0074\x00v\x00m\x001\x002")),
            Some(None)
        );
        assert_eq!(legacy_answer(&legacy_bytes("§1\x00127\x00v")), Some(None));
        // The sixth field keeps any further NULs.
        let b = legacy_bytes("§1\x00x\x00v\x00m\x001\x002\x00extra");
        assert_eq!(legacy_answer(&b).unwrap().unwrap().max_players, -1);
        assert_eq!(
            legacy_answer(&[0xFF, 0xFF, 0xFF]),
            Some(None),
            "negative length"
        );
    }

    /// A pre-1.7 server: it closes on the modern handshake and answers the legacy ping.
    #[test]
    fn falls_back_to_the_legacy_ping() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let listener = rt.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let port = listener.local_addr().unwrap().port();
        rt.spawn(async move {
            // The status ping: refused by closing.
            let (s, _) = listener.accept().await.unwrap();
            drop(s);
            // The legacy ping, read whole before the answer: a socket closed with bytes
            // unread is reset, and on Windows a reset throws away what the other side
            // had received and not yet read, the answer with it.
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; legacy_request("127.0.0.1", port).len()];
            s.read_exact(&mut buf).await.unwrap();
            assert_eq!(buf, legacy_request("127.0.0.1", port));
            s.write_all(&legacy_bytes(
                "§1\x0074\x001.6.4\x00Old §cserver\x003\x0020",
            ))
            .await
            .unwrap();
        });
        let pinger = Pinger::new().unwrap();
        assert!(pinger.ping(3, &format!("127.0.0.1:{port}")));
        let mut got = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while got.len() < 2 && Instant::now() < deadline {
            rt.block_on(async { tokio::time::sleep(Duration::from_millis(5)).await });
            got.extend(pinger.poll());
        }
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(matches!(got[0], (3, PingEvent::Failed(_))), "{got:?}");
        assert_eq!(
            got[1],
            (
                3,
                PingEvent::Legacy(LegacyStatus {
                    protocol: 74,
                    version: "1.6.4".into(),
                    motd: "Old §cserver".into(),
                    players: 3,
                    max_players: 20,
                })
            )
        );
    }

    #[test]
    fn reports_refused_connections() {
        let pinger = Pinger::new().unwrap();
        // Bind and drop a listener to find a port nothing listens on.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert!(pinger.ping(1, &format!("127.0.0.1:{port}")));
        assert!(pinger.ping(2, "this-host-does-not-exist.invalid:1"));
        let mut got = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while got.len() < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            got.extend(pinger.poll());
        }
        got.sort_by_key(|(id, _)| *id);
        assert!(
            matches!(&got[0], (1, PingEvent::Failed(PingError::Connection(_)))),
            "{got:?}"
        );
        assert_eq!(got[1], (2, PingEvent::Failed(PingError::UnknownHost)));
    }
}
