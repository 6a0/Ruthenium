//! A fake server on a local port plays the server's side.

use super::*;
use rsa::pkcs8::{DecodePrivateKey, EncodePublicKey};
use ruthenium_protocol::nbt::Compound;
use ruthenium_protocol::packets::{KnownPack, configuration as cfg};
use ruthenium_protocol::wire;
use tokio::net::TcpListener;

/// A 1024-bit key, as vanilla servers use (PKCS#8 DER).
const PRIVATE_KEY: &[&str] = &[
    "30820276020100300d06092a864886f70d0101010500048202603082025c02010002818100c5cbe01fd3ffba1de62496",
    "612571bdfb3f75f71b6b1908c1d8060e3864d23ca992e7b034d3a03a4c342c8ead54f823e3fdb8b52e5f35d30cfddfc6",
    "0bd116c970ea612f547093f3a12c2003f3cc5accc10fc1630d6cf398ed965d106ecb48a8c4cc476c3e91ae5cba8d6ed6",
    "4df708f8265ce26e887ac7dbb61fbfc4b9c9cf01a302030100010281804abb19a5ccda4cbe692a9faa7a943bdc4680d2",
    "690890bfcf45481c6d5022628b0b17006b251ddf88d519949a8684ee4280a51dc7346fc89a9afcc5fdc6f4de0c6200d0",
    "7bd54601bd9bdf00b9b0f184c0aee1d2dbbb1e0198e352ff803cf4d8d52c91200f15401130d42ba8add2f28116769e07",
    "4a5e5115c01b185dccef9e6e11024100f1069b5e1fad6449acc51230723009a7d295bdb04941e8a337178edf20d7b4ab",
    "d0da47af6653a2314a2bcab60bbd617a12dc29cc951b483f851cfdc5976469eb024100d215ba034343ee0a0856ab1461",
    "91465bc0a2496cd583b6fb184154bd69115f8495ab1b7ac728bf0393eba46d70d1675f86bd499ec18ba80e692b82677d",
    "c8612902407308f3386e280478816421754bda8f913099d54a00fcdafaa33db42bdc71f74215d1486b778c2d1a174b65",
    "5993aad48e3dd8247f071f59512fc8117aaff1f5f7024100831543675dc538f5d1962251293fb822efe352e531a469bb",
    "eaba78e166798c9bf1b73e0231da5eb520cadb61de0f0aed33e94fd25af984f6d8f06901a21e316102405b575f2177c5",
    "734f6c7b7d6d1260056cb3bc6c1a67f56381a71610be19a30a64dec51d91abeeb3c77354f3519a00d7a9b893abab29eb",
    "09487ce947658c89b0a5",
];

fn private_key() -> rsa::PrivateKey {
    let hex: String = PRIVATE_KEY.concat();
    let der: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    rsa::PrivateKey::from_pkcs8_der(&der).unwrap()
}

/// The server's end of a connection.
struct Server {
    stream: TcpStream,
    transport: Transport,
}

impl Server {
    async fn accept(listener: &TcpListener) -> Server {
        let (stream, _) = listener.accept().await.unwrap();
        Server {
            stream,
            transport: Transport::new(),
        }
    }

    /// The next packet: id and body.
    async fn recv(&mut self) -> (u32, Vec<u8>) {
        self.try_recv()
            .await
            .expect("the client closed the connection")
    }

    /// The next packet, or `None` if the client closes the connection.
    async fn try_recv(&mut self) -> Option<(u32, Vec<u8>)> {
        loop {
            if let Some(p) = self.transport.next_packet().unwrap() {
                let mut r = Reader::new(&p);
                let id = r.varint().unwrap() as u32;
                return Some((id, r.rest().to_vec()));
            }
            let mut buf = [0u8; 4096];
            let n = self.stream.read(&mut buf).await.unwrap_or(0);
            if n == 0 {
                return None;
            }
            self.transport.receive(&buf[..n]);
        }
    }

    async fn send(&mut self, id: u32, body: impl FnOnce(&mut Vec<u8>)) {
        let p = wire::packet(id, body);
        let bytes = self.transport.encode(&p).unwrap();
        self.stream.write_all(&bytes).await.unwrap();
    }

    /// Reads the handshake and the hello, checks them, and returns the player's name.
    async fn opening(&mut self, port: u16) -> String {
        let (id, body) = self.recv().await;
        assert_eq!(id, 0);
        let mut r = Reader::new(&body);
        assert_eq!(r.varint().unwrap(), PROTOCOL_VERSION);
        assert_eq!(r.string(255).unwrap(), "127.0.0.1");
        assert_eq!(r.u16().unwrap(), port);
        assert_eq!(r.varint().unwrap(), 2);
        let (id, body) = self.recv().await;
        assert_eq!(id, 0);
        let mut r = Reader::new(&body);
        let name = r.string(16).unwrap().to_owned();
        assert_eq!(r.uuid().unwrap(), crypt::offline_uuid(&name));
        name
    }

    /// Sends the login's end and checks the client's acknowledgement, brand and options.
    async fn finish_login(&mut self, name: &str) {
        self.send(2, |o| {
            wire::write_uuid(o, crypt::offline_uuid(name));
            wire::write_string(o, name);
            wire::write_varint(o, 0);
            wire::write_uuid(o, 42);
        })
        .await;
        assert_eq!(self.recv().await, (3, vec![]));
        let (id, body) = self.recv().await;
        assert_eq!(id, 2);
        let mut r = Reader::new(&body);
        assert_eq!(r.identifier().unwrap(), "minecraft:brand");
        assert_eq!(
            ruthenium_protocol::packets::read_brand(r.rest()).unwrap(),
            "ruthenium"
        );
        // No other channel message this early: a proxy would pass it on to a server
        // it may not have reached yet.
        assert_eq!(self.recv().await.0, 0, "client_information");
    }
}

fn options(port: u16, auth: Auth) -> ConnectOptions {
    ConnectOptions {
        address: ServerAddress::parse(&format!("127.0.0.1:{port}")),
        identity: Identity {
            name: "Dev".into(),
            id: crypt::offline_uuid("Dev"),
        },
        auth,
        brand: "ruthenium".into(),
        information: ClientInformation::default(),
        local_only: true,
        transfer: None,
    }
}

/// Runs `server` on a fresh local port and connects to it; returns the client's events
/// up to and including `Closed`, answering terminal packets as a game thread would.
fn session<F>(auth: Auth, server: impl FnOnce(TcpListener, u16) -> F) -> Vec<Event>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    session_with(|port| options(port, auth), server)
}

/// [`session`] with the options `make` gives for the server's port.
fn session_with<F>(
    make: impl FnOnce(u16) -> ConnectOptions,
    server: impl FnOnce(TcpListener, u16) -> F,
) -> Vec<Event>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    session_within(Limits::default(), make, server)
}

/// [`session_with`] with limits of the test's own.
fn session_within<F>(
    limits: Limits,
    make: impl FnOnce(u16) -> ConnectOptions,
    server: impl FnOnce(TcpListener, u16) -> F,
) -> Vec<Event>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let listener = rt.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    let done = rt.spawn(server(listener, port));
    let c = Connection::open_with(make(port), limits).unwrap();
    let mut got = Vec::new();
    loop {
        let e = c
            .events()
            .recv_timeout(Duration::from_secs(20))
            .expect("an event in time");
        match &e {
            Event::Configuration(cfg::Clientbound::Finish) => {
                // As the game thread does: chunks are read at the biome width.
                c.read_sections(TEST_BIOME_BITS);
                c.switch(Protocol::Play, cfg::finish_configuration());
            }
            Event::Configuration(cfg::Clientbound::Common(Common::Ping { id })) => {
                c.send(cfg::pong(*id));
            }
            Event::Play(play::Clientbound::StartConfiguration) => {
                c.switch(Protocol::Configuration, play::configuration_acknowledged());
            }
            _ => {}
        }
        let end = matches!(e, Event::Closed(_));
        got.push(e);
        if end {
            break;
        }
    }
    rt.block_on(done).unwrap();
    got
}

/// The biome palette width [`session`] has chunks read at.
const TEST_BIOME_BITS: u32 = 6;

fn closed(events: &[Event]) -> &Closed {
    match events.last() {
        Some(Event::Closed(c)) => c,
        other => panic!("{other:?}"),
    }
}

#[test]
fn offline_login_configuration_and_play() {
    let events = session(Auth::Offline, |listener, port| async move {
        let mut s = Server::accept(&listener).await;
        let name = s.opening(port).await;
        // Compression from here on, both ways.
        s.send(3, |o| wire::write_varint(o, 64)).await;
        s.transport.set_compression(64);
        s.finish_login(&name).await;
        // Configuration: known packs, a big registry (compressed), a keep-alive the
        // connection answers by itself, and a ping for the game thread.
        s.send(15, |o| {
            wire::write_varint(o, 1);
            for f in ["minecraft", "core", "26.3"] {
                wire::write_string(o, f);
            }
        })
        .await;
        s.send(7, |o| {
            wire::write_string(o, "minecraft:damage_type");
            wire::write_varint(o, 50);
            for i in 0..50 {
                wire::write_string(o, &format!("minecraft:type_{i}"));
                wire::write_bool(o, false);
            }
        })
        .await;
        s.send(4, |o| wire::write_i64(o, 77)).await;
        let (id, body) = s.recv().await;
        assert_eq!((id, body), (4, 77i64.to_be_bytes().to_vec()));
        s.send(5, |o| wire::write_i32(o, 9)).await;
        assert_eq!(s.recv().await, (5, 9i32.to_be_bytes().to_vec()));
        // Finish, and a play packet in the same write: the client must not read it as
        // a configuration packet.
        let mut both = s.transport.encode(&wire::packet(3, |_| {})).unwrap();
        both.extend(
            s.transport
                .encode(&wire::packet(45, |o| wire::write_i64(o, 5)))
                .unwrap(),
        );
        s.stream.write_all(&both).await.unwrap();
        assert_eq!(s.recv().await, (3, vec![]), "finish_configuration");
        // The play keep-alive, answered with the play id.
        assert_eq!(s.recv().await, (28, 5i64.to_be_bytes().to_vec()));
        // Back to configuration and out again.
        s.send(120, |_| {}).await;
        assert_eq!(s.recv().await, (16, vec![]), "configuration_acknowledged");
        s.send(3, |_| {}).await;
        assert_eq!(s.recv().await, (3, vec![]));
        let mut reason = Compound::new();
        reason.put("text", Tag::String("Bye".into()));
        s.send(32, |o| {
            ruthenium_protocol::nbt::write_network(o, &Tag::Compound(reason)).unwrap()
        })
        .await;
    });
    assert_eq!(events[0], Event::Stage(Stage::Connecting));
    assert!(events.contains(&Event::Stage(Stage::Joining)));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::LoggedIn { profile, .. } if profile.name == "Dev"))
    );
    assert!(
        events.contains(&Event::Configuration(cfg::Clientbound::SelectKnownPacks(
            vec![KnownPack::vanilla("core", "26.3")]
        )))
    );
    assert!(events.iter().any(|e| matches!(e,
        Event::Configuration(cfg::Clientbound::RegistryData { entries, .. }) if entries.len() == 50)));
    // Keep-alives never reach the game thread.
    assert!(!events.iter().any(|e| matches!(
        e,
        Event::Configuration(cfg::Clientbound::Common(Common::KeepAlive { .. }))
            | Event::Play(play::Clientbound::Common(Common::KeepAlive { .. }))
    )));
    let c = closed(&events);
    assert!(!c.during_login);
    assert!(matches!(&c.reason, Reason::Text(Tag::Compound(t)) if t.string("text") == Some("Bye")));
}

/// Logs in offline and goes straight through the configuration into play.
async fn into_play(listener: &TcpListener, port: u16) -> Server {
    let mut s = Server::accept(listener).await;
    let name = s.opening(port).await;
    s.finish_login(&name).await;
    s.send(3, |_| {}).await;
    assert_eq!(s.recv().await, (3, vec![]), "finish_configuration");
    s
}

use ruthenium_data::v26_3::packets::play as pl;

fn play_packet(s: &mut Server, id: pl::Clientbound, body: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    s.transport.encode(&wire::packet(id.id(), body)).unwrap()
}

/// A chunk's sections, and chunks' biomes, reach the game thread read, in a bundle or
/// not.
#[test]
fn chunk_sections_reach_the_game_thread_read() {
    use ruthenium_protocol::chunk::{BiomePlane, Biomes, BlockPlane, Sections};
    // Two sections: stone in biome 3, then air in biome 4.
    let mut data = Vec::new();
    for (count, state, biome) in [(4096_i16, 1, 3), (0, 0, 4)] {
        data.extend(count.to_be_bytes());
        data.extend(0_i16.to_be_bytes());
        data.push(0);
        wire::write_varint(&mut data, state);
        data.push(0);
        wire::write_varint(&mut data, biome);
    }
    let chunk = move |o: &mut Vec<u8>| {
        wire::write_i32(o, 2);
        wire::write_i32(o, -1);
        wire::write_varint(o, 0);
        wire::write_byte_array(o, &data);
        wire::write_varint(o, 0);
        // The light: four empty masks, no arrays.
        for _ in 0..6 {
            wire::write_varint(o, 0);
        }
    };
    let events = session(Auth::Offline, |l, port| async move {
        let mut s = into_play(&l, port).await;
        let mut all = play_packet(&mut s, pl::Clientbound::LevelChunkWithLight, chunk.clone());
        all.extend(play_packet(&mut s, pl::Clientbound::ChunksBiomes, |o| {
            wire::write_varint(o, 1);
            wire::write_i64(o, 2 | (-1_i64 << 32));
            wire::write_byte_array(o, &[0, 7]);
        }));
        all.extend(play_packet(
            &mut s,
            pl::Clientbound::BundleDelimiter,
            |_| {},
        ));
        all.extend(play_packet(
            &mut s,
            pl::Clientbound::LevelChunkWithLight,
            chunk,
        ));
        all.extend(play_packet(
            &mut s,
            pl::Clientbound::BundleDelimiter,
            |_| {},
        ));
        s.stream.write_all(&all).await.unwrap();
        s.send(pl::Clientbound::Disconnect.id(), |o| {
            ruthenium_protocol::nbt::write_network(o, &Tag::String("Bye".into())).unwrap()
        })
        .await;
    });
    let read = |p: &play::Clientbound| match p {
        play::Clientbound::LevelChunk {
            x: 2,
            z: -1,
            sections:
                Sections::Read {
                    biome_bits,
                    sections,
                    error: None,
                },
            ..
        } => {
            assert_eq!(*biome_bits, TEST_BIOME_BITS);
            assert_eq!(sections.len(), 2);
            assert_eq!(
                (
                    &sections[0].blocks,
                    &sections[0].biomes,
                    sections[0].non_air
                ),
                (&BlockPlane::Uniform(1), &BiomePlane::Uniform(3), 4096)
            );
            assert_eq!(
                (&sections[1].blocks, &sections[1].biomes),
                (&BlockPlane::Uniform(0), &BiomePlane::Uniform(4))
            );
            true
        }
        _ => false,
    };
    let play: Vec<&Event> = events
        .iter()
        .filter(|e| matches!(e, Event::Play(_) | Event::Bundle(_)))
        .collect();
    let [
        Event::Play(first),
        Event::Play(biomes),
        Event::Bundle(bundle),
    ] = &play[..]
    else {
        panic!("{play:?}");
    };
    assert!(read(first), "{first:?}");
    assert_eq!(
        *biomes,
        play::Clientbound::ChunksBiomes {
            chunks: vec![(
                2,
                -1,
                Biomes::Read {
                    biome_bits: TEST_BIOME_BITS,
                    biomes: vec![BiomePlane::Uniform(7)],
                    error: None,
                }
            )]
        }
    );
    assert!(matches!(&bundle[..], [p] if read(p)), "{bundle:?}");
}

#[test]
fn bundles_reach_the_game_thread_whole() {
    let events = session(Auth::Offline, |l, port| async move {
        let mut s = into_play(&l, port).await;
        // A ping before, then a bundle split across two writes with a pause between, a
        // keep-alive inside it, then a ping after.
        let mut first = play_packet(&mut s, pl::Clientbound::Ping, |o| wire::write_i32(o, 1));
        first.extend(play_packet(
            &mut s,
            pl::Clientbound::BundleDelimiter,
            |_| {},
        ));
        first.extend(play_packet(&mut s, pl::Clientbound::Ping, |o| {
            wire::write_i32(o, 2)
        }));
        first.extend(play_packet(&mut s, pl::Clientbound::KeepAlive, |o| {
            wire::write_i64(o, 9)
        }));
        s.stream.write_all(&first).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut second = play_packet(&mut s, pl::Clientbound::Ping, |o| wire::write_i32(o, 3));
        second.extend(play_packet(
            &mut s,
            pl::Clientbound::BundleDelimiter,
            |_| {},
        ));
        second.extend(play_packet(&mut s, pl::Clientbound::Ping, |o| {
            wire::write_i32(o, 4)
        }));
        // An empty bundle hands nothing on.
        second.extend(play_packet(
            &mut s,
            pl::Clientbound::BundleDelimiter,
            |_| {},
        ));
        second.extend(play_packet(
            &mut s,
            pl::Clientbound::BundleDelimiter,
            |_| {},
        ));
        s.stream.write_all(&second).await.unwrap();
        // The keep-alive is answered when the bundle closes.
        assert_eq!(s.recv().await, (28, 9i64.to_be_bytes().to_vec()));
        s.send(32, |o| {
            ruthenium_protocol::nbt::write_network(o, &Tag::String("Bye".into())).unwrap()
        })
        .await;
    });
    let ping = |id| play::Clientbound::Common(Common::Ping { id });
    let play: Vec<_> = events
        .iter()
        .filter(|e| matches!(e, Event::Play(_) | Event::Bundle(_)))
        .cloned()
        .collect();
    assert_eq!(
        play,
        [
            Event::Play(ping(1)),
            Event::Bundle(vec![ping(2), ping(3)]),
            Event::Play(ping(4)),
        ]
    );
}

/// The events of a play session in which the server sends `packets`.
fn bundle_ending(packets: Vec<(pl::Clientbound, Vec<u8>)>) -> Vec<Event> {
    session(Auth::Offline, |l, port| async move {
        let mut s = into_play(&l, port).await;
        let mut all = Vec::new();
        for (id, body) in packets {
            all.extend(play_packet(&mut s, id, |o| o.extend(body)));
        }
        s.stream.write_all(&all).await.unwrap();
        // Until the client gives up.
        while s.try_recv().await.is_some() {}
    })
}

#[test]
fn bundles_refuse_terminal_packets_and_hold_at_most_4096() {
    let delimiter = (pl::Clientbound::BundleDelimiter, vec![]);
    let ping = (pl::Clientbound::Ping, 1i32.to_be_bytes().to_vec());
    let protocol = |m: &str| Reason::Local(Local::Protocol(m.into()));
    let terminal = vec![
        delimiter.clone(),
        (pl::Clientbound::StartConfiguration, vec![]),
    ];
    assert_eq!(
        closed(&bundle_ending(terminal)).reason,
        protocol("Terminal message received in bundle")
    );
    let mut full = vec![delimiter.clone()];
    full.extend(std::iter::repeat_n(ping.clone(), 4096));
    full.push(delimiter.clone());
    full.push(ping.clone());
    full.extend([delimiter.clone(), ping.clone()]);
    full.extend(std::iter::repeat_n(ping.clone(), 4096));
    let events = bundle_ending(full);
    assert_eq!(
        closed(&events).reason,
        protocol("Too many packets in a bundle")
    );
    let bundles: Vec<usize> = events
        .iter()
        .filter_map(|e| match e {
            Event::Bundle(b) => Some(b.len()),
            _ => None,
        })
        .collect();
    assert_eq!(bundles, [4096], "a full bundle is still one");
}

#[test]
fn a_pong_is_handed_on_with_the_time_it_was_read_but_in_a_bundle() {
    let pong = |time: i64| (pl::Clientbound::PongResponse, time.to_be_bytes().to_vec());
    let delimiter = (pl::Clientbound::BundleDelimiter, vec![]);
    let before = std::time::Instant::now();
    // (A terminal packet in a bundle ends it.)
    let end = (pl::Clientbound::StartConfiguration, vec![]);
    let events = bundle_ending(vec![
        pong(7),
        delimiter.clone(),
        pong(8),
        delimiter.clone(),
        delimiter,
        end,
    ]);
    let after = std::time::Instant::now();
    let pongs: Vec<&Event> = events
        .iter()
        .filter(|e| matches!(e, Event::Pong { .. } | Event::Bundle(_)))
        .collect();
    let [Event::Pong { time: 7, read }, Event::Bundle(bundle)] = pongs.as_slice() else {
        panic!("{pongs:?}");
    };
    assert!(before <= *read && *read <= after);
    assert_eq!(bundle, &[play::Clientbound::PongResponse { time: 8 }]);
}

/// An encrypting server: hello, then the key packet, then everything encrypted.
async fn encrypting_server(listener: TcpListener, port: u16, authenticate: bool) -> Option<String> {
    let key = private_key();
    let public = key.to_public_key().to_public_key_der().unwrap().into_vec();
    let mut s = Server::accept(&listener).await;
    let name = s.opening(port).await;
    s.send(1, |o| {
        wire::write_string(o, "");
        wire::write_byte_array(o, &public);
        wire::write_byte_array(o, &[1, 2, 3, 4]);
        wire::write_bool(o, authenticate);
    })
    .await;
    // An offline client gives up instead of answering.
    let (id, body) = s.try_recv().await?;
    assert_eq!(id, 1);
    let mut r = Reader::new(&body);
    let secret = key
        .decrypt(rsa::Pkcs1v15Encrypt, r.byte_array(256).unwrap())
        .unwrap();
    let challenge = key
        .decrypt(rsa::Pkcs1v15Encrypt, r.byte_array(256).unwrap())
        .unwrap();
    assert_eq!(challenge, [1, 2, 3, 4]);
    let secret: [u8; 16] = secret.try_into().unwrap();
    s.transport.set_encryption(&secret);
    s.finish_login(&name).await;
    s.send(2, |o| {
        ruthenium_protocol::nbt::write_network(o, &Tag::String("done".into())).unwrap()
    })
    .await;
    Some(crypt::server_hash("", &secret, &public))
}

#[test]
fn encryption_without_authentication() {
    let events = session(Auth::Offline, |l, port| async move {
        assert!(encrypting_server(l, port, false).await.is_some());
    });
    assert!(events.contains(&Event::Stage(Stage::Encrypting)));
    assert!(matches!(&closed(&events).reason, Reason::Text(Tag::String(s)) if s == "done"));
}

#[test]
fn offline_logins_refuse_online_mode() {
    let events = session(Auth::Offline, |l, port| async move {
        let mut s = Server::accept(&l).await;
        s.opening(port).await;
        s.send(1, |o| {
            wire::write_string(o, "");
            wire::write_byte_array(o, &[1]);
            wire::write_byte_array(o, &[1]);
            wire::write_bool(o, true);
        })
        .await;
    });
    let c = closed(&events);
    assert!(c.during_login);
    // The bad key is found before the question of authenticating comes up.
    assert!(
        matches!(c.reason, Reason::Local(Local::Protocol(_))),
        "{c:?}"
    );

    let events = session(Auth::Offline, |l, port| async move {
        assert!(encrypting_server(l, port, true).await.is_none());
    });
    assert_eq!(closed(&events).reason, Reason::Local(Local::OnlineMode));
}

struct RecordJoin(std::sync::Mutex<Vec<String>>);

impl SessionJoin for RecordJoin {
    fn join(&self, hash: &str) -> Result<(), String> {
        self.0.lock().unwrap().push(hash.to_owned());
        Ok(())
    }
}

#[test]
fn online_logins_join_the_session_with_the_servers_hash() {
    let join = std::sync::Arc::new(RecordJoin(Default::default()));
    let (tx, rx) = std::sync::mpsc::channel();
    let events = session(Auth::Online(join.clone()), move |l, port| async move {
        tx.send(encrypting_server(l, port, true).await).unwrap();
    });
    assert!(
        matches!(&closed(&events).reason, Reason::Text(_)),
        "{events:?}"
    );
    let want = rx.recv().unwrap().unwrap();
    assert_eq!(*join.0.lock().unwrap(), [want]);
}

#[test]
fn chunk_batch_size_follows_vanilla() {
    let t0 = std::time::Instant::now();
    let mut c = ChunkBatchSize::default();
    // 2 ms a chunk at first: 3.5 chunks a tick.
    assert_eq!(c.desired_chunks_per_tick(), 3.5);
    // A 10-chunk batch in 10 ms: 1 ms a chunk, averaged with the start (weight 1).
    c.start(t0);
    c.finish(10, t0 + Duration::from_millis(10));
    assert_eq!(
        c.desired_chunks_per_tick(),
        (7_000_000.0f64 / 1_500_000.0) as f32
    );
    // A very slow batch is clamped to three times the average.
    c.start(t0);
    c.finish(1, t0 + Duration::from_secs(1));
    let avg = (1_500_000.0 * 2.0 + 4_500_000.0) / 3.0;
    assert_eq!(c.desired_chunks_per_tick(), (7_000_000.0 / avg) as f32);
    // Empty batches change nothing.
    c.finish(0, t0);
    assert_eq!(c.desired_chunks_per_tick(), (7_000_000.0 / avg) as f32);
}

#[test]
fn login_disconnects_and_local_only() {
    let events = session(Auth::Offline, |l, port| async move {
        let mut s = Server::accept(&l).await;
        s.opening(port).await;
        s.send(0, |o| wire::write_string(o, r#"{"text":"Whitelist"}"#))
            .await;
    });
    let c = closed(&events);
    assert!(c.during_login);
    assert_eq!(c.reason, Reason::Json(r#"{"text":"Whitelist"}"#.into()));

    let mut o = options(1, Auth::Offline);
    o.address = ServerAddress::parse("8.8.8.8:1");
    let c = Connection::open(o).unwrap();
    let last = c
        .events()
        .iter()
        .find(|e| matches!(e, Event::Closed(_)))
        .unwrap();
    assert_eq!(
        last,
        Event::Closed(Closed {
            during_login: true,
            reason: Reason::Local(Local::NotLocal)
        })
    );
    assert!(is_local("192.168.1.20".parse().unwrap()));
    assert!(is_local("::ffff:10.0.0.1".parse().unwrap()));
    assert!(is_local("fd12::1".parse().unwrap()));
    assert!(!is_local("2001:db8::1".parse().unwrap()));
}

/// The server's side of a login cookie request: asks for `key` and returns what the
/// client answered.
async fn login_cookie(s: &mut Server, key: &str) -> Option<Vec<u8>> {
    s.send(5, |o| wire::write_string(o, key)).await;
    let (id, body) = s.recv().await;
    assert_eq!(id, 4, "cookie_response");
    let mut r = Reader::new(&body);
    assert_eq!(r.identifier().unwrap(), key);
    let payload = if r.bool().unwrap() {
        Some(r.byte_array(5120).unwrap().to_vec())
    } else {
        None
    };
    r.finish().unwrap();
    payload
}

#[test]
fn a_transfer_says_so_and_answers_the_login_from_its_cookies() {
    let mut cookies = HashMap::new();
    cookies.insert("test:kept".to_owned(), vec![1, 2, 3]);
    cookies.insert("test:empty".to_owned(), Vec::new());
    let events = session_with(
        |port| ConnectOptions {
            transfer: Some(TransferState {
                cookies,
                from: Some(IpAddr::from([127, 0, 0, 1])),
            }),
            ..options(port, Auth::Offline)
        },
        |listener, port| async move {
            let mut s = Server::accept(&listener).await;
            let (id, body) = s.recv().await;
            assert_eq!(id, 0);
            let mut r = Reader::new(&body);
            assert_eq!(r.varint().unwrap(), PROTOCOL_VERSION);
            assert_eq!(r.string(255).unwrap(), "127.0.0.1");
            assert_eq!(r.u16().unwrap(), port);
            // `ClientIntent.TRANSFER`.
            assert_eq!(r.varint().unwrap(), 3);
            let (id, body) = s.recv().await;
            assert_eq!(id, 0, "hello");
            let name = Reader::new(&body).string(16).unwrap().to_owned();
            assert_eq!(login_cookie(&mut s, "test:kept").await, Some(vec![1, 2, 3]));
            assert_eq!(login_cookie(&mut s, "test:empty").await, Some(Vec::new()));
            assert_eq!(login_cookie(&mut s, "test:other").await, None);
            s.finish_login(&name).await;
            s.send(2, |o| {
                ruthenium_protocol::nbt::write_network(o, &Tag::String("Bye".into())).unwrap()
            })
            .await;
        },
    );
    // Vanilla's `connect.transferring` first, then the login's own stages.
    assert_eq!(events[0], Event::Stage(Stage::Transferring));
    assert!(!events.contains(&Event::Stage(Stage::Connecting)));
    assert!(events.contains(&Event::Stage(Stage::Joining)));
    assert_eq!(
        closed(&events).reason,
        Reason::Text(Tag::String("Bye".into()))
    );
}

#[test]
fn a_join_answers_the_logins_cookie_requests_empty() {
    let events = session(Auth::Offline, |listener, port| async move {
        let mut s = Server::accept(&listener).await;
        // `opening` checks the intent is LOGIN.
        let name = s.opening(port).await;
        assert_eq!(login_cookie(&mut s, "test:kept").await, None);
        s.finish_login(&name).await;
    });
    assert_eq!(events[0], Event::Stage(Stage::Connecting));
}

#[test]
fn a_public_servers_transfer_cant_reach_this_computer_or_its_network() {
    // A transfer from a public server to this computer is refused before connecting:
    // nothing listens on the port, and the reason isn't a refused connection.
    let mut o = options(1, Auth::Offline);
    o.local_only = false;
    o.transfer = Some(TransferState {
        cookies: HashMap::new(),
        from: Some(IpAddr::from([1, 1, 1, 1])),
    });
    let c = Connection::open(o).unwrap();
    let last = c
        .events()
        .iter()
        .find(|e| matches!(e, Event::Closed(_)))
        .unwrap();
    assert_eq!(
        last,
        Event::Closed(Closed {
            during_login: true,
            reason: Reason::Local(Local::TransferNotPublic)
        })
    );
}

#[test]
fn transfers_reach_this_network_only_from_a_server_on_it() {
    let ip = |s: &str| -> IpAddr { s.parse().unwrap() };
    let public = Some(ip("1.1.1.1"));
    for to in [
        "127.0.0.1",
        "192.168.1.1",
        "10.0.0.2",
        "172.16.5.4",
        "100.64.0.1",
        "169.254.1.1",
        "0.0.0.0",
        "::1",
        "fd00::1",
        "fe80::1",
        "::ffff:192.168.1.1",
        "64:ff9b::c0a8:101",
    ] {
        assert!(
            !transfer_allowed(public, ip(to)),
            "{to} from a public server"
        );
        assert!(
            !transfer_allowed(None, ip(to)),
            "{to} from an unknown server"
        );
    }
    for to in ["1.1.1.1", "2606:4700::1111", "::ffff:8.8.8.8"] {
        assert!(transfer_allowed(public, ip(to)), "{to}");
        assert!(transfer_allowed(None, ip(to)), "{to}");
    }
    for from in ["127.0.0.1", "192.168.1.20", "fd12::1"] {
        assert!(
            transfer_allowed(Some(ip(from)), ip("192.168.1.1")),
            "from {from}"
        );
        assert!(
            transfer_allowed(Some(ip(from)), ip("127.0.0.1")),
            "from {from}"
        );
        assert!(
            transfer_allowed(Some(ip(from)), ip("1.1.1.1")),
            "from {from}"
        );
    }
}

/// Limits a few thousand small packets go far beyond.
const SMALL: Limits = Limits {
    waiting: 300 * queue::PACKET,
    bundle: 20 * queue::PACKET,
};
/// The most of them that may wait: what is being handled when the limit is reached still
/// goes in, here at most a bundle of four pings.
const SMALL_MOST: usize = SMALL.waiting + 5 * (queue::PACKET + 5);
/// Pings that are far more bytes than the connection reads at a time.
const FLOOD: i32 = 80_000;
/// Pings far beyond the limits that it can read all at once.
const SHORT_FLOOD: i32 = 4000;

fn ping(id: i32) -> play::Clientbound {
    play::Clientbound::Common(Common::Ping { id })
}

/// So many pings numbered from 0, by turns four alone and four in a bundle.
fn flood(s: &mut Server, pings: i32) -> Vec<u8> {
    let mut all = Vec::new();
    for id in 0..pings {
        if id % 8 == 4 || (id % 8 == 0 && id > 0) {
            all.extend(play_packet(s, pl::Clientbound::BundleDelimiter, |_| {}));
        }
        all.extend(play_packet(s, pl::Clientbound::Ping, |o| {
            wire::write_i32(o, id)
        }));
    }
    all.extend(play_packet(s, pl::Clientbound::BundleDelimiter, |_| {}));
    all
}

/// A second handle on the server's socket, to write with while the first reads.
fn writer(s: Server) -> (Server, TcpStream) {
    let stream = s.stream.into_std().unwrap();
    let second = TcpStream::from_std(stream.try_clone().unwrap()).unwrap();
    let stream = TcpStream::from_std(stream).unwrap();
    (Server { stream, ..s }, second)
}

/// What the game thread gets of [`flood`], in order.
fn flood_events(pings: i32) -> impl Iterator<Item = Event> {
    (0..pings).step_by(8).flat_map(|i| {
        let alone = (i..i + 4).map(|id| Event::Play(ping(id)));
        alone.chain([Event::Bundle((i + 4..i + 8).map(ping).collect())])
    })
}

/// Connects to `server` with the limits [`SMALL`], goes into play, and takes nothing
/// more until the connection has stopped reading.
fn held_back<F>(
    server: impl FnOnce(TcpListener, u16) -> F,
) -> (
    Connection,
    tokio::runtime::Runtime,
    tokio::task::JoinHandle<()>,
)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let listener = rt.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    let done = rt.spawn(server(listener, port));
    let c = Connection::open_with(options(port, Auth::Offline), SMALL).unwrap();
    play_on(&c);
    let start = std::time::Instant::now();
    while !c.events().waiting().1 {
        assert!(start.elapsed() < Duration::from_secs(20), "never held back");
        std::thread::sleep(Duration::from_millis(1));
    }
    (c, rt, done)
}

/// A server that sends more than the game thread takes is held back at the limit. What
/// the client sends still goes out, and once the game thread goes on, everything comes, in
/// order, the bundles whole and the server's reason last.
#[test]
fn a_flood_is_held_back_and_then_goes_on() {
    let (heard, hears) = std::sync::mpsc::channel();
    let (sends, sent) = std::sync::mpsc::channel();
    let (c, rt, done) = held_back(|l, port| async move {
        let mut s = into_play(&l, port).await;
        let mut all = flood(&mut s, FLOOD);
        all.extend(play_packet(&mut s, pl::Clientbound::Disconnect, |o| {
            ruthenium_protocol::nbt::write_network(o, &Tag::String("Bye".into())).unwrap()
        }));
        sends.send(all.len()).unwrap();
        let (mut s, mut w) = writer(s);
        let flood = tokio::spawn(async move { w.write_all(&all).await.unwrap() });
        for _ in 0..2 {
            heard.send(s.recv().await).unwrap();
        }
        flood.await.unwrap();
        assert_eq!(s.try_recv().await, None);
    });
    let (weight, _) = c.events().waiting();
    assert!(
        (SMALL.waiting..=SMALL_MOST).contains(&weight),
        "{weight} of {SMALL_MOST}"
    );
    // Each reaches the server, and the connection has read nothing between them.
    let bytes = || c.traffic().bytes.load(Ordering::Relaxed);
    let read = bytes();
    assert!((read as usize) < sent.recv().unwrap());
    for id in [1, 2] {
        c.send(play::pong(id));
        let got = hears.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!(wire::packet(got.0, |o| o.extend(&got.1)), play::pong(id));
        assert_eq!(c.events().waiting(), (weight, true));
        assert_eq!(bytes(), read);
    }
    let mut got = Vec::new();
    while !matches!(got.last(), Some(Event::Closed(_))) {
        got.push(c.events().recv_timeout(Duration::from_secs(20)).unwrap());
        let (weight, _) = c.events().waiting();
        assert!(weight <= SMALL_MOST, "{weight} of {SMALL_MOST}");
    }
    let reason = Reason::Text(Tag::String("Bye".into()));
    assert_eq!(closed(&got).reason, reason);
    got.pop();
    assert!(got.into_iter().eq(flood_events(FLOOD)));
    rt.block_on(done).unwrap();
}

/// Closing, or dropping the connection, ends it at once while the server is held back;
/// what had come before is still there, and the end after it.
#[test]
fn a_held_back_connection_closes_at_once() {
    for drops in [false, true] {
        let (c, rt, done) = held_back(|l, port| async move {
            let mut s = into_play(&l, port).await;
            let all = flood(&mut s, FLOOD);
            // (Cut off by the close.)
            let _ = s.stream.write_all(&all).await;
            assert_eq!(s.try_recv().await, None);
        });
        // The server sees the end though nothing more is taken.
        let end = async { tokio::time::timeout(Duration::from_secs(20), done).await };
        if drops {
            drop(c);
            rt.block_on(end).expect("the server sees the end").unwrap();
            continue;
        }
        c.close();
        rt.block_on(end).expect("the server sees the end").unwrap();
        let mut got: Vec<Event> = c.events().iter().collect();
        assert_eq!(closed(&got).reason, Reason::Local(Local::Closed));
        got.pop();
        assert!(got.len() < flood_events(FLOOD).count());
        // Each packet counted, those in bundles too.
        let packets = |e: &Event| match e {
            Event::Bundle(b) => b.len(),
            _ => 1,
        };
        let waited: usize = got.iter().map(packets).sum();
        assert!(waited * queue::PACKET <= SMALL_MOST, "{waited} packets");
        let n = got.len();
        assert!(got.into_iter().eq(flood_events(FLOOD).take(n)));
    }
}

/// However long the game thread stands still, the server doesn't count as silent: it was
/// this end that didn't read.
#[test]
fn holding_back_is_no_time_out() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (go_on, goes_on) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let mut s = into_play(&listener, port).await;
            let all = flood(&mut s, SHORT_FLOOD);
            s.stream.write_all(&all).await.unwrap();
            goes_on.await.unwrap();
            // All of the flood is read by now, and nothing more for a moment.
            tokio::time::sleep(Duration::from_millis(100)).await;
            s.send(pl::Clientbound::Disconnect.id(), |o| {
                ruthenium_protocol::nbt::write_network(o, &Tag::String("Bye".into())).unwrap()
            })
            .await;
            s.try_recv().await;
        });
        let (commands, mut rx) = mpsc::unbounded_channel();
        let (tx, events) = queue::channel(SMALL);
        let game = async {
            let start = std::time::Instant::now();
            let moment = || {
                assert!(start.elapsed() < Duration::from_secs(60), "nothing comes");
                tokio::time::sleep(Duration::from_millis(1))
            };
            let next = async || loop {
                match events.take(&mut Budget::frame()) {
                    Ok(e) => return e,
                    Err(_) => moment().await,
                }
            };
            while next().await != Event::Configuration(cfg::Clientbound::Finish) {}
            let _ = commands.send(Command::Switch {
                to: Protocol::Play,
                ack: cfg::finish_configuration(),
            });
            while !events.waiting().1 {
                moment().await;
            }
            // Ten minutes, gone at once as nothing else happens.
            tokio::time::pause();
            tokio::time::sleep(Duration::from_secs(600)).await;
            tokio::time::resume();
            for want in flood_events(SHORT_FLOOD) {
                assert_eq!(next().await, want);
            }
            go_on.send(()).unwrap();
            std::future::pending::<()>().await;
        };
        let mut during_login = true;
        let traffic = Arc::default();
        let options = options(port, Auth::Offline);
        let reason = tokio::select! {
            r = run(options, SMALL, traffic, &mut rx, &tx, &mut during_login) => r,
            () = game => unreachable!(),
        };
        assert_eq!(reason, Reason::Text(Tag::String("Bye".into())));
        server.abort();
    });
}

/// A bundle has to be whole before the game thread can take it, so one that weighs too
/// much ends the connection.
#[test]
fn a_bundle_may_not_weigh_too_much() {
    let bundles = |last: usize| {
        session_within(
            SMALL,
            |port| options(port, Auth::Offline),
            |l, port| async move {
                let mut s = into_play(&l, port).await;
                let mut all = Vec::new();
                for n in [10, last] {
                    all.extend(play_packet(
                        &mut s,
                        pl::Clientbound::BundleDelimiter,
                        |_| {},
                    ));
                    for _ in 0..n {
                        all.extend(play_packet(&mut s, pl::Clientbound::Ping, |o| {
                            wire::write_i32(o, 1)
                        }));
                    }
                    all.extend(play_packet(
                        &mut s,
                        pl::Clientbound::BundleDelimiter,
                        |_| {},
                    ));
                }
                s.stream.write_all(&all).await.unwrap();
                s.stream.shutdown().await.unwrap();
                while s.try_recv().await.is_some() {}
            },
        )
    };
    for (last, held, reason) in [
        (19, vec![10, 19], Local::EndOfStream),
        (
            20,
            vec![10],
            Local::Protocol("Too much data in a bundle".into()),
        ),
    ] {
        let events = bundles(last);
        assert_eq!(closed(&events).reason, Reason::Local(reason));
        let got: Vec<usize> = events
            .iter()
            .filter_map(|e| match e {
                Event::Bundle(b) => Some(b.len()),
                _ => None,
            })
            .collect();
        assert_eq!(got, held);
    }
}

/// What a packet is read into counts, not only its bytes: both of these are far below the
/// limits of [`SMALL`] as sent, and above them once read.
#[test]
fn what_a_packet_is_read_into_is_weighed() {
    let slots: Body = (pl::Clientbound::ContainerSetContent, |o| {
        o.extend([1, 0]);
        wire::write_varint(o, 700);
        o.extend([0; 701]);
    });
    let biomes: Body = (pl::Clientbound::ChunksBiomes, |o| {
        wire::write_varint(o, 1);
        wire::write_i64(o, 0);
        wire::write_byte_array(o, &[0; 1400]);
    });
    for (id, body) in [slots, biomes] {
        // One holds the server back...
        let (c, rt, done) = held_back(move |l, port| async move {
            let mut s = into_play(&l, port).await;
            s.send(id.id(), body).await;
            while s.try_recv().await.is_some() {}
        });
        assert!(c.events().waiting().0 >= SMALL.waiting);
        c.close();
        rt.block_on(done).unwrap();
        // ... and is too much for a bundle.
        let rt = tokio::runtime::Runtime::new().unwrap();
        let listener = rt.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let port = listener.local_addr().unwrap().port();
        rt.spawn(async move {
            let mut s = into_play(&listener, port).await;
            s.send(pl::Clientbound::BundleDelimiter.id(), |_| {}).await;
            s.send(id.id(), body).await;
            while s.try_recv().await.is_some() {}
        });
        let c = Connection::open_with(options(port, Auth::Offline), SMALL).unwrap();
        play_on(&c);
        let got: Vec<Event> = c.events().iter().collect();
        let reason = Reason::Local(Local::Protocol("Too much data in a bundle".into()));
        assert_eq!(closed(&got).reason, reason);
    }
}

/// A packet and what writes its body.
type Body = (pl::Clientbound, fn(&mut Vec<u8>));

/// Takes the events up to the end of the configuration, and goes into play.
fn play_on(c: &Connection) {
    let finish = Event::Configuration(cfg::Clientbound::Finish);
    while c.events().recv_timeout(Duration::from_secs(20)).unwrap() != finish {}
    c.read_sections(TEST_BIOME_BITS);
    c.switch(Protocol::Play, cfg::finish_configuration());
}
