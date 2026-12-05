//! The icon of the server the player is on, for the Server Address module: the favicon
//! its server list entry keeps (`servers.dat`, refreshed by every ping of the
//! Multiplayer screen), else the one its status gives. Vanilla asks no status of a server
//! it joins, so for a server joined by its address alone (or one whose entry has no
//! icon) one status ping goes to it in the background, once a session, and only while
//! the module wants the icon; the icon shows when the answer comes.
//!
//! It is uploaded once a session with its mip levels (box-filtered from the 64 x 64
//! favicon down to one texel), so drawn smaller with the GUI's texel-exact sampler it
//! shows the level nearest its size, not every fourth texel of the full one.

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
    /// Its levels, waiting for room in the upload ring.
    Waiting(Vec<Vec<u8>>),
    Ready(TextureId),
    /// The server has none, or it could not be had.
    None,
}

/// See the module docs.
#[derive(Debug, Default)]
pub(super) struct ServerIcon {
    /// The session (by its number) the icon is for.
    session: u64,
    state: State,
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
    /// session's number and `address` the server's as typed; `want`: something shows
    /// the icon (nothing is looked for until then); `listed` gives the server list
    /// entry's favicon (PNG), if it has one.
    pub(super) fn frame(
        &mut self,
        renderer: &mut Renderer,
        session: u64,
        address: &str,
        want: bool,
        listed: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Option<u32> {
        if session != self.session {
            self.forget(renderer);
            self.session = session;
        }
        match &mut self.state {
            State::Unasked if want => {
                self.state = match listed().as_deref().and_then(crate::servers::decode_icon) {
                    Some(rgba) => State::Waiting(mip_levels(rgba, SIZE)),
                    None => match Pinger::new() {
                        Ok(p) => {
                            p.ping(0, address);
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
                                .map_or(State::None, |rgba| State::Waiting(mip_levels(rgba, SIZE))),
                        ),
                        PingEvent::Pong(_) => continue,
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
        if let State::Waiting(levels) = &self.state {
            let mips: Vec<&[u8]> = levels.iter().map(Vec::as_slice).collect();
            let desc = TextureDesc {
                mip_levels: mips.len() as u32,
                ..TextureDesc::rgba8(SIZE, SIZE)
            };
            match renderer.create_texture(desc, &mips, Arrival::NextFrame) {
                Ok(t) => self.state = State::Ready(t),
                Err(e) if e.try_again() => {}
                Err(e) => {
                    eprintln!("[ruthenium] server icon upload: {e}");
                    self.state = State::None;
                }
            }
        }
        match self.state {
            State::Ready(t) if renderer.texture_ready(t) => Some(t.index()),
            _ => None,
        }
    }

    /// Lets the icon go (its texture once the frames using it are done).
    pub(super) fn forget(&mut self, renderer: &mut Renderer) {
        if let State::Ready(t) = std::mem::take(&mut self.state) {
            renderer.destroy_texture(t);
        }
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
}
