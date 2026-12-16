//! The names over heads: where their glyphs lie, and how a name is turned to the camera.

use ruthenium_assets::Font;
use ruthenium_protocol::text::Style;

use super::affine::Affine;
use super::sign::{self, Ink, TextLayout, TextQuad};

/// How large a unit of the text is, in blocks (`EntityRenderer.NAMETAG_SCALE`).
const SCALE: f32 = 0.025;
/// How far over the top of its entity a name is, in blocks.
const ABOVE: f32 = 0.5;
/// How far a name is lifted over what stands below it, in blocks: a line and a bit.
pub(crate) const LINE: f32 = 9.0 * 1.15 * 0.025;
/// How far before its shadow a glyph lies when it has one, in the text's units
/// (`Font.SHADOW_DEPTH`, `BakedSheetGlyph.java:105`).
const SHADOW_DEPTH: f32 = 0.03;
/// How far behind the text its background lies, in the text's units.
const BEHIND: f32 = -0.01;
const WHITE: u32 = 0xFF_FFFF;
/// The light a name that is seen through walls has at least where it is not.
pub(crate) const EMISSION: u8 = 2;
/// From how far a sneaking entity's name is seen, in blocks.
pub(crate) const DISCRETE_DISTANCE: f64 = 32.0;

/// How names over heads are drawn: the game's way ([`NametagStyle::default`]), or as the
/// Nametags module has them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NametagStyle {
    /// How much the box behind a name covers, 0 to 1 (the game's:
    /// `getBackgroundOpacity(0.25F)`, `SubmitNodeCollection.java:138`: a quarter, or Text
    /// Background Opacity where Text Background is Everywhere; the client works it out).
    pub background: f32,
    /// The text casts a shadow (the game's names do not: `SubmitNodeCollection.java:165`
    /// makes them with `dropShadow` false).
    pub shadow: bool,
    /// How large names are drawn (1: the game's size); they stand where the game's do.
    pub scale: f32,
    /// The player's own name over its head while the camera is not in its eyes (the game
    /// never shows it: `LivingEntityRenderer.java:224`, `entity != getCameraEntity()`).
    pub own: bool,
}

impl Default for NametagStyle {
    fn default() -> NametagStyle {
        NametagStyle {
            background: 0.25,
            shadow: false,
            scale: 1.0,
            own: false,
        }
    }
}

impl NametagStyle {
    /// How much the box behind a name covers, of 255 (`ARGB.color(float, int)`: the
    /// share times 255, rounded down).
    pub(crate) fn background_alpha(&self) -> u8 {
        (self.background.clamp(0.0, 1.0) * 255.0).floor() as u8
    }

    /// How much a name seen through walls (or its sneaking owner's) covers, of 255:
    /// half way from the background's to whole, at least half
    /// (`SubmitNodeCollection.java:140`).
    pub(crate) fn text_alpha(&self) -> u8 {
        let background = self.background.clamp(0.0, 1.0);
        (((background + 0.75) * 0.5).max(0.5) * 255.0).floor() as u8
    }
}

/// One line over a head, laid out.
#[derive(Debug, Default)]
pub(crate) struct NameLine {
    /// Its glyphs and bars, whole.
    pub solid: Vec<TextQuad>,
    /// What lies behind it, then the same glyphs and bars, covering half.
    pub sheer: Vec<TextQuad>,
    /// Some of its characters change every frame.
    pub obfuscated: bool,
}

/// Lays out a line `offset` units below its place, centred, drawn as `style` has it.
pub(crate) fn layout(
    line: &[(char, Style)],
    offset: i32,
    font: &Font,
    pick: &mut dyn FnMut(usize) -> usize,
    style: &NametagStyle,
) -> NameLine {
    // (The width is a whole number; its half need not be.)
    let left = -sign::width(line, font).ceil() / 2.0;
    let top = offset as f32;
    let mut out = TextLayout::default();
    let end = sign::line(&mut out, line, font, pick, [left, top], WHITE);
    let background = TextQuad {
        place: [left - 1.0, top - 1.0, end, top + 9.0],
        slant: [0.0; 2],
        nearer: BEHIND,
        colour: 0,
        alpha: style.background_alpha(),
        ink: Ink::Bar,
        around: 0.0,
    };
    let text_alpha = style.text_alpha();
    // (What is seen through walls has no shadow: drawn over the name's own shadowed
    // glyphs, partly covering, its shadows would grey them.)
    let sheer = std::iter::once(background)
        .chain(out.text.iter().map(|q| TextQuad {
            alpha: text_alpha,
            ..*q
        }))
        .collect();
    if style.shadow {
        out.text = with_shadows(&out.text);
    }
    NameLine {
        solid: out.text,
        sheer,
        obfuscated: out.obfuscated,
    }
}

/// Glyphs and bars with their shadows first, as the game's font draws text with a
/// shadow (`BakedSheetGlyph.renderChar`, `BakedSheetGlyph.java:87-112`): a unit to the
/// right and down, a quarter as bright (`Font.java:357`, `ARGB.scaleRGB`), where the
/// glyph was; the glyph itself a little before it.
fn with_shadows(text: &[TextQuad]) -> Vec<TextQuad> {
    let shadows = text.iter().map(|q| TextQuad {
        place: [
            q.place[0] + 1.0,
            q.place[1] + 1.0,
            q.place[2] + 1.0,
            q.place[3] + 1.0,
        ],
        colour: (q.colour >> 2) & 0x3F_3F3F,
        ..*q
    });
    let glyphs = text.iter().map(|q| TextQuad {
        nearer: q.nearer + SHADOW_DEPTH,
        ..*q
    });
    shadows.chain(glyphs).collect()
}

/// Shared 3×3 camera-facing billboard basis and base Y offset for all nametags in a frame
/// (avoids recomputing 9 multiplies + `raise` 400× per frame in `gather_players`).
#[inline]
pub(crate) fn basis([forward, right, up]: [[f32; 3]; 3], scale: f32) -> ([[f32; 3]; 3], f32) {
    let unit = SCALE * scale;
    let base_y = ABOVE + 9.0 * SCALE * (scale - 1.0);
    let rows = std::array::from_fn(|i| [right[i] * unit, -up[i] * unit, -forward[i] * unit]);
    (rows, base_y)
}

/// Builds a nametag's `Affine` from a precomputed frame `basis` and per-tag world `origin`.
#[inline]
pub(crate) fn affine_from_basis(basis: &[[f32; 3]; 3], origin: [f32; 3]) -> Affine {
    Affine([
        [basis[0][0], basis[0][1], basis[0][2], origin[0]],
        [basis[1][0], basis[1][1], basis[1][2], origin[1]],
        [basis[2][0], basis[2][1], basis[2][2], origin[2]],
    ])
}

/// From a name's own space (y runs down) to blocks from the camera: over `top`, the top
/// of its entity, `lift` blocks higher, facing a camera that looks along `forward` and
/// has `right` and `up` as its other axes; `scale` times the game's size, the foot of
/// its line where the game's is (a larger name grows upwards, away from the head).
#[cfg(test)]
pub(crate) fn transform(
    top: [f32; 3],
    lift: f32,
    axes: [[f32; 3]; 3],
    scale: f32,
) -> Affine {
    let (rows, base_y) = basis(axes, scale);
    affine_from_basis(&rows, [top[0], top[1] + base_y + lift * scale, top[2]])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruthenium_assets::font::Glyph;

    /// Every character six wide, a space four and a half.
    fn font() -> Font {
        let space = Glyph {
            advance: 4.5,
            picture: None,
            ..Glyph::MISSING
        };
        Font::of_glyphs([(' ', space)])
    }

    fn styled(s: &str, style: Style) -> Vec<(char, Style)> {
        s.chars().map(|c| (c, style)).collect()
    }

    #[test]
    fn a_name_is_centred_on_its_whole_width() {
        // Three characters and a space: 22.5 wide, 23 as a whole number.
        let line = styled("ab c", Style::default());
        let laid = layout(&line, 0, &font(), &mut |_| 0, &NametagStyle::default());
        assert_eq!(laid.solid.len(), 3);
        assert_eq!(laid.solid[0].place[0], -11.5);
        assert_eq!(laid.solid[2].place[0], -11.5 + 6.0 + 6.0 + 4.5);
        // What lies behind reaches a unit to the left and above, to the pen's end and to
        // the line's foot.
        let background = laid.sheer[0];
        assert_eq!(background.place, [-12.5, -1.0, 11.0, 9.0]);
        assert_eq!((background.colour, background.alpha), (0, 63));
        assert_eq!((background.ink, background.nearer), (Ink::Bar, -0.01));
        assert_eq!(laid.sheer.len(), 4);
        for (whole, seen_through) in laid.solid.iter().zip(&laid.sheer[1..]) {
            assert_eq!((whole.alpha, seen_through.alpha), (255, 127));
            assert_eq!(whole.place, seen_through.place);
            assert_eq!(whole.colour, 0xFF_FFFF);
        }
        assert!(!laid.obfuscated);
    }

    #[test]
    fn a_name_keeps_its_colours_and_can_stand_higher() {
        let red = Style {
            color: Some(0xFF_5555),
            underlined: true,
            ..Style::default()
        };
        let mut line = styled("ab", red);
        line.extend(styled("c", Style::default()));
        let laid = layout(&line, -10, &font(), &mut |_| 0, &NametagStyle::default());
        // Three glyphs, then the bar under the two.
        assert_eq!(laid.solid.len(), 5);
        assert_eq!(laid.solid[0].colour, 0xFF_5555);
        assert_eq!(laid.solid[2].colour, 0xFF_FFFF);
        assert_eq!(laid.solid[3].ink, Ink::Bar);
        assert_eq!(laid.solid[3].place[1], -10.0 + 8.0);
        assert_eq!(laid.sheer[0].place, [-10.0, -11.0, 9.0, -1.0]);
        // Nothing to write is still something to lie behind.
        let empty = layout(&[], 0, &font(), &mut |_| 0, &NametagStyle::default());
        assert!(empty.solid.is_empty());
        assert_eq!(empty.sheer[0].place, [-1.0, -1.0, 0.0, 9.0]);
    }

    #[test]
    fn a_name_faces_the_camera() {
        // A camera that looks north (towards -z): east is to its right.
        let axes = [[0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let t = transform([3.0, 1.8, -5.0], 0.0, axes, 1.0);
        assert_eq!(t.point([0.0; 3]), [3.0, 2.3, -5.0]);
        // The text's right is the camera's, its down is down, and its front faces back
        // at the camera.
        let moved = |p: [f32; 3]| {
            let q = t.point(p);
            [q[0] - 3.0, q[1] - 2.3, q[2] + 5.0]
        };
        assert_eq!(moved([40.0, 0.0, 0.0]), [1.0, 0.0, 0.0]);
        assert_eq!(moved([0.0, 40.0, 0.0]), [0.0, -1.0, 0.0]);
        assert_eq!(moved([0.0, 0.0, 40.0]), [0.0, 0.0, 1.0]);
        // Lifted over a line below it.
        let lifted = transform([3.0, 1.8, -5.0], LINE, axes, 1.0);
        assert_eq!(lifted.point([0.0; 3])[1], 1.8 + 0.5 + 0.25875);
    }

    #[test]
    fn the_style_sets_the_background_and_the_text_seen_through_as_the_game_would() {
        // The game's: a quarter behind, half for what is seen through walls.
        let vanilla = NametagStyle::default();
        assert_eq!(
            (vanilla.background_alpha(), vanilla.text_alpha()),
            (63, 127)
        );
        let at = |background| NametagStyle {
            background,
            ..vanilla
        };
        // floor(x * 255), and the text half way to whole, at least half.
        for (share, behind, text) in [
            (0.0, 0, 127),
            (0.1, 25, 127),
            (0.5, 127, 159),
            (1.0, 255, 223),
        ] {
            assert_eq!(
                (at(share).background_alpha(), at(share).text_alpha()),
                (behind, text),
                "{share}"
            );
        }
        let line = styled("ab", Style::default());
        let laid = layout(&line, 0, &font(), &mut |_| 0, &at(0.5));
        assert_eq!(laid.sheer[0].alpha, 127);
        assert!(laid.sheer[1..].iter().all(|q| q.alpha == 159));
        assert!(laid.solid.iter().all(|q| q.alpha == 255));
    }

    #[test]
    fn a_shadow_lies_a_unit_down_and_right_a_quarter_as_bright_behind_its_glyph() {
        let red = Style {
            color: Some(0xFF_5555),
            underlined: true,
            ..Style::default()
        };
        let line = styled("ab", red);
        let plain = layout(&line, 0, &font(), &mut |_| 0, &NametagStyle::default());
        let style = NametagStyle {
            shadow: true,
            ..NametagStyle::default()
        };
        let laid = layout(&line, 0, &font(), &mut |_| 0, &style);
        // Two glyphs and the bars under them, each with its shadow first.
        let n = plain.solid.len();
        assert_eq!(n, 4);
        assert_eq!(laid.solid.len(), 2 * n);
        for (k, q) in plain.solid.iter().enumerate() {
            let (shadow, glyph) = (laid.solid[k], laid.solid[n + k]);
            assert_eq!(shadow.place, q.place.map(|v| v + 1.0));
            assert_eq!(shadow.colour, 0x3F_1515);
            assert_eq!(
                (shadow.nearer, shadow.alpha, shadow.ink),
                (q.nearer, q.alpha, q.ink)
            );
            assert_eq!(glyph.place, q.place);
            assert_eq!(glyph.colour, q.colour);
            assert_eq!(glyph.nearer, q.nearer + 0.03);
        }
        // Seen through walls: the background, then the glyphs and bars without their
        // shadows (drawn over the name's own, they would grey its glyphs), half covering.
        assert_eq!(laid.sheer.len(), 1 + n);
        for (k, q) in plain.solid.iter().enumerate() {
            assert_eq!(laid.sheer[1 + k].place, q.place);
            assert_eq!(
                (laid.sheer[1 + k].colour, laid.sheer[1 + k].alpha),
                (q.colour, 127)
            );
        }
        // The game's own: no shadow.
        assert!(plain.solid.iter().all(|q| q.colour == 0xFF_5555));
    }

    #[test]
    fn a_larger_name_grows_upwards_from_where_the_games_stands() {
        let axes = [[0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let foot = |t: &Affine| t.point([0.0, 9.0, 0.0])[1];
        let head = |t: &Affine| t.point([0.0, -1.0, 0.0])[1];
        let game = transform([0.0, 1.8, 0.0], 0.0, axes, 1.0);
        let double = transform([0.0, 1.8, 0.0], 0.0, axes, 2.0);
        assert!((foot(&double) - foot(&game)).abs() < 1e-6);
        assert!((head(&double) - foot(&double) - 2.0 * (head(&game) - foot(&game))).abs() < 1e-6);
        // The line over what is below it is lifted as far again.
        let over = transform([0.0, 1.8, 0.0], LINE, axes, 2.0);
        assert!((foot(&over) - foot(&double) - 2.0 * LINE).abs() < 1e-6);
        // Width as well as height.
        let right = |t: &Affine| t.point([40.0, 0.0, 0.0])[0] - t.point([0.0; 3])[0];
        assert_eq!((right(&game), right(&double)), (1.0, 2.0));
    }
}
