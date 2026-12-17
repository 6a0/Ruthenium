//! The first-run setup screen. The logo is the progress bar: it stays where the title
//! screen has it and fills from the bottom while stars stream out from behind it. Below it
//! are a heading, a line or two, sometimes a list (the launchers searched), and buttons.
//!
//! The screen shows only what it is given ([`SetupView`]); the client does the work.

use super::{
    ButtonStates, FAINT, FOCUS, FOCUS_GAP, FOCUS_WIDTH, LABEL, LABEL_HOVER, LABEL_SIZE, PRESS_TINT,
    Rect, SOFT, ShapeList, Text, UiScale, WHITE, draw_button, mix,
};
use crate::text::{Fonts, GlyphAtlas, TextList, Weight};

/// What a setup button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupButton {
    Cancel,
    Continue,
    TryAgain,
    ChooseFolder,
    Quit,
    SignIn,
    UseCode,
    OpenAgain,
    OpenPage,
    CopyCode,
    Back,
    UseAnotherAccount,
    GetMinecraft,
    DownloadInstead,
    UseLauncherFiles,
}

impl SetupButton {
    fn label(self) -> &'static str {
        match self {
            SetupButton::Cancel => "Cancel",
            SetupButton::Continue => "Continue",
            SetupButton::TryAgain => "Try Again",
            SetupButton::ChooseFolder => "Choose Folder...",
            SetupButton::Quit => "Quit",
            SetupButton::SignIn => "Sign In",
            SetupButton::UseCode => "Use a Code",
            SetupButton::OpenAgain => "Open Again",
            SetupButton::OpenPage => "Open Page",
            SetupButton::CopyCode => "Copy Code",
            SetupButton::Back => "Back",
            SetupButton::UseAnotherAccount => "Use Another Account",
            SetupButton::GetMinecraft => "Get Minecraft",
            SetupButton::DownloadInstead => "Download Instead",
            SetupButton::UseLauncherFiles => "Use a Launcher's Files",
        }
    }
}

/// What the screen says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SetupView {
    pub heading: String,
    /// Under the heading, one per line.
    pub lines: Vec<String>,
    /// A code to read off the screen (a sign-in code), large, under the lines.
    pub code: Option<String>,
    /// A card of rows: a name on the left, a note on the right.
    pub list: Vec<(String, String)>,
    pub buttons: Vec<SetupButton>,
    /// The first button is the main one (drawn in the brand's colours).
    pub primary: bool,
    /// A faint line under the buttons.
    pub footnote: Option<String>,
    /// Work is going on: the stars stream.
    pub working: bool,
}

const HEADING_SIZE: f32 = 27.0;
const LINE_SIZE: f32 = 17.5;
const LINE_H: f32 = 27.0;
const ROW_SIZE: f32 = 16.5;
const ROW_H: f32 = 37.0;
const ROW_PAD: f32 = 17.0;
const LIST_W: f32 = 440.0;
const FOOT_SIZE: f32 = 13.5;
/// A code shown large: its size and the height it takes.
const CODE_SIZE: f32 = 44.0;
const CODE_H: f32 = 72.0;
/// From the logo to the heading, the heading to the lines, the lines to what follows.
const LOGO_GAP: f32 = 36.0;
const HEADING_GAP: f32 = 16.0;
const BLOCK_GAP: f32 = 26.0;
const BUTTON_H: f32 = 44.0;
const BUTTON_W: f32 = 214.0;
const BUTTON_GAP: f32 = 12.0;
/// The least room either side of a label: a longer label widens every button.
const BUTTON_PAD: f32 = 24.0;
/// Kept clear at the window's top and bottom.
const MARGIN: f32 = 20.0;
/// The smallest logo a low window shrinks it to.
const LOGO_LEAST: f32 = 64.0;
const LIST_TINT: [f32; 4] = [0.08, 0.07, 0.12, 0.55];
const LIST_EDGE: [f32; 4] = [1.0, 1.0, 1.0, 0.16];
const LIST_RULE: [f32; 4] = [1.0, 1.0, 1.0, 0.07];
/// The main button: crimson to orange, as the logo.
const CRIMSON: [f32; 4] = [0.81, 0.16, 0.27, 0.86];
const ORANGE: [f32; 4] = [1.0, 0.63, 0.35, 0.80];
/// The logo before it fills: dim and see-through (premultiplied, so this darkens it).
const GHOST: [f32; 4] = [0.30, 0.30, 0.34, 0.30];
/// Seconds for the fill to catch up with the progress, and for new words to come in.
const FILL_TAU: f32 = 0.35;
const APPEAR_TAU: f32 = 0.09;
/// Seconds for the stars to speed up and to come to rest.
const STREAM_RISE: f32 = 0.6;
const STREAM_FALL: f32 = 0.9;
const STARS: usize = 120;
/// A star's trip outwards takes this many seconds at full speed.
const TRIP: f32 = 2.6;
/// At most this many dots make a star, the head and fainter ones behind, so it reads as
/// a streak.
const TRAIL: usize = 12;
/// Stars fade out this far (UI units) around the words and buttons.
const WORDS_CLEAR: f32 = 28.0;

#[derive(Debug, Clone)]
struct Row {
    name: Text,
    note: Text,
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct SetupScreen {
    pub scale: UiScale,
    pub states: ButtonStates,
    view: SetupView,
    /// Where the title screen has its logo.
    title_logo: Rect,
    logo: Rect,
    heading: Text,
    heading_y: f32,
    lines: Vec<(Text, f32)>,
    /// The code and its baseline.
    code: Option<(Text, f32)>,
    list: Rect,
    rows: Vec<Row>,
    buttons: Vec<Rect>,
    labels: Vec<Text>,
    footnote: Option<(Text, f32)>,
    /// What the words and buttons cover, which the stars keep out of.
    words: Rect,
    fill: super::Ease,
    fill_target: f32,
    /// How far the words have come in since they last changed.
    appear: super::Ease,
    /// How fast the stars go (0 to 1), and how far they have gone (seconds at full speed).
    stream: super::Ease,
    travelled: f32,
    still: bool,
}

impl SetupScreen {
    /// The screen for `scale`, its logo at `title_logo` (the title screen's).
    pub fn new(scale: UiScale, fonts: &Fonts, title_logo: Rect) -> SetupScreen {
        let mut screen = SetupScreen {
            scale,
            states: ButtonStates::new(0),
            view: SetupView::default(),
            title_logo,
            logo: title_logo,
            heading: Text::new(fonts, "", &scale, HEADING_SIZE, Weight::EXTRABOLD, 0.0),
            heading_y: 0.0,
            lines: Vec::new(),
            code: None,
            list: Rect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            },
            rows: Vec::new(),
            buttons: Vec::new(),
            labels: Vec::new(),
            footnote: None,
            words: Rect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            },
            fill: super::Ease::default(),
            fill_target: 0.0,
            appear: super::Ease::default(),
            stream: super::Ease::default(),
            travelled: 0.0,
            still: false,
        };
        screen.layout(scale, fonts, title_logo);
        screen
    }

    /// Shows `view`. The words come in again when the heading or the buttons change, not
    /// when only a line does (a count).
    pub fn show(&mut self, fonts: &Fonts, view: &SetupView) {
        if *view == self.view {
            return;
        }
        let new_words = view.heading != self.view.heading || view.buttons != self.view.buttons;
        if view.buttons != self.view.buttons {
            self.states = ButtonStates::new(view.buttons.len());
            self.states.set_reduce_motion(self.still);
        }
        self.view = view.clone();
        if new_words {
            self.appear.value = 0.0;
        }
        self.layout(self.scale, fonts, self.title_logo);
    }

    /// The progress to fill the logo to (0 to 1).
    pub fn set_fill(&mut self, fill: f32) {
        self.fill_target = fill.clamp(0.0, 1.0);
    }

    /// Starts the logo at `fill` (on returning to setup) rather than easing to it.
    pub fn jump_fill(&mut self, fill: f32) {
        self.set_fill(fill);
        self.fill.value = self.fill_target;
    }

    /// How full the logo is drawn.
    pub fn fill(&self) -> f32 {
        self.fill.value
    }

    pub fn set_reduce_motion(&mut self, still: bool) {
        self.still = still;
        self.states.set_reduce_motion(still);
    }

    /// Lays the screen out for `scale`, the logo where the title screen has it unless the
    /// window is too low for the rest; then it moves up and shrinks as needed.
    pub fn layout(&mut self, scale: UiScale, fonts: &Fonts, title_logo: Rect) {
        self.scale = scale;
        self.title_logo = title_logo;
        let v = &self.view;
        let text_spaced =
            |s: &str, size, weight, spacing| Text::new(fonts, s, &scale, size, weight, spacing);
        let text = |s: &str, size, weight| text_spaced(s, size, weight, 0.0);
        self.heading = text(&v.heading, HEADING_SIZE, Weight::EXTRABOLD);
        let lines: Vec<Text> = v
            .lines
            .iter()
            .map(|l| text(l, LINE_SIZE, Weight::MEDIUM))
            .collect();
        self.rows = v
            .list
            .iter()
            .map(|(name, note)| Row {
                name: text(name, ROW_SIZE, Weight::MEDIUM),
                note: text(note, ROW_SIZE - 1.5, Weight::MEDIUM),
            })
            .collect();
        self.labels = v
            .buttons
            .iter()
            .map(|b| {
                let label = crate::lang::label(b.label());
                Text::new(
                    fonts,
                    &label,
                    &scale,
                    LABEL_SIZE - 1.5,
                    Weight::SEMIBOLD,
                    0.01,
                )
            })
            .collect();
        let code = v
            .code
            .as_deref()
            .map(|c| text_spaced(c, CODE_SIZE, Weight::EXTRABOLD, 0.14));
        let foot = v
            .footnote
            .as_deref()
            .map(|f| text(f, FOOT_SIZE, Weight::MEDIUM));

        // Everything under the logo, from the logo's bottom edge.
        let list_h = if self.rows.is_empty() {
            0.0
        } else {
            self.rows.len() as f32 * ROW_H + 8.0
        };
        let below = LOGO_GAP
            + HEADING_SIZE
            + if lines.is_empty() {
                0.0
            } else {
                HEADING_GAP + lines.len() as f32 * LINE_H
            }
            + if code.is_some() { CODE_H } else { 0.0 }
            + if list_h > 0.0 {
                BLOCK_GAP + list_h
            } else {
                0.0
            }
            + if v.buttons.is_empty() {
                0.0
            } else {
                BLOCK_GAP + BUTTON_H
            }
            + if foot.is_some() {
                18.0 + FOOT_SIZE
            } else {
                0.0
            };
        let room = scale.height - MARGIN;
        let mut logo = title_logo;
        if logo.y + logo.h + below > room {
            // Up first, then smaller.
            logo.y = (room - below - logo.h).max(MARGIN);
            let side = (room - below - logo.y).clamp(LOGO_LEAST.min(logo.w), logo.w);
            logo.x += 0.5 * (logo.w - side);
            logo.w = side;
            logo.h = side;
        }
        self.logo = logo;
        let cx = 0.5 * scale.width;
        let mut y = logo.y + logo.h + LOGO_GAP;
        // Baselines: capitals below `y`.
        y += HEADING_SIZE * 0.72;
        self.heading_y = y;
        y += HEADING_SIZE * 0.28;
        if !lines.is_empty() {
            y += HEADING_GAP;
        }
        self.lines = lines
            .into_iter()
            .map(|t| {
                let at = y + 0.5 * LINE_H + 0.36 * LINE_SIZE;
                y += LINE_H;
                (t, at)
            })
            .collect();
        self.code = code.map(|t| {
            let at = y + 8.0 + 0.5 * (CODE_H - 8.0) + 0.36 * CODE_SIZE;
            y += CODE_H;
            (t, at)
        });
        if list_h > 0.0 {
            y += BLOCK_GAP;
            self.list = Rect {
                x: cx - 0.5 * LIST_W,
                y,
                w: LIST_W,
                h: list_h,
            };
            y += list_h;
        }
        let button_w = self
            .labels
            .iter()
            .map(|l| l.width(&scale) + 2.0 * BUTTON_PAD)
            .fold(BUTTON_W, f32::max);
        let n = v.buttons.len() as f32;
        let row_w = n * button_w + (n - 1.0).max(0.0) * BUTTON_GAP;
        // A window too narrow for a row of them stacks them.
        let stacked = row_w > scale.width - 2.0 * MARGIN;
        if n > 0.0 {
            y += BLOCK_GAP;
        }
        self.buttons = (0..v.buttons.len())
            .map(|i| {
                let i = i as f32;
                if stacked {
                    Rect {
                        x: cx - 0.5 * button_w,
                        y: y + i * (BUTTON_H + BUTTON_GAP),
                        w: button_w,
                        h: BUTTON_H,
                    }
                } else {
                    Rect {
                        x: cx - 0.5 * row_w + i * (button_w + BUTTON_GAP),
                        y,
                        w: button_w,
                        h: BUTTON_H,
                    }
                }
            })
            .collect();
        if n > 0.0 {
            y += if stacked {
                n * BUTTON_H + (n - 1.0) * BUTTON_GAP
            } else {
                BUTTON_H
            };
        }
        self.footnote = foot.map(|t| (t, y + 18.0 + 0.72 * FOOT_SIZE));
        let widest = std::iter::once(self.heading.width(&scale))
            .chain(self.lines.iter().map(|(t, _)| t.width(&scale)))
            .chain(self.code.iter().map(|(t, _)| t.width(&scale)))
            .chain(self.footnote.iter().map(|(t, _)| t.width(&scale)))
            .chain(self.buttons.iter().map(|b| 2.0 * (b.x + b.w - cx).abs()))
            .chain((!self.rows.is_empty()).then_some(LIST_W))
            .fold(0.0, f32::max);
        let top = logo.y + logo.h + LOGO_GAP;
        let bottom = self
            .footnote
            .as_ref()
            .map_or(y, |(_, at)| at + 0.3 * FOOT_SIZE);
        self.words = Rect {
            x: cx - 0.5 * widest,
            y: top,
            w: widest,
            h: bottom - top,
        };
    }

    /// 1 away from the words and buttons, down to 0 on them.
    fn clear_of_words(&self, x: f32, y: f32) -> f32 {
        let r = self.words;
        let out_x = (r.x - x).max(x - (r.x + r.w)).max(0.0);
        let out_y = (r.y - y).max(y - (r.y + r.h)).max(0.0);
        (out_x.hypot(out_y) / WORDS_CLEAR).min(1.0)
    }

    /// The button at `(x, y)` (UI units).
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.buttons.iter().position(|b| b.contains(x, y))
    }

    /// What button `i` does.
    pub fn button(&self, i: usize) -> Option<SetupButton> {
        self.view.buttons.get(i).copied()
    }

    /// Advances the motion by `dt` seconds.
    pub fn update(&mut self, dt: f32) {
        self.states.update(dt);
        if self.still {
            self.fill.value = self.fill_target;
            self.appear.value = 1.0;
        } else {
            self.fill.step(self.fill_target, dt, FILL_TAU, FILL_TAU);
            self.appear.step(1.0, dt, APPEAR_TAU, APPEAR_TAU);
        }
        let stream = if self.view.working && !self.still {
            1.0
        } else {
            0.0
        };
        self.stream.step(stream, dt, STREAM_RISE, STREAM_FALL);
        self.travelled += dt * self.stream.value;
    }

    /// Adds the screen's shapes and, once they are on the GPU, its text (`atlas`) and logo
    /// (`logo`: the texture index).
    pub fn draw(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        logo: Option<u32>,
    ) {
        let s = &self.scale;
        self.draw_stars(shapes);
        if let Some(logo) = logo {
            let r = self.logo;
            shapes.image(s, r, logo);
            if let Some(ghost) = shapes.last_mut() {
                ghost.fill = GHOST;
            }
            let f = self.fill.value;
            if f > 0.0 {
                let part = Rect {
                    y: r.y + r.h * (1.0 - f),
                    h: r.h * f,
                    ..r
                };
                shapes.image_part(s, part, logo, [0.0, 1.0 - f, 1.0, 1.0], 1.0);
            }
        }
        let shapes_from = shapes.shapes().len();
        let text_from = text.quads().len();
        let cx = 0.5 * s.width;
        if !self.rows.is_empty() {
            let l = self.list;
            shapes.glass_rect(s, l, 16.0, LIST_TINT, 0.5);
            shapes.ring(s, l, 16.0, 1.0, LIST_EDGE);
            for i in 1..self.rows.len() {
                let y = l.y + 4.0 + i as f32 * ROW_H;
                shapes.rounded(
                    s,
                    Rect {
                        x: l.x + ROW_PAD,
                        y,
                        w: l.w - 2.0 * ROW_PAD,
                        h: 1.0,
                    },
                    0.0,
                    LIST_RULE,
                );
            }
        }
        for (i, (r, label)) in self.buttons.iter().zip(&self.labels).enumerate() {
            let look = self.states.look(i);
            if i == 0 && self.view.primary {
                draw_primary(shapes, text, atlas, s, *r, label, look);
            } else {
                draw_button(shapes, text, atlas, s, *r, label, look, true);
            }
        }
        if let Some(atlas) = atlas {
            let centred = |t: &Text, y: f32| (cx - 0.5 * t.width(s), y);
            let (x, y) = centred(&self.heading, self.heading_y);
            self.heading.draw_at(text, atlas, s, x, y, WHITE);
            for (t, y) in &self.lines {
                let (x, y) = centred(t, *y);
                t.draw_at(text, atlas, s, x, y, SOFT);
            }
            if let Some((t, y)) = &self.code {
                let (x, y) = centred(t, *y);
                t.draw_at(text, atlas, s, x, y, WHITE);
            }
            let l = self.list;
            for (i, row) in self.rows.iter().enumerate() {
                let r = Rect {
                    x: l.x + ROW_PAD,
                    y: l.y + 4.0 + i as f32 * ROW_H,
                    w: l.w - 2.0 * ROW_PAD,
                    h: ROW_H,
                };
                row.name.left_in(text, atlas, s, r, LABEL);
                let note = Rect {
                    x: r.x + r.w - row.note.width(s),
                    ..r
                };
                row.note.left_in(text, atlas, s, note, FAINT);
            }
            if let Some((t, y)) = &self.footnote {
                let (x, y) = centred(t, *y);
                t.draw_at(text, atlas, s, x, y, FAINT);
            }
        }
        // The words come in; the logo and the stars are already there.
        let k = self.appear.value;
        if k < 1.0 {
            shapes.fade_from(shapes_from, k);
            text.fade_from(text_from, k);
        }
    }

    /// Stars streaming out from behind the logo, faster further out, as if flying through
    /// them. Each is a dot with a few fainter ones behind it.
    fn draw_stars(&self, shapes: &mut ShapeList) {
        let k = self.stream.value;
        if k <= 0.01 {
            return;
        }
        let s = &self.scale;
        let (cx, cy) = (
            self.logo.x + 0.5 * self.logo.w,
            self.logo.y + 0.5 * self.logo.h,
        );
        // Far enough to leave the window from the logo, wherever it is.
        let reach = s.width.hypot(s.height) * 0.75;
        let start = 0.32 * self.logo.w;
        let t = self.travelled / TRIP;
        for i in 0..STARS {
            let h = hash(i as u32);
            let angle = std::f32::consts::TAU * unit(h);
            let phase = unit(h.rotate_left(11));
            let speed = 0.6 + 0.8 * unit(h.rotate_left(22));
            let size = 1.4 + 1.6 * unit(h.rotate_left(5));
            let warm = unit(h.rotate_left(17));
            let (dx, dy) = (angle.cos(), angle.sin());
            // The head, then fainter dots behind it, further apart the faster it goes.
            let a = (phase + t * speed).rem_euclid(1.0);
            let d = start + reach * a * a;
            let fade_in = (a / 0.12).min(1.0);
            let side = size * (0.7 + 0.9 * a);
            let streak = side * (1.0 + 14.0 * a * k);
            let colour = mix([0.82, 0.88, 1.0, 1.0], [1.0, 0.78, 0.62, 1.0], warm * 0.6);
            // Dots close enough to run together.
            let dots = (streak / (0.8 * side)).ceil().clamp(2.0, TRAIL as f32) as usize;
            for dot in 0..dots {
                let back = dot as f32 / (dots - 1) as f32;
                let at = d - streak * back;
                if at < start {
                    break;
                }
                let (x, y) = (cx + dx * at, cy + dy * at);
                let alpha = k * fade_in * (1.0 - back) * 0.9 * self.clear_of_words(x, y);
                if alpha < 0.02 {
                    continue;
                }
                let w = side * (1.0 - 0.4 * back);
                shapes.rounded(
                    s,
                    Rect {
                        x: x - 0.5 * w,
                        y: y - 0.5 * w,
                        w,
                        h: w,
                    },
                    0.5 * w,
                    [colour[0], colour[1], colour[2], alpha],
                );
            }
        }
    }
}

/// The main button: a pill in the logo's crimson-to-orange, its label white.
fn draw_primary(
    shapes: &mut ShapeList,
    text: &mut TextList,
    atlas: Option<&GlyphAtlas>,
    s: &UiScale,
    rect: Rect,
    label: &Text,
    look: super::ButtonLook,
) {
    let lit = look.hover.max(0.5 * look.focus);
    let k = look.size();
    let r = rect.scaled(k);
    let brighten = |c: [f32; 4]| {
        let mut c = mix(c, [c[0], c[1], c[2], 1.0], lit);
        c[3] = (c[3] - PRESS_TINT * look.press).max(0.0);
        c
    };
    shapes.gradient(s, r, 0.5 * r.h, brighten(CRIMSON), brighten(ORANGE), false);
    if look.focus > 0.0 {
        let mut ring = FOCUS;
        ring[3] *= look.focus;
        shapes.pill_ring(s, r.outset(FOCUS_GAP + FOCUS_WIDTH), FOCUS_WIDTH, ring);
    }
    if let Some(atlas) = atlas {
        label.centred_scaled(text, atlas, s, r, k, mix(LABEL, LABEL_HOVER, lit));
    }
}

/// A star's own numbers, from its index.
fn hash(i: u32) -> u32 {
    let mut x = i.wrapping_mul(0x9E37_79B9) ^ 0x5275_7468;
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^ (x >> 16)
}

fn unit(h: u32) -> f32 {
    (h >> 8) as f32 / (1u32 << 24) as f32
}

#[cfg(test)]
mod tests {
    use super::super::LOGO;
    use super::*;

    fn view(lines: usize, rows: usize, buttons: usize) -> SetupView {
        SetupView {
            heading: "Preparing Minecraft 26.3".into(),
            lines: (0..lines).map(|i| format!("Line {i}")).collect(),
            code: None,
            list: (0..rows)
                .map(|i| (format!("Row {i}"), "Not found".into()))
                .collect(),
            buttons: [
                SetupButton::Cancel,
                SetupButton::TryAgain,
                SetupButton::Quit,
            ][..buttons]
                .to_vec(),
            primary: buttons > 1,
            footnote: None,
            working: true,
        }
    }

    fn title_logo(scale: &UiScale) -> Rect {
        Rect {
            x: 0.5 * scale.width - 0.5 * LOGO,
            y: 200.0,
            w: LOGO,
            h: LOGO,
        }
    }

    #[test]
    fn the_logo_stays_where_the_title_has_it_when_there_is_room() {
        let fonts = Fonts::new(&super::super::WEIGHTS);
        let scale = UiScale::new(1600, 900);
        let mut screen = SetupScreen::new(scale, &fonts, title_logo(&scale));
        screen.show(&fonts, &view(2, 0, 1));
        assert_eq!(screen.logo, title_logo(&scale));
        let b = screen.buttons[0];
        assert!(b.y > screen.heading_y && b.y + b.h < scale.height - MARGIN);
        assert_eq!(b.x + 0.5 * b.w, 800.0);
    }

    #[test]
    fn a_low_window_moves_the_logo_up_and_shrinks_it_but_keeps_everything_in() {
        let fonts = Fonts::new(&super::super::WEIGHTS);
        for (w, h) in [(1600, 900), (1000, 560), (800, 480), (640, 400)] {
            let scale = UiScale::new(w, h);
            let mut screen = SetupScreen::new(scale, &fonts, title_logo(&scale));
            screen.show(&fonts, &view(1, 6, 3));
            let last = screen.buttons.last().unwrap();
            assert!(screen.logo.y >= MARGIN - 0.01, "{w}x{h}");
            assert!(screen.logo.w <= LOGO && screen.logo.w >= LOGO_LEAST.min(LOGO));
            assert!(screen.logo.y + screen.logo.h <= screen.heading_y);
            assert!(screen.list.y > screen.heading_y);
            assert!(last.y >= screen.list.y + screen.list.h, "{w}x{h}");
            // Centred on the title's logo either way.
            let c = screen.logo.x + 0.5 * screen.logo.w;
            assert!((c - 0.5 * scale.width).abs() < 0.01);
            if screen.logo.w > LOGO_LEAST {
                assert!(last.y + last.h <= scale.height - MARGIN + 0.01, "{w}x{h}");
            }
        }
    }

    #[test]
    fn a_code_goes_between_the_lines_and_the_buttons() {
        let fonts = Fonts::new(&super::super::WEIGHTS);
        let scale = UiScale::new(1600, 900);
        let mut screen = SetupScreen::new(scale, &fonts, title_logo(&scale));
        screen.show(&fonts, &view(2, 0, 3));
        let without = screen.buttons[0].y;
        let mut v = view(2, 0, 3);
        v.code = Some("KXTR4829".into());
        screen.show(&fonts, &v);
        let (code, at) = screen.code.as_ref().unwrap();
        assert!(*at > screen.lines[1].1 && *at < screen.buttons[0].y);
        assert_eq!(screen.buttons[0].y, without + CODE_H);
        assert!(screen.words.w >= code.width(&scale));
    }

    #[test]
    fn new_words_come_in_again_but_a_new_count_does_not() {
        let fonts = Fonts::new(&super::super::WEIGHTS);
        let scale = UiScale::new(1600, 900);
        let mut screen = SetupScreen::new(scale, &fonts, title_logo(&scale));
        screen.show(&fonts, &view(1, 0, 1));
        for _ in 0..60 {
            screen.update(1.0 / 60.0);
        }
        assert_eq!(screen.appear.value, 1.0);
        let mut counted = view(1, 0, 1);
        counted.lines[0] = "12 of 40".into();
        screen.show(&fonts, &counted);
        assert_eq!(screen.appear.value, 1.0);
        screen.show(&fonts, &view(1, 0, 2));
        assert_eq!(screen.appear.value, 0.0);
    }

    #[test]
    fn the_fill_eases_to_the_progress_and_the_stars_stop_when_the_work_does() {
        let fonts = Fonts::new(&super::super::WEIGHTS);
        let scale = UiScale::new(1600, 900);
        let mut screen = SetupScreen::new(scale, &fonts, title_logo(&scale));
        screen.show(&fonts, &view(1, 0, 1));
        screen.set_fill(0.6);
        for _ in 0..240 {
            screen.update(1.0 / 60.0);
        }
        assert_eq!(screen.fill(), 0.6);
        let mut shapes = ShapeList::new();
        let mut text = TextList::new();
        screen.draw(&mut shapes, &mut text, None, Some(3));
        let images: Vec<_> = shapes
            .shapes()
            .iter()
            .filter(|s| s.image.is_some())
            .collect();
        // The dim logo, then its bottom 60 % in full.
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].fill, GHOST);
        let uv = images[1].image.unwrap().uv;
        assert!((uv[1] - 0.4).abs() < 1e-6 && uv[3] == 1.0);
        let stars = shapes.shapes().len();
        assert!(stars > STARS);
        let mut idle = view(1, 0, 2);
        idle.working = false;
        screen.show(&fonts, &idle);
        for _ in 0..600 {
            screen.update(1.0 / 60.0);
        }
        let mut shapes = ShapeList::new();
        screen.draw(&mut shapes, &mut text, None, Some(3));
        assert!(shapes.shapes().len() < 20);
    }
}
