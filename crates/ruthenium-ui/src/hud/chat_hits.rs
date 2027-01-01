//! What is under the pointer in the chat screen's chat (`ChatComponent.captureClickableText`
//! through `ActiveTextCollector.ClickableStyleFinder`, and the hover scan of
//! `GuiGraphicsExtractor.RenderingTextCollector`): each line's text as `Font.PreparedText`
//! lays it out, its bounds under the chat's pose first (`GuiTextRenderState.bounds`,
//! `ScreenRectangle.transformMaxBounds`), then the pointer taken back through the pose and
//! tried on every glyph's active area, then every space's (`findElementUnderCursor`): the
//! last that does what is asked wins. The pose is JOML's `Matrix3x2f`, its sums as JOML
//! makes them, so the edges fall on the same units.
//!
//! The HUD keeps the glyphs of the lines that do anything ([`HitLine`]); the screen asks
//! where a click lands and what the pointer is over, between frames. Other parts of the
//! chat (a message tag's bar) add areas with a text to show ([`ChatTip`]).
//!
//! An obfuscated character is tried as itself, not as the random one of its width drawn.

use std::sync::Arc;

use ruthenium_assets::Font;
use ruthenium_assets::font::Glyph;
use ruthenium_protocol::nbt::Tag;
use ruthenium_protocol::text::{Active, Style};

use super::font_of;
use super::text::TextLine;

/// A 2D pose (`Matrix3x2f`: `x' = m00 x + m10 y + m20`, `y' = m01 x + m11 y + m21`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChatPose {
    pub m00: f32,
    pub m01: f32,
    pub m10: f32,
    pub m11: f32,
    pub m20: f32,
    pub m21: f32,
}

impl ChatPose {
    /// No move and no scale (`new Matrix3x2f()`, `ClickableStyleFinder`'s first pose): a
    /// screen's own text, where it is laid out.
    pub const IDENTITY: ChatPose = ChatPose {
        m00: 1.0,
        m01: 0.0,
        m10: 0.0,
        m11: 1.0,
        m20: 0.0,
        m21: 0.0,
    };

    /// The chat's pose (`ChatComponent.extractRenderState`): `scale(s, s)`, then
    /// `translate(4, 0)`.
    pub fn chat(scale: f32) -> ChatPose {
        ChatPose {
            m00: scale,
            m01: 0.0,
            m10: 0.0,
            m11: scale,
            m20: scale * 4.0 + 0.0 * 0.0 + 0.0,
            m21: 0.0 * 4.0 + scale * 0.0 + 0.0,
        }
    }

    /// The pose after the part it is in was moved: `to + (p - from) * s`.
    pub fn moved(self, from: [f32; 2], to: [f32; 2], s: f32) -> ChatPose {
        ChatPose {
            m00: self.m00 * s,
            m01: self.m01 * s,
            m10: self.m10 * s,
            m11: self.m11 * s,
            m20: to[0] + (self.m20 - from[0]) * s,
            m21: to[1] + (self.m21 - from[1]) * s,
        }
    }

    /// `transformPosition`.
    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.m00 * x + self.m10 * y + self.m20,
            self.m01 * x + self.m11 * y + self.m21,
        )
    }

    /// `invert`.
    pub fn invert(&self) -> ChatPose {
        let s = 1.0 / (self.m00 * self.m11 - self.m01 * self.m10);
        ChatPose {
            m00: self.m11 * s,
            m01: -self.m01 * s,
            m10: -self.m10 * s,
            m11: self.m00 * s,
            m20: (self.m10 * self.m21 - self.m20 * self.m11) * s,
            m21: (self.m20 * self.m01 - self.m00 * self.m21) * s,
        }
    }

    /// The pointer in the pose's own units (`invert(...).transformPosition`).
    pub fn local(&self, (x, y): (i32, i32)) -> (f32, f32) {
        self.invert().apply(x as f32, y as f32)
    }
}

/// A chat line that does something, as it was drawn: under `pose`, its text's left at
/// `x` and its top at `y`, at `opacity`; its characters' glyphs and styles.
#[derive(Debug, Clone, PartialEq)]
pub struct HitLine {
    pub pose: ChatPose,
    pub x: i32,
    pub y: i32,
    pub opacity: f32,
    pub chars: Vec<(Glyph, Style)>,
    /// What the styles' [`Style::active`] are.
    pub actives: Arc<[Active]>,
}

impl HitLine {
    /// `line` drawn so, if anything in it does anything.
    pub fn of(
        line: &TextLine,
        font: &Font,
        pose: ChatPose,
        (x, y): (i32, i32),
        opacity: f32,
    ) -> Option<HitLine> {
        if !line.chars.iter().any(|(_, s)| s.active.is_some()) {
            return None;
        }
        Some(HitLine {
            pose,
            x,
            y,
            opacity,
            chars: line
                .chars
                .iter()
                .map(|&(c, s)| (font_of(font, s).glyph(c), s))
                .collect(),
            actives: line.actives.clone(),
        })
    }

    /// The styles under the pointer, in the order `findElementUnderCursor` hands them out,
    /// drawn at `opacity`.
    fn under(&self, (px, py): (i32, i32), opacity: f32, mut found: impl FnMut(Style)) {
        // Most lines have nothing level with the pointer, and end here. (Glyph by glyph:
        // a pack's may be far taller than the line. The unit more is for what bold and
        // the shadow add.)
        let (lx, ly) = self.pose.local((px, py));
        let level = |g: &Glyph| {
            let (top, bottom) = g.picture.map_or((0.0, 9.0), |p| (p.top, p.bottom));
            let y = ly - self.y as f32;
            y >= top - 1.0 && y < bottom + g.shadow_offset.abs() + 1.0
        };
        if !self.chars.iter().any(|(g, _)| level(g)) {
            return;
        }
        let alpha = mth_floor(opacity * 255.0) as u32 & 0xFF;
        let text_alpha = alpha as f32 / 255.0;
        let has_shadow = |s: &Style| match s.shadow {
            // (`getShadowColor`: the text's own shadow, scaled by its alpha.)
            Some(c) if text_alpha != 1.0 => {
                let a = mth_floor(text_alpha * ((c >> 24) as f32 / 255.0) * 255.0) as u32;
                (a << 24 | c & 0x00FF_FFFF) != 0
            }
            Some(c) => c != 0,
            None => true,
        };
        let (mut left, mut top) = (f32::MAX, f32::MAX);
        let (mut right, mut bottom) = (-f32::MAX, -f32::MAX);
        let mut mark = |l: f32, t: f32, r: f32, b: f32| {
            left = left.min(l);
            top = top.min(t);
            right = right.max(r);
            bottom = bottom.max(b);
        };
        let mut glyphs: Vec<([f32; 4], Style)> = Vec::new();
        let mut empty: Vec<([f32; 4], Style)> = Vec::new();
        let (mut x, y) = (self.x as f32, self.y as f32);
        let mut previous: Option<Style> = None;
        for &(g, style) in &self.chars {
            let bold = style.bold;
            let advance = g.advance(bold);
            // (A run of one style starts at position 0: its lines start a unit before it.)
            let effect_x0 = if previous != Some(style) { x - 1.0 } else { x };
            previous = Some(style);
            let shadow = has_shadow(&style);
            let so = if shadow { g.shadow_offset } else { 0.0 };
            match g.picture {
                Some(p) => {
                    let thick = if bold { 0.1 } else { 0.0 };
                    let shear_top = 1.0 - 0.25 * p.top;
                    let shear_bottom = 1.0 - 0.25 * p.bottom;
                    let (italic_min, italic_max) = if style.italic {
                        (shear_top.min(shear_bottom), shear_top.max(shear_bottom))
                    } else {
                        (0.0, 0.0)
                    };
                    let l = x + 0.0 + italic_min - thick;
                    let t = y + p.top - thick;
                    let r = x + p.right + so + italic_max + thick;
                    let b = y + p.bottom + so + thick;
                    mark(l, t, r, b);
                    glyphs.push(([l, t, x + advance, b], style));
                }
                None => {
                    let t = y + 7.0 - 7.0;
                    empty.push(([x, t, x + advance, t + 9.0], style));
                }
            }
            if style.strikethrough {
                mark(effect_x0, y + 4.5 - 1.0, x + advance + so, y + 4.5 + so);
            }
            if style.underlined {
                mark(effect_x0, y + 9.0 - 1.0, x + advance + so, y + 9.0 + so);
            }
            x += advance;
        }
        if left >= right || top >= bottom {
            return;
        }
        let (l, t) = (mth_floor(left), mth_floor(top));
        let (w, h) = (mth_ceil(right) - l, mth_ceil(bottom) - t);
        let corners = [(l, t), (l + w, t), (l, t + h), (l + w, t + h)]
            .map(|(cx, cy)| self.pose.apply(cx as f32, cy as f32));
        let min_x = corners.iter().map(|c| c.0).fold(f32::MAX, f32::min);
        let max_x = corners.iter().map(|c| c.0).fold(-f32::MAX, f32::max);
        let min_y = corners.iter().map(|c| c.1).fold(f32::MAX, f32::min);
        let max_y = corners.iter().map(|c| c.1).fold(-f32::MAX, f32::max);
        let (bx, by) = (mth_floor(min_x), mth_floor(min_y));
        let (bw, bh) = (mth_ceil(max_x - min_x), mth_ceil(max_y - min_y));
        if !(px >= bx && px < bx + bw && py >= by && py < by + bh) {
            return;
        }
        for (r, style) in glyphs.iter().chain(&empty) {
            if lx >= r[0] && lx < r[2] && ly >= r[1] && ly < r[3] {
                found(*style);
            }
        }
    }
}

/// `Mth.floor` and `Mth.ceil` of a float.
fn mth_floor(v: f32) -> i32 {
    v.floor() as i32
}

fn mth_ceil(v: f32) -> i32 {
    v.ceil() as i32
}

/// An area of the chat with a text to show over it (a message tag's bar or icon,
/// `ChatComponent.DrawingFocusedGraphicsAccess.handleTag`): `x0, y0, x1, y1` under `pose`.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatTip {
    pub pose: ChatPose,
    pub rect: [i32; 4],
    pub text: Arc<Tag>,
}

/// What is asked of the text under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatFind {
    /// A click: text with a click event, or with Shift text with an insertion
    /// (`ClickableStyleFinder.includeInsertions`).
    Click { insertions: bool },
    /// The pointer over text with a hover event.
    Hover,
}

/// What the pointer is over in the chat: a tip's text, or what text does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChatHover<'a> {
    Tip(&'a Arc<Tag>),
    Text(&'a Active),
}

/// The chat screen's chat as it was drawn, for the pointer: the lines that do anything,
/// the highest first (the order they are drawn in), and the areas with a text to show.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatHits {
    pub lines: Vec<HitLine>,
    pub tips: Vec<ChatTip>,
}

impl ChatHits {
    /// What the text under `pointer` (GUI units) does, for `what`: the last found
    /// across the lines.
    pub fn find(&self, pointer: (i32, i32), what: ChatFind) -> Option<&Active> {
        let mut found = None;
        for line in &self.lines {
            // (The finder draws at full strength; the hover scan as the line is drawn.)
            let opacity = match what {
                ChatFind::Click { .. } => 1.0,
                ChatFind::Hover => line.opacity,
            };
            line.under(pointer, opacity, |style| {
                let Some(a) = style.active.and_then(|i| line.actives.get(i as usize)) else {
                    return;
                };
                let takes = match what {
                    ChatFind::Click { insertions } => {
                        a.click.is_some() || insertions && a.insertion.is_some()
                    }
                    ChatFind::Hover => a.hover.is_some(),
                };
                if takes {
                    found = Some(a);
                }
            });
        }
        found
    }

    /// What shows over the pointer: the first tip it is on (`setTooltipForNextFrame` keeps
    /// the first asked for), else the text it is over with a hover event.
    pub fn hover(&self, pointer: (i32, i32)) -> Option<ChatHover<'_>> {
        for tip in &self.tips {
            let (x, y) = tip.pose.local(pointer);
            let [x0, y0, x1, y1] = tip.rect.map(|v| v as f32);
            if x >= x0 && x < x1 && y >= y0 && y < y1 {
                return Some(ChatHover::Tip(&tip.text));
            }
        }
        self.find(pointer, ChatFind::Hover).map(ChatHover::Text)
    }

    /// Everything moved with the part it is in ([`ChatPose::moved`]).
    pub(super) fn moved(&mut self, from: [f32; 2], to: [f32; 2], s: f32) {
        for l in &mut self.lines {
            l.pose = l.pose.moved(from, to, s);
        }
        for t in &mut self.tips {
            t.pose = t.pose.moved(from, to, s);
        }
    }
}

/// The chat screen's edit box as it was drawn: the text shown from `from` (a byte
/// offset), the advance of each character from there, and where the box is (its text
/// begins at its left), how wide, and its top.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EditShown {
    pub from: usize,
    pub advances: Vec<f32>,
    pub x: i32,
    pub width: i32,
    pub top: i32,
}

impl EditShown {
    /// `EditBox.findClickedPositionInText`: where in `value` a click at `x` (GUI units)
    /// puts the caret, a byte offset (`plainSubstrByWidth` of what shows).
    pub fn position(&self, value: &str, x: f64) -> usize {
        let room = (x.floor() as i32 - self.x).min(self.width);
        let mut from = self.from.min(value.len());
        while !value.is_char_boundary(from) {
            from -= 1;
        }
        let mut used = 0.0f32;
        for ((i, _), advance) in value[from..].char_indices().zip(&self.advances) {
            used += advance;
            if used > room as f32 {
                return from + i;
            }
        }
        // (Past what was drawn, the text's end.)
        let drawn: usize = value[from..]
            .chars()
            .take(self.advances.len())
            .map(char::len_utf8)
            .sum();
        from + drawn
    }
}

/// (The golden's font and generator are shared with the dialogs' body text test.)
#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use ruthenium_assets::font::Picture;
    use ruthenium_protocol::dialog::ClickEvent;
    use ruthenium_protocol::text::HoverEvent;

    /// The shared generator (`ChatHitsGolden.java`): a 64-bit LCG.
    pub(crate) struct Gen(pub(crate) u64);

    impl Gen {
        pub(crate) fn next(&mut self, n: u32) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) % u64::from(n)) as u32
        }
    }

    /// "abcdefghij", an accented letter taller than the line, and a space: the golden's
    /// made-up glyphs.
    pub(crate) const CHARS: [char; 12] = [
        'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', '\u{e9}', ' ',
    ];

    pub(crate) fn font() -> Font {
        Font::of_glyphs(CHARS.iter().enumerate().map(|(k, &c)| {
            let glyph = if c == ' ' {
                Glyph {
                    advance: 4.0,
                    bold_offset: 1.0,
                    shadow_offset: 1.0,
                    picture: None,
                }
            } else if c == '\u{e9}' {
                Glyph {
                    advance: 6.0,
                    bold_offset: 1.0,
                    shadow_offset: 1.0,
                    picture: Some(Picture {
                        right: 5.0,
                        top: -3.0,
                        bottom: 8.0,
                        width: 1,
                        height: 1,
                    }),
                }
            } else {
                let half = if k % 4 == 3 { 0.5 } else { 1.0 };
                Glyph {
                    advance: (2 + k % 5) as f32,
                    bold_offset: half,
                    shadow_offset: half,
                    picture: Some(Picture {
                        right: (1 + k % 5) as f32,
                        top: if k == 7 { 1.0 } else { 0.0 },
                        bottom: if k == 8 { 7.0 } else { 8.0 },
                        width: 1,
                        height: 1,
                    }),
                }
            };
            (c, glyph)
        }))
    }

    pub(crate) fn fnv(hash: &mut u64, v: u32) {
        for i in 0..4 {
            *hash = (*hash ^ u64::from(v >> (8 * i) & 0xFF)).wrapping_mul(0x100000001B3);
        }
    }

    /// The run an active was made for: its fields all say `r<run>`.
    pub(crate) fn run_of(a: &Active) -> u32 {
        let id = match (&a.click, &a.hover, &a.insertion) {
            (Some(ClickEvent::CopyToClipboard(v)), ..) => v.clone(),
            (_, Some(HoverEvent::ShowText(t)), _) => match &**t {
                Tag::String(s) => s.clone(),
                _ => unreachable!(),
            },
            (.., Some(i)) => i.clone(),
            _ => unreachable!(),
        };
        id[1..].parse().unwrap()
    }

    #[test]
    fn the_pointer_finds_what_vanillas_finder_finds() {
        let font = font();
        let mut wrong = Vec::new();
        for (case, want) in super::super::chat_hits_golden::CHAT_HITS_GOLDEN
            .iter()
            .enumerate()
        {
            let mut g = Gen((case as u64).wrapping_mul(7919).wrapping_add(31));
            let scale = (f64::from(10 + g.next(91)) / 100.0) as f32;
            let entry = 9 + g.next(3) as i32;
            let base = 20 + g.next(30) as i32;
            let count = 1 + g.next(4) as i32;
            let mut lines = Vec::new();
            let mut run = 0u32;
            for _ in 0..count {
                let mut chars = Vec::new();
                let mut actives = Vec::new();
                for _ in 0..1 + g.next(4) {
                    let len = 1 + g.next(5);
                    let text: Vec<char> = (0..len).map(|_| CHARS[g.next(12) as usize]).collect();
                    let mut style = Style {
                        bold: g.next(4) == 0,
                        italic: g.next(4) == 0,
                        underlined: g.next(5) == 0,
                        strikethrough: g.next(6) == 0,
                        ..Style::default()
                    };
                    if g.next(8) == 0 {
                        style.shadow = Some(0);
                    }
                    let id = format!("r{run}");
                    let mut a = Active::default();
                    if g.next(2) == 0 {
                        a.click = Some(ClickEvent::CopyToClipboard(id.clone()));
                    }
                    if g.next(2) == 0 {
                        a.hover = Some(HoverEvent::ShowText(Arc::new(Tag::String(id.clone()))));
                    }
                    if g.next(3) == 0 {
                        a.insertion = Some(id);
                    }
                    if a != Active::default() {
                        style.active = Some(actives.len() as u32);
                        actives.push(a);
                    }
                    run += 1;
                    chars.extend(text.into_iter().map(|c| (c, style)));
                }
                lines.push(TextLine {
                    chars,
                    actives: actives.into(),
                    ..TextLine::default()
                });
            }
            let mut hits = ChatHits::default();
            for i in (0..lines.len()).rev() {
                let at = (0, base - i as i32 * entry);
                let pose = ChatPose::chat(scale);
                hits.lines
                    .extend(HitLine::of(&lines[i], &font, pose, at, 1.0));
            }
            let width = (144.0 * scale).ceil() as i32 + 4;
            let top = ((base - count * entry - 4) as f32 * scale).floor() as i32 - 2;
            let bottom = ((base + 12) as f32 * scale).ceil() as i32 + 2;
            let mut hash = 0xCBF29CE484222325u64;
            for y in top..=bottom {
                for x in -2..=width {
                    for what in [
                        ChatFind::Click { insertions: false },
                        ChatFind::Click { insertions: true },
                        ChatFind::Hover,
                    ] {
                        let found = hits.find((x, y), what).map_or(-1, |a| run_of(a) as i32);
                        fnv(&mut hash, found as u32);
                    }
                }
            }
            if hash != *want {
                wrong.push(case);
            }
        }
        assert!(wrong.is_empty(), "{} cases differ: {wrong:?}", wrong.len());
    }

    #[test]
    fn a_tip_shows_before_the_text_under_it_and_both_move_with_the_chat() {
        let glyph = Glyph {
            advance: 6.0,
            bold_offset: 1.0,
            shadow_offset: 1.0,
            picture: Some(Picture {
                right: 5.0,
                top: 0.0,
                bottom: 8.0,
                width: 5,
                height: 8,
            }),
        };
        let active = Active {
            hover: Some(HoverEvent::ShowText(Arc::new(Tag::String("t".into())))),
            ..Active::default()
        };
        let style = Style {
            active: Some(0),
            ..Style::default()
        };
        let mut hits = ChatHits {
            lines: vec![HitLine {
                pose: ChatPose::chat(1.0),
                x: 0,
                y: 100,
                opacity: 1.0,
                chars: vec![(glyph, style); 3],
                actives: vec![active].into(),
            }],
            tips: vec![ChatTip {
                pose: ChatPose::chat(1.0),
                rect: [-4, 91, -2, 102],
                text: Arc::new(Tag::String("tag".into())),
            }],
        };
        assert!(matches!(hits.hover((5, 101)), Some(ChatHover::Text(_))));
        assert!(matches!(hits.hover((1, 101)), Some(ChatHover::Tip(_))));
        // (The tip's right edge is not in it, nor is the text's left before its glyph.)
        assert_eq!(hits.hover((2, 101)), None);
        assert_eq!(
            hits.find((5, 101), ChatFind::Click { insertions: true }),
            None
        );
        // A tip over the text (`setTooltipForNextFrame` keeps the first asked for).
        let mut over = hits.clone();
        over.tips[0].rect = [0, 91, 20, 102];
        assert!(matches!(over.hover((5, 101)), Some(ChatHover::Tip(_))));
        // Twice as large, from (10, 20) to (0, 0): what was at (5, 101) is at (-10, 162).
        hits.moved([10.0, 20.0], [0.0, 0.0], 2.0);
        assert!(matches!(hits.hover((-10, 162)), Some(ChatHover::Text(_))));
        assert!(matches!(hits.hover((-18, 162)), Some(ChatHover::Tip(_))));
    }

    #[test]
    fn a_click_in_the_edit_box_lands_between_characters_as_vanillas_does() {
        let e = EditShown {
            from: 2,
            advances: vec![6.0; 4],
            x: 4,
            width: 20,
            top: 0,
        };
        let value = "abcdef";
        // Shown from "c" at 4: a click before its right edge is before it (what fits of
        // the text up to the click, `plainSubstrByWidth`).
        assert_eq!(e.position(value, 4.0), 2);
        assert_eq!(e.position(value, 9.9), 2);
        assert_eq!(e.position(value, 10.0), 3);
        assert_eq!(e.position(value, 21.5), 4);
        // No further than the box: 20 wide.
        assert_eq!(e.position(value, 100.0), 5);
        assert_eq!(e.position(value, 0.0), 2);
    }
}
