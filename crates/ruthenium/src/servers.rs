//! The Multiplayer screen's state: the saved servers (`servers.dat` in Ruthenium's data
//! folder), their pings, favicons and the list screen showing them, and the games found
//! on the local network while it shows, if the player lets it look.
//!
//! The first time the list is opened and Ruthenium has no `servers.dat`, the official
//! launcher's list is copied in (read only; Ruthenium never writes to the launcher's
//! folder).

use std::path::PathBuf;

use ruthenium_assets::image::{Image, alpha, blue, green, red};
use ruthenium_gpu::{Arrival, TextureDesc, TextureId};
use ruthenium_net::lan::{LanDetector, LanServer};
use ruthenium_net::ping::{PingEvent, Pinger};
use ruthenium_net::server_list::{ServerEntry, ServerList};
use ruthenium_net::{PROTOCOL_VERSION, ServerAddress};
use ruthenium_protocol::status::{Players, png_size};
use ruthenium_protocol::text::{Style, StyledText};
use ruthenium_render::Renderer;
use ruthenium_ui::modern::servers::{Entry as Row, LanView};
use ruthenium_ui::modern::{Ping, RowView, ServerListScreen, UiScale};
use ruthenium_ui::text::Fonts;

/// Favicons are 64 x 64 (vanilla's `FaviconTexture` refuses other sizes).
const ICON_SIZE: u32 = 64;
/// The largest icon vanilla keeps (`ServerData.validateIcon`).
const MAX_ICON: u32 = 1024;
/// `ChatFormatting.RED`, and the colour of "Can't connect to server" (`-65536`).
const RED: u32 = 0xFF5555;
const PURE_RED: u32 = 0xFF0000;

#[derive(Debug)]
enum Icon {
    None,
    /// Premultiplied RGBA waiting for room in the upload ring.
    Pending(Vec<u8>),
    Ready(TextureId),
}

#[derive(Debug)]
struct Entry {
    /// The ping's id: a new one per ping, so late answers to an old ping are ignored.
    id: u64,
    /// Its ping was started (it is when the row first shows and there is room).
    asked: bool,
    ping: Ping,
    motd: StyledText,
    status: StyledText,
    /// The tooltip over the player count: the sample's names (`ServerStatusPinger`).
    players: Vec<StyledText>,
    icon: Icon,
}

/// See the module docs.
pub struct Servers {
    path: Option<PathBuf>,
    pub list: ServerList,
    pinger: Option<Pinger>,
    entries: Vec<Entry>,
    pub screen: ServerListScreen,
    /// Listens for games on the local network (none if it couldn't start, or isn't to).
    detector: Option<LanDetector>,
    lan: Vec<Lan>,
    next_id: u64,
    /// The rows changed: shape them again before drawing.
    dirty: bool,
    /// Textures to destroy (replaced icons).
    retired: Vec<TextureId>,
}

impl std::fmt::Debug for Servers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Servers").finish_non_exhaustive()
    }
}

fn red_text(s: &str) -> StyledText {
    coloured(s, RED)
}

fn coloured(s: &str, color: u32) -> StyledText {
    StyledText::literal(
        s,
        Style {
            color: Some(color),
            ..Style::default()
        },
    )
}

/// What a row of the list is, with the server it stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selected<'a> {
    Saved(usize, &'a ServerEntry),
    Scanning,
    Lan(&'a LanServer),
}

/// A game on the local network and its message as text.
#[derive(Debug)]
struct Lan {
    server: LanServer,
    motd: StyledText,
}

/// A favicon as premultiplied RGBA, if it is a 64 x 64 PNG.
pub(crate) fn decode_icon(png: &[u8]) -> Option<Vec<u8>> {
    // The server's own bytes: nothing larger than an icon is decoded.
    let img = Image::decode_png_with(
        png,
        ICON_SIZE,
        u64::from(ICON_SIZE) * u64::from(ICON_SIZE),
        &mut |_| true,
    )
    .ok()?;
    if (img.width, img.height) != (ICON_SIZE, ICON_SIZE) {
        return None;
    }
    let mut out = Vec::with_capacity(img.pixels.len() * 4);
    for &p in &img.pixels {
        let a = alpha(p);
        let pm = |c: u32| ((c * a + 127) / 255) as u8;
        out.extend_from_slice(&[pm(red(p)), pm(green(p)), pm(blue(p)), a as u8]);
    }
    Some(out)
}

/// The player count's tooltip: the sample's names as literal text (their `§` codes apply),
/// and how many more are online, if the sample has any names at all.
fn player_lines(p: &Players) -> Vec<StyledText> {
    let mut lines: Vec<StyledText> = p
        .sample
        .iter()
        .map(|s| StyledText::literal(&s.name, Style::default()))
        .collect();
    let shown = p.sample.len() as i32;
    if shown > 0 && shown < p.online {
        lines.push(StyledText::literal(
            &format!("... and {} more ...", p.online - shown),
            Style::default(),
        ));
    }
    lines
}

/// The official launcher's `servers.dat`, if there is one.
fn vanilla_list() -> Option<(PathBuf, ServerList)> {
    use ruthenium_prepare::discover::{Env, Launcher, default_roots};
    default_roots(&Env::from_process())
        .into_iter()
        .filter(|(l, _)| *l == Launcher::Official)
        .map(|(_, root)| root.join("servers.dat"))
        .find(|p| p.is_file())
        .map(|p| {
            let list = ServerList::load(&p);
            (p, list)
        })
}

impl Servers {
    /// Loads the list, whose servers are pinged as their rows show; `look` says whether to look for games on
    /// the local network at once.
    pub fn open(path: Option<PathBuf>, scale: UiScale, fonts: &Fonts, look: bool) -> Servers {
        let list = match &path {
            Some(p) if p.exists() => ServerList::load(p),
            Some(p) => match vanilla_list() {
                Some((from, list)) if !list.servers.is_empty() => {
                    eprintln!(
                        "[ruthenium] copied {} servers from {} to {}",
                        list.servers.len(),
                        from.display(),
                        p.display()
                    );
                    if let Err(e) = list.save(p) {
                        eprintln!("[ruthenium] couldn't save {}: {e}", p.display());
                    }
                    list
                }
                _ => ServerList::default(),
            },
            None => ServerList::default(),
        };
        let pinger = Pinger::new()
            .inspect_err(|e| eprintln!("[ruthenium] no server pings: {e}"))
            .ok();
        let mut servers = Servers {
            path,
            list,
            pinger,
            entries: Vec::new(),
            screen: ServerListScreen::new(scale, fonts),
            detector: None,
            lan: Vec::new(),
            next_id: 0,
            dirty: true,
            retired: Vec::new(),
        };
        servers.look_for_lan(look);
        servers.rebuild();
        servers.update_rows(fonts, |_| false);
        servers.dirty = true;
        servers
    }

    /// Starts looking for games on the local network, or stops and forgets those found.
    /// The system may ask the player when it starts: the Windows firewall for the port it
    /// listens on, macOS for the Local Network permission.
    pub fn look_for_lan(&mut self, on: bool) {
        if !on {
            self.detector = None;
            self.lan.clear();
        } else if self.detector.is_none() {
            self.detector = LanDetector::start()
                .inspect_err(|e| eprintln!("[ruthenium] unable to start LAN server detection: {e}"))
                .ok();
        }
        self.screen.set_looking(on);
        self.dirty = true;
    }

    /// New entries for the list as it is now, each to be pinged afresh; icons come from the
    /// saved favicons.
    fn rebuild(&mut self) {
        for e in self.entries.drain(..) {
            if let Icon::Ready(t) = e.icon {
                self.retired.push(t);
            }
        }
        if let Some(p) = &self.pinger {
            p.cancel_all();
        }
        let servers = self.list.servers.clone();
        for s in &servers {
            let e = self.entry_for(s);
            self.entries.push(e);
        }
        self.dirty = true;
    }

    fn entry_for(&mut self, s: &ServerEntry) -> Entry {
        let id = self.next_id;
        self.next_id += 1;
        Entry {
            id,
            asked: false,
            ping: Ping::Pinging,
            motd: StyledText::literal(
                &ruthenium_ui::lang::tr("multiplayer.status.pinging", "Pinging..."),
                Style::default(),
            ),
            status: StyledText::default(),
            players: Vec::new(),
            icon: s
                .icon
                .as_deref()
                .and_then(decode_icon)
                .map_or(Icon::None, Icon::Pending),
        }
    }

    /// Pings the servers whose rows show and that weren't pinged yet, from the top, while
    /// the pinger has room (`OnlineServerEntry.extractContent` pings a row the first time
    /// it is drawn). A row scrolled past before its turn is left for when it shows again.
    fn ping_visible(&mut self) {
        let Some(pinger) = &self.pinger else { return };
        for i in self.screen.visible() {
            let (Some(e), Some(s)) = (self.entries.get_mut(i), self.list.servers.get(i)) else {
                return;
            };
            if e.asked {
                continue;
            }
            if !pinger.ping(e.id, &s.ip) {
                return;
            }
            e.asked = true;
        }
    }

    pub fn save(&self) {
        if let Some(p) = &self.path
            && let Err(e) = self.list.save(p)
        {
            eprintln!("[ruthenium] couldn't save {}: {e}", p.display());
        }
    }

    /// Has every server pinged again (the Refresh button), reloading the file as vanilla does.
    pub fn refresh(&mut self) {
        if let Some(p) = &self.path {
            self.list = ServerList::load(p);
        }
        // (A search that couldn't start is tried again.)
        self.look_for_lan(self.screen.looking());
        let selected = self.screen.selected();
        self.rebuild();
        self.screen.select(selected);
    }

    /// Lays the screen out for `scale`. The rows' text was shaped for the last one (or
    /// with the fonts there were then): it is shaped again before the next frame.
    pub fn layout(&mut self, scale: UiScale, fonts: &Fonts) {
        self.screen.layout(scale, fonts);
        self.dirty = true;
    }

    /// Shapes the rows now (without icons), so the list can be used before a frame.
    pub fn sync_rows(&mut self, fonts: &Fonts) {
        self.update_rows(fonts, |_| false);
        self.dirty = true;
    }

    /// Takes in ping results and games found on the local network, and pings the servers
    /// that came into view.
    pub fn poll(&mut self) {
        self.ping_visible();
        if let Some(found) = self.detector.as_ref().and_then(LanDetector::take_changed) {
            self.lan = found
                .into_iter()
                .map(|server| Lan {
                    motd: StyledText::literal(&server.motd, Style::default()),
                    server,
                })
                .collect();
            self.dirty = true;
        }
        let Some(pinger) = &self.pinger else { return };
        let events: Vec<(u64, PingEvent)> = pinger.poll().collect();
        let mut save = false;
        for (id, event) in events {
            let Some(i) = self.entries.iter().position(|e| e.id == id) else {
                continue;
            };
            let e = &mut self.entries[i];
            self.dirty = true;
            match event {
                PingEvent::Status(status) => {
                    e.motd = status.description;
                    let compatible = status
                        .version
                        .as_ref()
                        .is_some_and(|v| v.protocol == PROTOCOL_VERSION);
                    e.status = match (&status.players, &status.version) {
                        (_, Some(v)) if !compatible => red_text(&v.name),
                        (_, None) => {
                            red_text(&ruthenium_ui::lang::tr("multiplayer.status.old", "Old"))
                        }
                        (Some(p), _) => StyledText::literal(
                            &format!("§7{}§8 / §7{}", p.online, p.max),
                            Style::default(),
                        ),
                        (None, _) => StyledText::literal("§8???", Style::default()),
                    };
                    e.players = status.players.as_ref().map_or_else(Vec::new, player_lines);
                    if !compatible {
                        e.ping = Ping::Incompatible;
                    }
                    // A new favicon is kept with the list, as vanilla does.
                    if let Some(icon) = status.favicon
                        && self.list.servers[i].icon.as_ref() != Some(&icon)
                    {
                        let fits =
                            png_size(&icon).is_some_and(|(w, h)| w <= MAX_ICON && h <= MAX_ICON);
                        let decoded = if fits { decode_icon(&icon) } else { None };
                        self.list.servers[i].icon = decoded.is_some().then_some(icon);
                        if let Icon::Ready(t) = std::mem::replace(&mut e.icon, Icon::None) {
                            self.retired.push(t);
                        }
                        e.icon = decoded.map_or(Icon::None, Icon::Pending);
                        save = true;
                    }
                }
                PingEvent::Pong(ms) => {
                    if e.ping != Ping::Incompatible {
                        e.ping = Ping::Latency(ms);
                    }
                }
                PingEvent::NoPong => {
                    if e.ping != Ping::Incompatible {
                        e.ping = Ping::Untimed;
                    }
                }
                // Whatever the cause, vanilla says this (`ServerStatusPinger.onPingFailed`).
                PingEvent::Failed(err) => {
                    eprintln!("[ruthenium] can't ping {}: {err}", self.list.servers[i].ip);
                    e.ping = Ping::Failed;
                    e.status = StyledText::default();
                    e.players.clear();
                    e.motd = coloured(
                        &ruthenium_ui::lang::tr(
                            "multiplayer.status.cannot_connect",
                            "Can't connect to server",
                        ),
                        PURE_RED,
                    );
                }
                // An older server answered the legacy ping: shown as incompatible.
                PingEvent::Legacy(l) => {
                    e.ping = Ping::Incompatible;
                    e.motd = StyledText::literal(&l.motd, Style::default());
                    e.status = red_text(&l.version);
                }
            }
        }
        if save {
            self.save();
        }
    }

    /// Uploads waiting icons and destroys replaced ones, then reshapes the rows if they
    /// changed.
    pub fn prepare(&mut self, renderer: &mut Renderer, fonts: &Fonts) {
        for t in self.retired.drain(..) {
            renderer.destroy_texture(t);
        }
        for e in &mut self.entries {
            if let Icon::Pending(rgba) = &e.icon {
                match renderer.create_texture(
                    TextureDesc::rgba8(ICON_SIZE, ICON_SIZE),
                    &[rgba],
                    Arrival::NextFrame,
                ) {
                    Ok(t) => {
                        e.icon = Icon::Ready(t);
                        self.dirty = true;
                    }
                    Err(e) if e.try_again() => {}
                    Err(err) => {
                        eprintln!("[ruthenium] server icon upload: {err}");
                        e.icon = Icon::None;
                    }
                }
            }
        }
        if std::mem::take(&mut self.dirty) {
            self.update_rows(fonts, |t| renderer.texture_ready(t));
        }
    }

    /// Shapes the rows again; `ready` says which icon textures may be drawn.
    fn update_rows(&mut self, fonts: &Fonts, ready: impl Fn(TextureId) -> bool) {
        let views: Vec<RowView> = self
            .list
            .servers
            .iter()
            .zip(&self.entries)
            .map(|(s, e)| RowView {
                name: &s.name,
                motd: &e.motd,
                status: &e.status,
                players: &e.players,
                ping: e.ping,
                icon: match e.icon {
                    Icon::Ready(t) if ready(t) => Some(t.index()),
                    _ => None,
                },
            })
            .collect();
        // A texture made this frame is ready next frame: look again then.
        self.dirty = self
            .entries
            .iter()
            .any(|e| matches!(e.icon, Icon::Ready(t) if !ready(t)));
        self.screen.set_rows(fonts, &views);
        let lan: Vec<LanView> = self
            .lan
            .iter()
            .map(|l| LanView {
                motd: &l.motd,
                address: &l.server.address,
            })
            .collect();
        self.screen.set_lan(fonts, &lan);
    }

    /// Whether anything is listening for games on the local network.
    #[cfg(test)]
    pub fn listening(&self) -> bool {
        self.detector.is_some()
    }

    /// Development and tests: shows `server` as found on the local network.
    #[cfg(test)]
    pub fn found_on_lan(&mut self, server: LanServer) {
        self.lan.push(Lan {
            motd: StyledText::literal(&server.motd, Style::default()),
            server,
        });
        self.dirty = true;
    }

    /// The selected saved server.
    pub fn selected(&self) -> Option<(usize, &ServerEntry)> {
        match self.selection()? {
            Selected::Saved(i, s) => Some((i, s)),
            _ => None,
        }
    }

    /// What the selected row is.
    pub fn selection(&self) -> Option<Selected<'_>> {
        Some(match self.screen.selected_entry()? {
            Row::Saved(i) => Selected::Saved(i, self.list.servers.get(i)?),
            Row::Scanning => Selected::Scanning,
            Row::Lan(i) => Selected::Lan(&self.lan.get(i)?.server),
        })
    }

    /// Adds a server from Add Server, to be pinged when its row shows.
    pub fn add(&mut self, server: ServerEntry) {
        self.list.add_shown(server);
        self.save();
        // Shown or unhidden, it is now the last server.
        let s = self.list.servers.last().cloned().expect("just added");
        let e = self.entry_for(&s);
        self.entries.push(e);
        self.screen.select(None);
        self.dirty = true;
    }

    /// Applies Edit Server to server `i`, to be pinged again.
    pub fn edit(&mut self, i: usize, edited: ServerEntry) {
        let Some(s) = self.list.servers.get_mut(i) else {
            return;
        };
        s.name = edited.name;
        s.ip = edited.ip;
        s.pack_status = edited.pack_status;
        self.save();
        let s = self.list.servers[i].clone();
        let e = self.entry_for(&s);
        if let Icon::Ready(t) = std::mem::replace(&mut self.entries[i], e).icon {
            self.retired.push(t);
        }
        self.dirty = true;
    }

    /// Swaps saved servers `a` and `b` (neighbours) and saves the list, the rows
    /// sliding to their places and `b` selected (`OnlineServerEntry.swap`,
    /// ServerSelectionList.java:485: `ServerList.swap`, which saves, then the list's own
    /// `swap`). Hidden servers keep their place in the file.
    pub fn swap(&mut self, a: usize, b: usize) {
        let n = self.list.servers.len();
        if a >= n || b >= n || a == b || self.entries.len() != n {
            return;
        }
        self.list.swap(a, b);
        self.entries.swap(a, b);
        self.save();
        self.screen.move_row(a, b);
        self.dirty = true;
    }

    /// Shift with Up (`up`) or Down: moves the selected saved server past its
    /// neighbour that way, if it has one among the saved servers
    /// (`OnlineServerEntry.keyPressed`, ServerSelectionList.java:464). False if it
    /// didn't move: the key then moves the selection as it would without Shift.
    pub fn move_selected(&mut self, up: bool) -> bool {
        let Some((i, _)) = self.selected() else {
            return false;
        };
        let to = if up {
            i.checked_sub(1)
        } else {
            Some(i + 1).filter(|&j| j < self.list.servers.len())
        };
        let Some(to) = to else { return false };
        self.swap(i, to);
        true
    }

    pub fn delete(&mut self, i: usize) {
        if i >= self.list.servers.len() {
            return;
        }
        self.list.servers.remove(i);
        if let Icon::Ready(t) = self.entries.remove(i).icon {
            self.retired.push(t);
        }
        self.save();
        self.screen.select(None);
        self.dirty = true;
    }

    /// Direct Connect: joins the entry saved for the address, so it joins under the
    /// name the player gave it; an address not in the list is remembered as a hidden
    /// server (as vanilla does). The address matches as typed, else as the same server
    /// (the host in any case, the default port written or not), shown entries first.
    pub fn direct(&mut self, ip: &str) -> ServerEntry {
        if let Some(s) = self.list.find(ip) {
            return s.clone();
        }
        let key = crate::menu::server_key(ip);
        let same = |s: &&ServerEntry| crate::menu::server_key(&s.ip) == key;
        if let Some(s) = self.list.servers.iter().chain(&self.list.hidden).find(same) {
            return s.clone();
        }
        let s = ServerEntry::new("Minecraft Server", ip);
        self.list.add(s.clone(), true);
        self.save();
        s
    }

    /// Frees the icons (leaving the screen).
    pub fn close(mut self, renderer: &mut Renderer) {
        for t in self.retired.drain(..) {
            renderer.destroy_texture(t);
        }
        for e in self.entries.drain(..) {
            if let Icon::Ready(t) = e.icon {
                renderer.destroy_texture(t);
            }
        }
    }
}

/// Java's `String.hashCode` (over UTF-16 units): what `servers.dat` keeps of an accepted
/// code of conduct (`ServerData.acceptCodeOfConduct`).
pub fn java_hash(s: &str) -> i32 {
    s.encode_utf16()
        .fold(0i32, |h, u| h.wrapping_mul(31).wrapping_add(i32::from(u)))
}

/// The entry with this name and address, shown or else hidden: the one vanilla's
/// `ServerList.saveSingleServer` writes a joined server's changes to.
pub fn entry_named<'a>(
    list: &'a mut ServerList,
    name: &str,
    ip: &str,
) -> Option<&'a mut ServerEntry> {
    let named = |s: &&mut ServerEntry| s.name == name && s.ip == ip;
    match list.servers.iter_mut().find(named) {
        Some(s) => Some(s),
        None => list.hidden.iter_mut().find(named),
    }
}

/// The favicon (PNG) the server list keeps for the server joined as `name` at `ip`: the
/// entry `ServerList.saveSingleServer` would write to, else the first whose address is
/// the same server's (as the Playtime module keys them: `--join` names no entry). The
/// list is `list` if the Multiplayer screen holds it, else read from `path`.
pub fn listed_icon(
    list: Option<&ServerList>,
    path: Option<&std::path::Path>,
    name: &str,
    ip: &str,
) -> Option<Vec<u8>> {
    let loaded;
    let list = match (list, path) {
        (Some(l), _) => l,
        (None, Some(p)) => {
            loaded = ServerList::load(p);
            &loaded
        }
        (None, None) => return None,
    };
    // (Shown entries before hidden ones, as `entry_named` looks.)
    let all = || list.servers.iter().chain(&list.hidden);
    let key = crate::menu::server_key(ip);
    all()
        .find(|e| e.name == name && e.ip == ip)
        .and_then(|e| e.icon.clone())
        .or_else(|| {
            all()
                .filter(|e| crate::menu::server_key(&e.ip) == key)
                .find_map(|e| e.icon.clone())
        })
}

/// The favicon (PNG) of a HUD profile that lists `patterns` and has no item for its
/// icon: the first of its servers' that the list keeps, each pattern in its order
/// looked for among the entries (shown ones before hidden ones, as [`listed_icon`]).
pub fn profile_favicon(list: &ServerList, patterns: &[String]) -> Option<Vec<u8>> {
    patterns.iter().find_map(|pattern| {
        list.servers
            .iter()
            .chain(&list.hidden)
            .filter(|e| ruthenium_mods::profile::server_matches(pattern, &e.ip))
            .find_map(|e| e.icon.clone())
    })
}

/// Whether `ip` would parse to a real address (the Done and Join buttons).
pub fn valid_address(ip: &str) -> bool {
    ServerAddress::is_valid(ip)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Java's `String.hashCode` gives for these strings.
    #[test]
    fn hashes_strings_as_java_does() {
        for (s, java) in [
            ("Be kind. ʙᴇ ᴋɪɴᴅ. 日本語", -1240064346),
            ("", 0),
            ("a", 97),
            ("😀 emoji", -1572615351),
            ("Be kinder.", 1270433360),
        ] {
            assert_eq!(java_hash(s), java, "{s:?}");
        }
    }

    #[test]
    fn the_joined_servers_icon_is_found_in_the_list() {
        let with = |name: &str, ip: &str, icon: &[u8]| ServerEntry {
            icon: Some(icon.to_vec()),
            ..ServerEntry::new(name, ip)
        };
        let list = ServerList {
            servers: vec![
                ServerEntry::new("Bare", "bare.example.org"),
                with("Siege", "mc.example.org", b"siege"),
                with("Siege Again", "MC.example.org:25565", b"again"),
                with("Other Port", "mc.example.org:25570", b"port"),
            ],
            hidden: vec![with("Minecraft Server", "hidden.example.org", b"hidden")],
        };
        let icon = |name: &str, ip: &str| listed_icon(Some(&list), None, name, ip);
        // The entry joined, by its name and address.
        assert_eq!(
            icon("Siege Again", "MC.example.org:25565").unwrap(),
            b"again"
        );
        // Joined by the address alone: the first entry for the same server.
        assert_eq!(icon("mc.example.org", "mc.example.org").unwrap(), b"siege");
        assert_eq!(icon("x", "Mc.Example.Org:25565").unwrap(), b"siege");
        assert_eq!(icon("x", "mc.example.org:25570").unwrap(), b"port");
        assert_eq!(icon("x", "hidden.example.org").unwrap(), b"hidden");
        // An entry without one: none, unless another entry for it has one.
        assert_eq!(icon("Bare", "bare.example.org"), None);
        assert_eq!(icon("x", "elsewhere.example.org"), None);
        assert_eq!(listed_icon(None, None, "Siege", "mc.example.org"), None);
        // Read from the file when the list is not open.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("servers.dat");
        list.save(&path).unwrap();
        assert_eq!(
            listed_icon(None, Some(&path), "x", "mc.example.org:25570").unwrap(),
            b"port"
        );
    }

    #[test]
    fn a_profile_shows_the_favicon_of_the_first_of_its_servers_the_list_has() {
        let with = |name: &str, ip: &str, icon: &[u8]| ServerEntry {
            icon: Some(icon.to_vec()),
            ..ServerEntry::new(name, ip)
        };
        let list = ServerList {
            servers: vec![
                ServerEntry::new("Bare", "bare.example.org"),
                with("Hub", "hub.example.net", b"hub"),
                with("Lobby", "lobby.example.net", b"lobby"),
                with("Other Port", "mc.example.org:25570", b"port"),
            ],
            hidden: vec![with("Minecraft Server", "hidden.example.org", b"hidden")],
        };
        let favicon = |patterns: &[&str]| {
            let patterns: Vec<String> = patterns.iter().map(|p| (*p).to_owned()).collect();
            profile_favicon(&list, &patterns)
        };
        // The first pattern's entry, though a later one's comes earlier in the list.
        assert_eq!(
            favicon(&["lobby.example.net", "hub.example.net"]).unwrap(),
            b"lobby"
        );
        // A domain takes the first entry under it that has an icon.
        assert_eq!(favicon(&["*.example.net"]).unwrap(), b"hub");
        // A server the list keeps without one (or not at all) lets the next pattern
        // speak; hidden entries count; a port must agree.
        assert_eq!(
            favicon(&["bare.example.org", "x.org", "hidden.example.org"]).unwrap(),
            b"hidden"
        );
        assert_eq!(favicon(&["mc.example.org:25570"]).unwrap(), b"port");
        assert_eq!(favicon(&["mc.example.org:25565"]), None);
        assert_eq!(favicon(&["bare.example.org"]), None);
        assert_eq!(favicon(&[]), None);
    }

    #[test]
    fn the_player_count_tooltip_names_the_sample() {
        let sample = |names: &[&str]| {
            names
                .iter()
                .map(|n| ruthenium_protocol::status::SamplePlayer {
                    name: (*n).to_owned(),
                    id: "00000000-0000-0000-0000-000000000001".into(),
                })
                .collect()
        };
        let p = Players {
            max: 100,
            online: 5,
            sample: sample(&["§aᴀʟᴇx", "Steve"]),
        };
        let lines: Vec<String> = player_lines(&p).iter().map(StyledText::plain).collect();
        assert_eq!(lines, ["ᴀʟᴇx", "Steve", "... and 3 more ..."]);
        assert_eq!(player_lines(&p)[0].spans[0].style.color, Some(0x55FF55));
        // All of them named, or none: no "more" line.
        let p = Players { online: 2, ..p };
        assert_eq!(player_lines(&p).len(), 2);
        let p = Players {
            online: 9,
            sample: Vec::new(),
            ..p
        };
        assert!(player_lines(&p).is_empty());
    }

    /// A swap moves the servers, their pings and their rows together, saved, and the
    /// moved one selected.
    #[test]
    fn swapping_moves_the_servers_pings_and_rows_together() {
        let fonts = Fonts::new(&ruthenium_ui::modern::WEIGHTS);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("servers.dat");
        // (An empty list, so the launcher's isn't copied in.)
        ServerList::default().save(&path).unwrap();
        let mut s = Servers::open(Some(path.clone()), UiScale::new(1600, 900), &fonts, false);
        for name in ["A", "B", "C"] {
            s.add(ServerEntry::new(name, "127.0.0.1:1"));
        }
        s.sync_rows(&fonts);
        let ids: Vec<u64> = s.entries.iter().map(|e| e.id).collect();
        s.swap(2, 1);
        let names: Vec<&str> = s.list.servers.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["A", "C", "B"]);
        assert_eq!(
            s.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
            [ids[0], ids[2], ids[1]]
        );
        assert_eq!(s.screen.selected(), Some(1));
        assert_eq!(ServerList::load(&path).servers[1].name, "C");
        // Past the end: nothing.
        s.swap(2, 3);
        assert_eq!(s.list.servers[2].name, "B");
    }

    /// Of a long list only the servers that show are pinged, a few at a time, the others
    /// when they are scrolled to.
    #[test]
    fn servers_are_pinged_as_their_rows_show() {
        let fonts = Fonts::new(&ruthenium_ui::modern::WEIGHTS);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("servers.dat");
        let list = ServerList {
            servers: (0..100)
                .map(|i| ServerEntry::new(&format!("S{i}"), "127.0.0.1:1"))
                .collect(),
            hidden: Vec::new(),
        };
        list.save(&path).unwrap();
        let mut s = Servers::open(Some(path), UiScale::new(1600, 900), &fonts, false);
        let asked =
            |s: &Servers| -> Vec<usize> { (0..100).filter(|&i| s.entries[i].asked).collect() };
        let poll_until_asked = |s: &mut Servers| {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while std::time::Instant::now() < end
                && !s
                    .screen
                    .visible()
                    .all(|i| s.entries[i].ping == Ping::Failed)
            {
                s.poll();
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        assert!(asked(&s).is_empty());
        poll_until_asked(&mut s);
        let top: Vec<usize> = s.screen.visible().collect();
        assert!(top.len() > 5 && top.len() < 20, "{top:?}");
        assert_eq!(asked(&s), top);
        // At the end: the last ones too, and none of those between, even while gliding.
        s.screen.select(Some(99));
        for _ in 0..30 {
            s.screen.update(0.016);
            s.poll();
        }
        s.screen.update(10.0);
        poll_until_asked(&mut s);
        let end: Vec<usize> = s.screen.visible().collect();
        assert_eq!(end.last(), Some(&99));
        assert_eq!(asked(&s), [top, end].concat());
        // Refreshed: those that show are pinged again.
        s.refresh();
        assert!(asked(&s).is_empty());
        poll_until_asked(&mut s);
        assert!(s.entries[99].asked && !s.entries[0].asked);
    }

    /// A window that changes size (or moves to a screen of another scale) after the
    /// last ping came in still gets rows of text its new size.
    #[test]
    fn a_new_layout_has_the_rows_shaped_again() {
        let fonts = Fonts::new(&ruthenium_ui::modern::WEIGHTS);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("servers.dat");
        ServerList::default().save(&path).unwrap();
        let mut s = Servers::open(Some(path), UiScale::new(1600, 900), &fonts, false);
        s.add(ServerEntry::new("A", "127.0.0.1:1"));
        s.sync_rows(&fonts);
        s.dirty = false;
        s.layout(UiScale::new(3200, 1800), &fonts);
        assert!(s.dirty);
        assert_eq!(s.screen.scale, UiScale::new(3200, 1800));
    }

    #[test]
    fn joined_servers_are_found_by_name_and_address() {
        let mut list = ServerList::default();
        list.add(ServerEntry::new("A", "a.example"), false);
        list.add(ServerEntry::new("Minecraft Server", "a.example"), true);
        assert_eq!(
            entry_named(&mut list, "Minecraft Server", "a.example").map(|e| e.name.clone()),
            Some("Minecraft Server".into())
        );
        entry_named(&mut list, "A", "a.example")
            .unwrap()
            .accepted_code_of_conduct = 7;
        assert_eq!(list.servers[0].accepted_code_of_conduct, 7);
        assert!(entry_named(&mut list, "B", "a.example").is_none());
    }
}
