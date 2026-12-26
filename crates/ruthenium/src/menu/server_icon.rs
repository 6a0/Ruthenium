//! The icon of the server the player is on, for the Server Address module: the favicon
//! its server list entry keeps (`servers.dat`, refreshed by every ping of the
//! Multiplayer screen), else the one its status gives. Vanilla asks no status of a server
//! it joins, so for a server joined by its address alone (or one whose entry has no
//! icon) one status ping goes to it in the background, once a session, and only while
//! the module wants the icon; the icon shows when the answer comes.
//!
//! After a transfer the icon is the target's: its list entry's if it has one, else its
//! status's (the entry the player joined from keeps the server left behind).
//!
//! It is uploaded at the size in pixels the module draws it (box-filtered from the 64 x
//! 64 favicon, the texels' parts in each pixel weighed), so the GUI's texel-exact sampler
//! shows it texel for pixel at every GUI scale: a power-of-two mip level 24, 40 or 48
//! pixels tall (GUI scales 3, 5 and 6) skipped some texels and doubled others. It is
//! made again when that size changes.

use ruthenium_gpu::{Arrival, TextureDesc, TextureId};
use ruthenium_net::ping::{PingEvent, Pinger};
use ruthenium_render::Renderer;

/// Favicons are 64 x 64 (`FaviconTexture`).
const SIZE: u32 = 64;

#[derive(Debug, Default)]
enum State {
    /// Not looked for yet.
    #[default]
    Unasked,
    /// Its status ping is under way.
    Pinging(Pinger),
    /// The favicon (premultiplied RGBA, 64 x 64).
    Found(Vec<u8>),
    /// The server has none, or it could not be had.
    None,
}

/// See the module docs.
#[derive(Debug, Default)]
pub(super) struct ServerIcon {
    /// The session (by its number) the icon is for.
    session: u64,
    state: State,
    /// The icon as uploaded, and its side in pixels.
    texture: Option<(TextureId, u32)>,
}

/// The server list entry (name and address) whose icon is the server's: after a transfer
/// none of the list's by name (`connected_to`, where it went, is looked for among the
/// entries' addresses), and the status ping goes there.
pub(super) fn server_icon_target<'a>(
    name: &'a str,
    address: &'a str,
    connected_to: &'a str,
    transferred: bool,
) -> (&'a str, &'a str) {
    if transferred {
        ("", connected_to)
    } else {
        (name, address)
    }
}

/// A premultiplied RGBA square `size` texels wide made `to` texels wide: each new
/// texel the mean of the old ones it covers, each weighed by how much of it it covers
/// (larger, a texel's edge blends its neighbours where it falls inside a new one).
pub(super) fn server_icon_resample(rgba: &[u8], size: u32, to: u32) -> Vec<u8> {
    let (n, m) = (size as usize, to.max(1) as usize);
    // What of old texel `i` new texel `j` covers, along one axis.
    let weights: Vec<Vec<(usize, f32)>> = (0..m)
        .map(|j| {
            let (a, b) = (
                j as f32 * n as f32 / m as f32,
                (j + 1) as f32 * n as f32 / m as f32,
            );
            let first = (a.floor() as usize).min(n - 1);
            let last = (b.ceil() as usize).clamp(first + 1, n);
            (first..last)
                .map(|i| {
                    (
                        i,
                        (b.min(i as f32 + 1.0) - a.max(i as f32)).max(0.0) / (b - a),
                    )
                })
                .filter(|(_, w)| *w > 0.0)
                .collect()
        })
        .collect();
    // Across, then down.
    let mut across = vec![0.0f32; n * m * 4];
    for y in 0..n {
        for (x, ws) in weights.iter().enumerate() {
            for c in 0..4 {
                across[(y * m + x) * 4 + c] = ws
                    .iter()
                    .map(|&(i, w)| f32::from(rgba[(y * n + i) * 4 + c]) * w)
                    .sum();
            }
        }
    }
    let mut out = vec![0u8; m * m * 4];
    for (y, ws) in weights.iter().enumerate() {
        for x in 0..m {
            for c in 0..4 {
                let v: f32 = ws
                    .iter()
                    .map(|&(i, w)| across[(i * m + x) * 4 + c] * w)
                    .sum();
                out[(y * m + x) * 4 + c] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// The levels of a premultiplied RGBA square `size` texels wide: itself, then each half
/// as large as the one before (the mean of each 2 x 2 texels), down to one texel.
pub(super) fn mip_levels(rgba: Vec<u8>, size: u32) -> Vec<Vec<u8>> {
    let mut levels = vec![rgba];
    let mut w = size as usize;
    while w > 1 {
        let prev = levels.last().expect("one level at least");
        let half = w / 2;
        let mut next = Vec::with_capacity(half * half * 4);
        for y in 0..half {
            for x in 0..half {
                for c in 0..4 {
                    let at = |dx: usize, dy: usize| {
                        u32::from(prev[((2 * y + dy) * w + 2 * x + dx) * 4 + c])
                    };
                    let sum = at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1);
                    next.push(((sum + 2) / 4) as u8);
                }
            }
        }
        levels.push(next);
        w = half;
    }
    levels
}

impl ServerIcon {
    /// The icon's texture index for this frame, if it may be drawn. `session` is the
    /// session's number and `address` the server's as typed (or where a transfer went);
    /// `pixels`: how many pixels tall it is drawn; `want`: something shows the icon
    /// (nothing is looked for until then, and nothing kept on the GPU after); `listed`
    /// gives the server list entry's favicon (PNG), if it has one.
    pub(super) fn frame(
        &mut self,
        renderer: &mut Renderer,
        session: u64,
        address: &str,
        pixels: u32,
        want: bool,
        listed: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Option<u32> {
        if session != self.session {
            self.forget(renderer);
            self.session = session;
        }
        if !want {
            self.rest(renderer);
            return None;
        }
        match &mut self.state {
            State::Unasked => {
                self.state = match listed().as_deref().and_then(crate::servers::decode_icon) {
                    Some(rgba) => State::Found(rgba),
                    None => match Pinger::new() {
                        Ok(p) => {
                            // (Its only ping: there is room.)
                            let _ = p.ping(0, address);
                            State::Pinging(p)
                        }
                        Err(e) => {
                            eprintln!("[ruthenium] no ping for the server's icon: {e}");
                            State::None
                        }
                    },
                };
            }
            State::Pinging(p) => {
                let mut found = None;
                for (_, event) in p.poll() {
                    found = match event {
                        PingEvent::Status(s) => Some(
                            s.favicon
                                .as_deref()
                                .and_then(crate::servers::decode_icon)
                                .map_or(State::None, State::Found),
                        ),
                        PingEvent::Pong(_) | PingEvent::NoPong => continue,
                        PingEvent::Failed(e) => {
                            eprintln!("[ruthenium] can't ping {address} for its icon: {e}");
                            Some(State::None)
                        }
                        PingEvent::Legacy(_) => Some(State::None),
                    };
                    break;
                }
                // (Dropping the pinger stops what is left of its ping.)
                if let Some(state) = found {
                    self.state = state;
                }
            }
            _ => {}
        }
        let pixels = pixels.clamp(1, 4 * SIZE);
        if let State::Found(rgba) = &self.state
            && self.texture.is_none_or(|(_, side)| side != pixels)
        {
            let texels = server_icon_resample(rgba, SIZE, pixels);
            let desc = TextureDesc::rgba8(pixels, pixels);
            match renderer.create_texture(desc, &[&texels], Arrival::NextFrame) {
                Ok(t) => {
                    if let Some((old, _)) = self.texture.replace((t, pixels)) {
                        renderer.destroy_texture(old);
                    }
                }
                // (The one of the old size is drawn meanwhile.)
                Err(e) if e.try_again() => {}
                Err(e) => {
                    eprintln!("[ruthenium] server icon upload: {e}");
                    self.state = State::None;
                }
            }
        }
        match self.texture {
            Some((t, _)) if renderer.texture_ready(t) => Some(t.index()),
            _ => None,
        }
    }

    /// Lets the icon go (its texture once the frames using it are done).
    pub(super) fn forget(&mut self, renderer: &mut Renderer) {
        self.rest(renderer);
        self.state = State::Unasked;
    }

    /// Nothing shows the icon now: its texture goes, and a ping under way. What was found
    /// is kept for the session, for when the icon shows again.
    pub(super) fn rest(&mut self, renderer: &mut Renderer) {
        if let Some(t) = self.unshown() {
            renderer.destroy_texture(t);
        }
    }

    /// See [`Self::rest`]: the texture to let go.
    fn unshown(&mut self) -> Option<TextureId> {
        if matches!(self.state, State::Pinging(_)) {
            self.state = State::Unasked;
        }
        self.texture.take().map(|(t, _)| t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_halve_down_to_one_texel() {
        // Two by two texels of a 4 x 4 square, each a colour of its own.
        let mut rgba = Vec::new();
        for y in 0..4u8 {
            for x in 0..4u8 {
                rgba.extend_from_slice(&[x * 60, y * 60, 255, if x < 2 { 255 } else { 0 }]);
            }
        }
        let levels = mip_levels(rgba, 4);
        assert_eq!(levels.iter().map(Vec::len).collect::<Vec<_>>(), [64, 16, 4]);
        // The top left texel of the second level: the mean of four, rounded.
        assert_eq!(&levels[1][..4], &[30, 30, 255, 255]);
        assert_eq!(&levels[1][4..8], &[150, 30, 255, 0]);
        assert_eq!(&levels[2][..], &[90, 90, 255, 128]);
        assert_eq!(mip_levels(vec![1, 2, 3, 4], 1), [vec![1, 2, 3, 4]]);
        assert_eq!(mip_levels(vec![0; 64 * 64 * 4], 64).len(), 7);
    }

    #[test]
    fn the_icon_is_made_as_large_as_it_is_drawn() {
        // Columns of four texels, each its own shade, made three pixels wide: each
        // pixel takes one and a third columns, weighed.
        let mut rgba = Vec::new();
        for _y in 0..4 {
            for x in 0..4u8 {
                rgba.extend_from_slice(&[x * 60, 0, 0, 255]);
            }
        }
        let out = server_icon_resample(&rgba, 4, 3);
        assert_eq!(out.len(), 3 * 3 * 4);
        let row: Vec<u8> = out[..12].chunks(4).map(|t| t[0]).collect();
        // (0 + 60/3) / (4/3) = 15; (60 * 2/3 + 120 * 2/3) / (4/3) = 90; 165.
        assert_eq!(row, [15, 90, 165]);
        assert!(out.chunks(4).all(|t| t[3] == 255));
        // The same size, texel for texel; a texel made two pixels.
        assert_eq!(server_icon_resample(&rgba, 4, 4), rgba);
        let large = server_icon_resample(&rgba, 4, 8);
        let row: Vec<u8> = large[..32].chunks(4).map(|t| t[0]).collect();
        assert_eq!(row, [0, 0, 60, 60, 120, 120, 180, 180]);
        // A 64-texel favicon at text height, GUI scales 1 to 6: as many pixels.
        for scale in 1..=6 {
            let side = 8 * scale;
            let out = server_icon_resample(&vec![128; 64 * 64 * 4], 64, side);
            assert_eq!(out.len() as u32, side * side * 4);
            assert!(out.iter().all(|v| *v == 128), "{scale}");
        }
    }

    #[test]
    fn an_icon_nothing_shows_keeps_no_texture_and_no_ping() {
        let mut icon = ServerIcon {
            session: 1,
            state: State::Found(vec![7; 4]),
            texture: Some((TextureId::MISSING, 16)),
        };
        assert_eq!(icon.unshown(), Some(TextureId::MISSING));
        assert!(icon.texture.is_none());
        // (Found once a session: shown again without another ping.)
        assert!(matches!(&icon.state, State::Found(rgba) if rgba == &[7; 4]));
        assert_eq!(icon.unshown(), None);
        icon.state = State::Pinging(Pinger::new().unwrap());
        assert_eq!(icon.unshown(), None);
        assert!(matches!(icon.state, State::Unasked));
    }

    #[test]
    fn after_a_transfer_the_icon_is_the_targets() {
        let joined = server_icon_target("Hub", "hub.example.org", "hub.example.org:25565", false);
        assert_eq!(joined, ("Hub", "hub.example.org"));
        let moved = server_icon_target("Hub", "hub.example.org", "game.example.org:25570", true);
        assert_eq!(moved, ("", "game.example.org:25570"));
    }
}
