//! Handheld book screens (`BookViewScreen`, `BookEditScreen`, `BookSignScreen`) and the
//! shared book drawing helpers also used by [`super::container::stations`]'s
//! `LecternScreen`.
//!
//! Layout and constants follow vanilla 26.3 (`BookViewScreen.java:31-255`,
//! `BookEditScreen.java:26-224`, `BookSignScreen.java:19-106`, `PageButton.java:12-50`).
//! Displayed read-only text (pages in view mode, the lectern's pages, and the sign
//! screen's `book.byAuthor` line) goes through [`HudMemory::lines`], so Nick Hider swaps
//! the player's own name(s) dynamically without altering editable text or sent packets.

use std::sync::{Arc, LazyLock};
use std::time::Instant;

use ruthenium_assets::Font;
use ruthenium_protocol::dialog::ClickEvent;
use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_protocol::text::nick::NickSwap;
use ruthenium_protocol::text::{Active, Lang};
use ruthenium_sim::inventory::Hand;
use ruthenium_sim::menu::work::edit_box::{EditBox, EditKey};

use super::chat_hits::{ChatFind, ChatHits, ChatPose, HitLine};
use super::container::PICTURE;
use super::dialog::multiline::{Key as MultiKey, MultiField};
use super::dialog::{DialogLayers, UiEvent, UiKey, scancode as dialog_scancode};
use super::text::{HudMemory, Wrap};
use super::{ChatTooltip, ContainerPreviewStyle, HudLayout, HudSprites, WHITE, text_width};

/// `BookViewScreen` / `BookEditScreen` geometry in GUI units.
pub const BOOK_WIDTH: i32 = 192;
pub const BOOK_HEIGHT: i32 = 192;
pub const BOOK_TEX_SIZE: i32 = 256;
pub const BOOK_TOP: i32 = 2;
pub const BOOK_TEXT_WIDTH: i32 = 114;
pub const BOOK_VIEW_TEXT_HEIGHT: i32 = 128;
pub const BOOK_EDIT_TEXT_HEIGHT: i32 = 126;
pub const BOOK_LINE_HEIGHT: i32 = 9;
pub const BOOK_PAGE_TEXT_X: i32 = 36;
pub const BOOK_PAGE_TEXT_Y: i32 = 30;
pub const BOOK_PAGE_INDICATOR_X: i32 = 148;
pub const BOOK_PAGE_INDICATOR_Y: i32 = 16;
pub const BOOK_PAGE_BACK_X: i32 = 43;
pub const BOOK_PAGE_FORWARD_X: i32 = 116;
pub const BOOK_PAGE_BUTTON_Y: i32 = 157;
pub const BOOK_PAGE_BUTTON_W: i32 = 23;
pub const BOOK_PAGE_BUTTON_H: i32 = 13;
pub const BOOK_MENU_CONTROLS_TOP: i32 = BOOK_TOP + BOOK_HEIGHT + 2;
/// `BookViewScreen.PAGE_TEXT_STYLE`: black (`-16777216`), no shadow.
pub const BOOK_PAGE_TEXT_COLOUR: u32 = 0xFF00_0000;

/// `WritableBookContent.MAX_PAGES`, `PAGE_EDIT_LENGTH`, `BookSignScreen`'s title box limit.
pub const MAX_PAGES: usize = 100;
pub const MAX_PAGE_CHARS: usize = 1024;
pub const MAX_TITLE_CHARS: usize = 15;

/// `BookEditScreen`'s `MultiLineEditBox` dimensions (`BookEditScreen.java:75-85`).
const EDIT_BOX_W: i32 = 122;
const EDIT_BOX_H: i32 = 134;
const EDIT_BOX_Y: i32 = 28;
const EDIT_PADDING: i32 = 4;

/// `BookSignScreen`'s layout (`BookSignScreen.java:43-99`).
const SIGN_TITLE_BOX_Y: i32 = 50;
const SIGN_TITLE_BOX_W: i32 = 114;
const SIGN_TITLE_BOX_H: i32 = 20;
const SIGN_HEADER_Y: i32 = 34;
const SIGN_AUTHOR_Y: i32 = 60;
const SIGN_WARNING_Y: i32 = 82;

/// SDL scancodes for Page Up and Page Down.
pub const SCANCODE_PAGE_UP: u32 = 75;
pub const SCANCODE_PAGE_DOWN: u32 = 78;

/// Inactive button label colour (`-6250336`), selection highlight, and cursor blink interval.
const DISABLED_TEXT: u32 = 0xFFA0_A0A0;
const SELECTION_COLOUR: u32 = 0x8000_00FF;
const BLINK_MS: u128 = 300;

static LABEL_DONE: LazyLock<Arc<Tag>> = LazyLock::new(|| translated_tag("gui.done", Vec::new()));
static LABEL_CANCEL: LazyLock<Arc<Tag>> =
    LazyLock::new(|| translated_tag("gui.cancel", Vec::new()));
static LABEL_SIGN: LazyLock<Arc<Tag>> =
    LazyLock::new(|| translated_tag("book.signButton", Vec::new()));
static LABEL_FINALIZE: LazyLock<Arc<Tag>> =
    LazyLock::new(|| translated_tag("book.finalizeButton", Vec::new()));
static LABEL_EDIT_TITLE: LazyLock<Arc<Tag>> =
    LazyLock::new(|| translated_tag("book.editTitle", Vec::new()));
static LABEL_FINALIZE_WARNING: LazyLock<Arc<Tag>> =
    LazyLock::new(|| translated_tag("book.finalizeWarning", Vec::new()));

pub(super) fn translated_tag(key: &str, with: Vec<Tag>) -> Arc<Tag> {
    let mut c = Compound::new();
    c.put("translate", Tag::String(key.into()));
    if !with.is_empty() {
        c.put("with", Tag::List(with));
    }
    Arc::new(Tag::Compound(c))
}

fn by_author_tag(owner: &str) -> Arc<Tag> {
    let mut c = Compound::new();
    c.put("translate", Tag::String("book.byAuthor".into()));
    c.put("with", Tag::List(vec![Tag::String(owner.to_owned())]));
    c.put("color", Tag::String("dark_gray".into()));
    Arc::new(Tag::Compound(c))
}

/// Left edge of the book background for screen width `width`.
pub fn book_left(width: i32) -> i32 {
    (width - BOOK_WIDTH) / 2
}

pub(super) fn contains([x, y, w, h]: [i32; 4], px: f64, py: f64) -> bool {
    px >= f64::from(x) && py >= f64::from(y) && px < f64::from(x + w) && py < f64::from(y + h)
}

pub(super) fn blink_visible(since: Instant) -> bool {
    (since.elapsed().as_millis() / BLINK_MS).is_multiple_of(2)
}

/// A clock in milliseconds (`Util.getMillis`): long labels scroll by it.
fn clock_millis() -> i64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_millis() as i64
}

pub(super) fn byte_at_utf16(s: &str, units: usize) -> usize {
    let mut seen = 0;
    for (i, c) in s.char_indices() {
        if seen >= units {
            return i;
        }
        seen += c.len_utf16();
    }
    s.len()
}

pub(super) fn edit_key_for(k: &UiKey) -> EditKey {
    use dialog_scancode as s;
    match k.scancode {
        s::BACKSPACE => EditKey::Backspace,
        s::DELETE => EditKey::Delete,
        s::HOME => EditKey::Home,
        s::END => EditKey::End,
        s::RIGHT => EditKey::Right,
        s::LEFT => EditKey::Left,
        s::A if k.ctrl => EditKey::SelectAll,
        s::C if k.ctrl => EditKey::Copy,
        s::X if k.ctrl => EditKey::Cut,
        s::V if k.ctrl => EditKey::Paste,
        _ => EditKey::Other,
    }
}

fn multi_key_for(k: &UiKey) -> MultiKey {
    use dialog_scancode as s;
    match k.scancode {
        s::A if k.ctrl => MultiKey::SelectAll,
        s::C if k.ctrl => MultiKey::Copy,
        s::X if k.ctrl => MultiKey::Cut,
        s::V if k.ctrl => MultiKey::Paste,
        s::RETURN | s::KP_ENTER => MultiKey::Enter,
        s::BACKSPACE => MultiKey::Backspace,
        s::DELETE => MultiKey::Delete,
        s::LEFT => MultiKey::Left,
        s::RIGHT => MultiKey::Right,
        s::UP => MultiKey::Up,
        s::DOWN => MultiKey::Down,
        s::HOME => MultiKey::Home,
        s::END => MultiKey::End,
        _ => MultiKey::Other,
    }
}

impl HudLayout {
    /// Draws `textures/gui/book.png` (192x192 from a 256x256 sheet) at `(left, top)`.
    pub(in crate::hud) fn book_picture(&mut self, book: Option<u32>, left: i32, top: i32) {
        if let Some(book) = book {
            self.under.blit_part(
                &PICTURE,
                book,
                [BOOK_TEX_SIZE, BOOK_TEX_SIZE],
                [0, 0],
                left,
                top,
                BOOK_WIDTH,
                BOOK_HEIGHT,
                WHITE,
            );
        }
    }

    /// Draws a `PageButton` (`widget/page_forward*` or `widget/page_backward*`).
    pub(in crate::hud) fn book_page_button(
        &mut self,
        sprites: &HudSprites,
        forward: bool,
        x: i32,
        y: i32,
        hovered: bool,
    ) {
        let back = usize::from(!forward) * 2;
        let sprite = &sprites.container.station.pages[back + usize::from(hovered)];
        self.under.blit(
            sprite,
            sprites.texture,
            x,
            y,
            BOOK_PAGE_BUTTON_W,
            BOOK_PAGE_BUTTON_H,
            WHITE,
        );
    }

    /// Draws a standard vanilla button (`widget/button*`) with its label centred, or
    /// scrolling if it is wider than the button (many languages' "Sign and Close").
    #[allow(clippy::too_many_arguments)]
    pub(in crate::hud) fn book_button(
        &mut self,
        sprites: &HudSprites,
        font: &Font,
        lang: &dyn Lang,
        memory: &mut HudMemory,
        [x, y, w, h]: [i32; 4],
        label: &Arc<Tag>,
        active: bool,
        lit: bool,
    ) {
        let sprite = match (active, lit) {
            (false, _) => &sprites.container.station.button[1],
            (true, false) => &sprites.container.station.button[0],
            (true, true) => &sprites.container.station.button[2],
        };
        self.under.blit(sprite, sprites.texture, x, y, w, h, WHITE);
        let line = memory.lines(label, Wrap::Single, font, lang)[0].clone();
        let colour = if active { WHITE } else { DISABLED_TEXT };
        self.scrolling_label(&line, [x + 2, y, x + w - 2, y + h], colour, clock_millis());
    }

    /// Draws `book.pageIndicator` right-aligned at `(left + 148, top + 16)` in black
    /// without shadow.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::hud) fn book_page_indicator(
        &mut self,
        font: &Font,
        lang: &dyn Lang,
        memory: &mut HudMemory,
        left: i32,
        top: i32,
        page: usize,
        total: usize,
    ) {
        let indicator = translated_tag(
            "book.pageIndicator",
            vec![
                Tag::String((page + 1).to_string()),
                Tag::String(total.max(1).to_string()),
            ],
        );
        let line = memory.lines(&indicator, Wrap::Single, font, lang)[0].clone();
        self.styled(
            &line,
            [0, 0],
            1,
            left + BOOK_PAGE_INDICATOR_X - line.width,
            top + BOOK_PAGE_INDICATOR_Y,
            BOOK_PAGE_TEXT_COLOUR,
            false,
        );
    }

    /// Wraps `page` to width 114 and draws up to `128 / 9 = 14` lines at
    /// `(left + 36, top + 30 + i * 9)` in black without shadow (preserving inner styles).
    /// When `hits` is `Some`, uses `Wrap::Active` and records clickable/hoverable lines.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::hud) fn book_page_lines(
        &mut self,
        font: &Font,
        lang: &dyn Lang,
        memory: &mut HudMemory,
        left: i32,
        top: i32,
        page: &Arc<Tag>,
        mut hits: Option<&mut Vec<HitLine>>,
    ) {
        let wrap = if hits.is_some() {
            Wrap::Active(BOOK_TEXT_WIDTH)
        } else {
            Wrap::Split(BOOK_TEXT_WIDTH)
        };
        let lines = memory.lines(page, wrap, font, lang);
        let max_lines = (BOOK_VIEW_TEXT_HEIGHT / BOOK_LINE_HEIGHT) as usize;
        for (i, line) in lines.iter().take(max_lines).enumerate() {
            let x = left + BOOK_PAGE_TEXT_X;
            let y = top + BOOK_PAGE_TEXT_Y + i as i32 * BOOK_LINE_HEIGHT;
            self.styled(line, [0, 0], 1, x, y, BOOK_PAGE_TEXT_COLOUR, false);
            if let Some(hits) = hits.as_deref_mut()
                && let Some(hit) = HitLine::of(line, font, ChatPose::IDENTITY, (x, y), 1.0)
            {
                hits.push(hit);
            }
        }
    }
}

/// What [`BookScreen::draw`] needs for a frame.
#[allow(missing_debug_implementations)]
pub struct BookDrawContext<'a> {
    pub sprites: &'a HudSprites,
    pub font: &'a Font,
    pub lang: &'a dyn Lang,
    /// `textures/gui/book.png`, once uploaded to the GPU.
    pub book_texture: Option<u32>,
    /// Active Nick Hider swap, if any.
    pub nick: Option<&'a NickSwap>,
    pub container_preview: Option<ContainerPreviewStyle>,
}

/// Actions a [`BookScreen`] asks its owner to perform.
#[derive(Debug, Clone, PartialEq)]
pub enum BookOutcome {
    /// Close the book screen and return to the world.
    Close,
    /// Play the standard button click sound (`minecraft:ui.button.click`).
    Click,
    /// Play the book page turn sound (`minecraft:item.book.page_turn`).
    PageTurn,
    /// Place `String` on the system clipboard.
    Copy(String),
    /// Execute a click event from book text (other than `ChangePage`, which the screen
    /// handles directly).
    ClickEvent(ClickEvent),
    /// Save or sign the writable book (`ServerboundEditBookPacket`).
    Save {
        hand: Hand,
        pages: Vec<String>,
        title: Option<String>,
    },
}

/// Which handheld book screen is currently shown.
#[derive(Debug)]
enum Mode {
    View {
        pages: Arc<[Arc<Tag>]>,
        current_page: usize,
        hits: ChatHits,
        text_tip: Option<ChatTooltip>,
    },
    Edit {
        hand: Hand,
        owner: String,
        pages: Vec<String>,
        current_page: usize,
        field: MultiField,
        needs_init: bool,
        title_draft: String,
        focused_at: Instant,
        dragging: bool,
    },
    Sign {
        hand: Hand,
        owner: String,
        owner_tag: Arc<Tag>,
        pages: Vec<String>,
        current_page: usize,
        title_box: EditBox,
        focused_at: Instant,
    },
}

/// Client-side handheld book screen (`BookViewScreen`, `BookEditScreen`, `BookSignScreen`).
#[derive(Debug)]
pub struct BookScreen {
    mode: Mode,
    size: [i32; 2],
    pointer: (f64, f64),
    memory: HudMemory,
}

impl BookScreen {
    /// Opens `BookViewScreen` for a held book's pages (`ClientboundOpenBookPacket`).
    pub fn view(pages: Arc<[Arc<Tag>]>) -> BookScreen {
        BookScreen {
            mode: Mode::View {
                pages,
                current_page: 0,
                hits: ChatHits::default(),
                text_tip: None,
            },
            size: [0, 0],
            pointer: (-1.0, -1.0),
            memory: HudMemory::default(),
        }
    }

    /// Opens `BookEditScreen` for a writable book held in `hand` (`LocalPlayer.openItemGui`).
    pub fn edit(hand: Hand, mut pages: Vec<String>, owner: String) -> BookScreen {
        if pages.is_empty() {
            pages.push(String::new());
        }
        BookScreen {
            mode: Mode::Edit {
                hand,
                owner,
                pages,
                current_page: 0,
                field: MultiField::new(
                    BOOK_TEXT_WIDTH,
                    MAX_PAGE_CHARS,
                    Some((BOOK_EDIT_TEXT_HEIGHT / BOOK_LINE_HEIGHT) as usize),
                ),
                needs_init: true,
                title_draft: String::new(),
                focused_at: Instant::now(),
                dragging: false,
            },
            size: [0, 0],
            pointer: (-1.0, -1.0),
            memory: HudMemory::default(),
        }
    }

    /// Whether the screen accepts typed text (edit and sign modes, not view mode).
    pub fn wants_text_input(&self) -> bool {
        !matches!(self.mode, Mode::View { .. })
    }

    pub fn is_view(&self) -> bool {
        matches!(self.mode, Mode::View { .. })
    }

    pub fn is_edit(&self) -> bool {
        matches!(self.mode, Mode::Edit { .. })
    }

    pub fn is_sign(&self) -> bool {
        matches!(self.mode, Mode::Sign { .. })
    }

    pub fn current_page(&self) -> usize {
        match &self.mode {
            Mode::View { current_page, .. }
            | Mode::Edit { current_page, .. }
            | Mode::Sign { current_page, .. } => *current_page,
        }
    }

    pub fn page_count(&self) -> usize {
        match &self.mode {
            Mode::View { pages, .. } => pages.len(),
            Mode::Edit { pages, .. } | Mode::Sign { pages, .. } => pages.len(),
        }
    }

    /// Current page text in edit or sign mode (never nick-swapped).
    pub fn edit_pages(&self) -> Option<&[String]> {
        match &self.mode {
            Mode::Edit { pages, .. } | Mode::Sign { pages, .. } => Some(pages),
            Mode::View { .. } => None,
        }
    }

    /// Current title draft in sign mode (or saved draft in edit mode).
    pub fn title_value(&self) -> Option<String> {
        match &self.mode {
            Mode::Edit { title_draft, .. } => Some(title_draft.clone()),
            Mode::Sign { title_box, .. } => Some(title_box.value()),
            Mode::View { .. } => None,
        }
    }

    /// Updates screen dimensions and ensures `MultiField` has laid out its initial page.
    pub fn layout(&mut self, size: [i32; 2], font: &Font) {
        self.size = size;
        if let Mode::Edit {
            pages,
            current_page,
            field,
            needs_init,
            ..
        } = &mut self.mode
            && *needs_init
        {
            if let Some(text) = pages.get(*current_page) {
                field.set_value_allow_overflow(text, font);
            }
            *needs_init = false;
        }
    }

    pub fn pointer(&mut self, x: f64, y: f64) {
        self.pointer = (x, y);
    }

    /// The hoverable style under the pointer in view mode, if any.
    pub fn text_hover(&self) -> Option<&Active> {
        let Mode::View { hits, .. } = &self.mode else {
            return None;
        };
        hits.find(
            (self.pointer.0.floor() as i32, self.pointer.1.floor() as i32),
            ChatFind::Hover,
        )
    }

    pub fn set_text_tooltip(&mut self, tip: Option<ChatTooltip>) {
        if let Mode::View { text_tip, .. } = &mut self.mode {
            *text_tip = tip;
        }
    }

    /// Handles a user input event in GUI units.
    pub fn event(&mut self, event: UiEvent, font: &Font) -> Vec<BookOutcome> {
        let mut out = Vec::new();
        match event {
            UiEvent::Moved { x, y } => {
                self.pointer = (x, y);
                let width = self.size[0];
                if let Mode::Edit {
                    pages,
                    current_page,
                    field,
                    dragging: true,
                    ..
                } = &mut self.mode
                {
                    let (ix, iy) = edit_inner_origin(width);
                    field.seek(x - f64::from(ix), y - f64::from(iy), true, font);
                    if let Some(slot) = pages.get_mut(*current_page) {
                        *slot = field.value().to_owned();
                    }
                }
            }
            UiEvent::Release { button, .. } => {
                if button == 1
                    && let Mode::Edit { dragging, .. } = &mut self.mode
                {
                    *dragging = false;
                }
            }
            UiEvent::Press {
                x,
                y,
                button,
                shift,
            } => {
                self.pointer = (x, y);
                if button == 1 {
                    self.mouse_press(x, y, shift, font, &mut out);
                }
            }
            UiEvent::Key(k) => self.key_press(k, font, &mut out),
            UiEvent::Char(c) => self.char_typed(c, font),
            UiEvent::Scroll { .. } => {}
        }
        out
    }

    fn mouse_press(
        &mut self,
        x: f64,
        y: f64,
        shift: bool,
        font: &Font,
        out: &mut Vec<BookOutcome>,
    ) {
        let width = self.size[0];
        let left = book_left(width);
        let back_rect = [
            left + BOOK_PAGE_BACK_X,
            BOOK_TOP + BOOK_PAGE_BUTTON_Y,
            BOOK_PAGE_BUTTON_W,
            BOOK_PAGE_BUTTON_H,
        ];
        let fwd_rect = [
            left + BOOK_PAGE_FORWARD_X,
            BOOK_TOP + BOOK_PAGE_BUTTON_Y,
            BOOK_PAGE_BUTTON_W,
            BOOK_PAGE_BUTTON_H,
        ];
        match &mut self.mode {
            Mode::View {
                pages,
                current_page,
                hits,
                ..
            } => {
                // Text click events take precedence over buttons (`BookViewScreen.java:215-225`).
                if let Some(active) = hits.find(
                    (x.floor() as i32, y.floor() as i32),
                    ChatFind::Click { insertions: false },
                ) && let Some(event) = active.click.clone()
                {
                    match event {
                        ClickEvent::ChangePage(p) => {
                            let target = (p - 1).clamp(0, pages.len().saturating_sub(1) as i32);
                            *current_page = target as usize;
                        }
                        other => out.push(BookOutcome::ClickEvent(other)),
                    }
                    return;
                }
                let done_rect = [(width - 200) / 2, BOOK_MENU_CONTROLS_TOP, 200, 20];
                if contains(done_rect, x, y) {
                    out.push(BookOutcome::Click);
                    out.push(BookOutcome::Close);
                } else if *current_page + 1 < pages.len() && contains(fwd_rect, x, y) {
                    *current_page += 1;
                    out.push(BookOutcome::PageTurn);
                } else if *current_page > 0 && contains(back_rect, x, y) {
                    *current_page -= 1;
                    out.push(BookOutcome::PageTurn);
                }
            }
            Mode::Edit {
                hand,
                pages,
                current_page,
                field,
                focused_at,
                dragging,
                ..
            } => {
                let sign_rect = [width / 2 - 98 - 2, BOOK_MENU_CONTROLS_TOP, 98, 20];
                let done_rect = [width / 2 + 2, BOOK_MENU_CONTROLS_TOP, 98, 20];
                let edit_rect = [
                    (width - BOOK_TEXT_WIDTH) / 2 - 8,
                    EDIT_BOX_Y,
                    EDIT_BOX_W,
                    EDIT_BOX_H,
                ];
                if contains(sign_rect, x, y) {
                    out.push(BookOutcome::Click);
                    self.enter_sign();
                } else if contains(done_rect, x, y) {
                    out.push(BookOutcome::Click);
                    let mut saved = pages.clone();
                    trim_trailing_empty_pages(&mut saved);
                    out.push(BookOutcome::Save {
                        hand: *hand,
                        pages: saved,
                        title: None,
                    });
                    out.push(BookOutcome::Close);
                } else if contains(fwd_rect, x, y) {
                    let prev = *current_page;
                    if *current_page + 1 < pages.len() {
                        *current_page += 1;
                    } else if pages.len() < MAX_PAGES {
                        pages.push(String::new());
                        *current_page += 1;
                    }
                    if *current_page != prev {
                        field.set_value_allow_overflow(&pages[*current_page], font);
                        *focused_at = Instant::now();
                    }
                    out.push(BookOutcome::PageTurn);
                } else if *current_page > 0 && contains(back_rect, x, y) {
                    *current_page -= 1;
                    field.set_value_allow_overflow(&pages[*current_page], font);
                    *focused_at = Instant::now();
                    out.push(BookOutcome::PageTurn);
                } else if contains(edit_rect, x, y) {
                    let (ix, iy) = edit_inner_origin(width);
                    field.seek(x - f64::from(ix), y - f64::from(iy), shift, font);
                    *focused_at = Instant::now();
                    *dragging = true;
                }
            }
            Mode::Sign {
                hand,
                pages,
                title_box,
                focused_at,
                ..
            } => {
                let finalize_rect = [width / 2 - 100, BOOK_MENU_CONTROLS_TOP, 98, 20];
                let cancel_rect = [width / 2 + 2, BOOK_MENU_CONTROLS_TOP, 98, 20];
                let title_rect = [
                    (width - SIGN_TITLE_BOX_W) / 2 - 3,
                    SIGN_TITLE_BOX_Y,
                    SIGN_TITLE_BOX_W,
                    SIGN_TITLE_BOX_H,
                ];
                let title = title_box.value();
                if !title.trim().is_empty() && contains(finalize_rect, x, y) {
                    out.push(BookOutcome::Click);
                    out.push(BookOutcome::Save {
                        hand: *hand,
                        pages: pages.clone(),
                        title: Some(title.trim().to_owned()),
                    });
                    out.push(BookOutcome::Close);
                } else if contains(cancel_rect, x, y) {
                    out.push(BookOutcome::Click);
                    self.leave_sign(font);
                } else if contains(title_rect, x, y) {
                    *focused_at = Instant::now();
                }
            }
        }
    }

    fn key_press(&mut self, k: UiKey, font: &Font, out: &mut Vec<BookOutcome>) {
        if k.scancode == dialog_scancode::ESCAPE {
            out.push(BookOutcome::Close);
            return;
        }
        match &mut self.mode {
            Mode::View {
                pages,
                current_page,
                ..
            } => match k.scancode {
                SCANCODE_PAGE_UP if *current_page > 0 => {
                    *current_page -= 1;
                    out.push(BookOutcome::PageTurn);
                }
                SCANCODE_PAGE_DOWN if *current_page + 1 < pages.len() => {
                    *current_page += 1;
                    out.push(BookOutcome::PageTurn);
                }
                _ => {}
            },
            Mode::Edit {
                pages,
                current_page,
                field,
                focused_at,
                ..
            } => match k.scancode {
                SCANCODE_PAGE_UP => {
                    if *current_page > 0 {
                        *current_page -= 1;
                        field.set_value_allow_overflow(&pages[*current_page], font);
                        *focused_at = Instant::now();
                        out.push(BookOutcome::PageTurn);
                    }
                }
                SCANCODE_PAGE_DOWN => {
                    let prev = *current_page;
                    if *current_page + 1 < pages.len() {
                        *current_page += 1;
                    } else if pages.len() < MAX_PAGES {
                        pages.push(String::new());
                        *current_page += 1;
                    }
                    if *current_page != prev {
                        field.set_value_allow_overflow(&pages[*current_page], font);
                        *focused_at = Instant::now();
                        out.push(BookOutcome::PageTurn);
                    }
                }
                _ => {
                    let mk = multi_key_for(&k);
                    let paste = k.clipboard.as_deref().unwrap_or("");
                    let (taken, copied) = field.key(mk, k.shift, k.ctrl, paste, font);
                    if let Some(text) = copied {
                        out.push(BookOutcome::Copy(text));
                    }
                    if taken {
                        *focused_at = Instant::now();
                        if let Some(slot) = pages.get_mut(*current_page) {
                            *slot = field.value().to_owned();
                        }
                    }
                }
            },
            Mode::Sign {
                hand,
                pages,
                title_box,
                focused_at,
                ..
            } => {
                if matches!(
                    k.scancode,
                    dialog_scancode::RETURN | dialog_scancode::KP_ENTER
                ) {
                    let title = title_box.value();
                    if !title.trim().is_empty() {
                        out.push(BookOutcome::Save {
                            hand: *hand,
                            pages: pages.clone(),
                            title: Some(title.trim().to_owned()),
                        });
                        out.push(BookOutcome::Close);
                    }
                    return;
                }
                let ek = edit_key_for(&k);
                if matches!(ek, EditKey::Copy | EditKey::Cut) {
                    let sel = title_box.highlighted();
                    if !sel.is_empty() {
                        out.push(BookOutcome::Copy(sel));
                    }
                }
                let paste = k.clipboard.as_deref().unwrap_or("");
                if title_box.key(ek, k.shift, k.ctrl, paste).0 {
                    *focused_at = Instant::now();
                }
            }
        }
    }

    fn char_typed(&mut self, c: char, font: &Font) {
        match &mut self.mode {
            Mode::View { .. } => {}
            Mode::Edit {
                pages,
                current_page,
                field,
                focused_at,
                ..
            } => {
                let mut buf = [0u8; 4];
                let s = c.encode_utf8(&mut buf);
                field.insert(s, font);
                *focused_at = Instant::now();
                if let Some(slot) = pages.get_mut(*current_page) {
                    *slot = field.value().to_owned();
                }
            }
            Mode::Sign {
                title_box,
                focused_at,
                ..
            } => {
                let mut buf = [0u8; 4];
                if title_box.insert_text(c.encode_utf8(&mut buf)).is_some() {
                    *focused_at = Instant::now();
                }
            }
        }
    }

    fn enter_sign(&mut self) {
        let Mode::Edit {
            hand,
            owner,
            pages,
            current_page,
            title_draft,
            ..
        } = &mut self.mode
        else {
            return;
        };
        let mut title_box = EditBox::new(MAX_TITLE_CHARS);
        title_box.set_value(title_draft);
        let owner_name = std::mem::take(owner);
        let owner_tag = by_author_tag(&owner_name);
        self.mode = Mode::Sign {
            hand: *hand,
            owner: owner_name,
            owner_tag,
            pages: std::mem::take(pages),
            current_page: *current_page,
            title_box,
            focused_at: Instant::now(),
        };
    }

    fn leave_sign(&mut self, font: &Font) {
        let Mode::Sign {
            hand,
            owner,
            pages,
            current_page,
            title_box,
            ..
        } = &mut self.mode
        else {
            return;
        };
        let pages = std::mem::take(pages);
        let page = *current_page;
        let mut field = MultiField::new(
            BOOK_TEXT_WIDTH,
            MAX_PAGE_CHARS,
            Some((BOOK_EDIT_TEXT_HEIGHT / BOOK_LINE_HEIGHT) as usize),
        );
        if let Some(text) = pages.get(page) {
            field.set_value_allow_overflow(text, font);
        }
        self.mode = Mode::Edit {
            hand: *hand,
            owner: std::mem::take(owner),
            pages,
            current_page: page,
            field,
            needs_init: false,
            title_draft: title_box.value(),
            focused_at: Instant::now(),
            dragging: false,
        };
    }

    /// Lays out the screen into `layers` for this frame.
    pub fn draw(&mut self, layers: &mut DialogLayers, cx: &BookDrawContext<'_>) {
        self.memory.nick_set(cx.nick);
        self.memory.begin();
        layers.begin();
        layers.size = self.size;
        layers.blur = 0;
        layers.shown = true;
        let [width, height] = self.size;
        let left = book_left(width);
        let (mx, my) = self.pointer;

        let layout = layers.layer(None);
        // `Screen.extractTransparentBackground` (`isInGameUi() == true`).
        layout.gradient(0, 0, width, height, 0xC010_1010, 0xD010_1010);
        layout.book_picture(cx.book_texture, left, BOOK_TOP);

        let back_rect = [
            left + BOOK_PAGE_BACK_X,
            BOOK_TOP + BOOK_PAGE_BUTTON_Y,
            BOOK_PAGE_BUTTON_W,
            BOOK_PAGE_BUTTON_H,
        ];
        let fwd_rect = [
            left + BOOK_PAGE_FORWARD_X,
            BOOK_TOP + BOOK_PAGE_BUTTON_Y,
            BOOK_PAGE_BUTTON_W,
            BOOK_PAGE_BUTTON_H,
        ];

        let mut tooltip_to_draw: Option<ChatTooltip> = None;

        match &mut self.mode {
            Mode::View {
                pages,
                current_page,
                hits,
                text_tip,
            } => {
                hits.lines.clear();
                let done_rect = [(width - 200) / 2, BOOK_MENU_CONTROLS_TOP, 200, 20];
                layout.book_button(
                    cx.sprites,
                    cx.font,
                    cx.lang,
                    &mut self.memory,
                    done_rect,
                    &LABEL_DONE,
                    true,
                    contains(done_rect, mx, my),
                );
                if *current_page + 1 < pages.len() {
                    layout.book_page_button(
                        cx.sprites,
                        true,
                        fwd_rect[0],
                        fwd_rect[1],
                        contains(fwd_rect, mx, my),
                    );
                }
                if *current_page > 0 {
                    layout.book_page_button(
                        cx.sprites,
                        false,
                        back_rect[0],
                        back_rect[1],
                        contains(back_rect, mx, my),
                    );
                }
                layout.book_page_indicator(
                    cx.font,
                    cx.lang,
                    &mut self.memory,
                    left,
                    BOOK_TOP,
                    *current_page,
                    pages.len(),
                );
                if let Some(page) = pages.get(*current_page) {
                    layout.book_page_lines(
                        cx.font,
                        cx.lang,
                        &mut self.memory,
                        left,
                        BOOK_TOP,
                        page,
                        Some(&mut hits.lines),
                    );
                }
                tooltip_to_draw = text_tip.clone();
            }
            Mode::Edit {
                pages,
                current_page,
                field,
                focused_at,
                ..
            } => {
                let sign_rect = [width / 2 - 98 - 2, BOOK_MENU_CONTROLS_TOP, 98, 20];
                let done_rect = [width / 2 + 2, BOOK_MENU_CONTROLS_TOP, 98, 20];
                layout.book_button(
                    cx.sprites,
                    cx.font,
                    cx.lang,
                    &mut self.memory,
                    sign_rect,
                    &LABEL_SIGN,
                    true,
                    contains(sign_rect, mx, my),
                );
                layout.book_button(
                    cx.sprites,
                    cx.font,
                    cx.lang,
                    &mut self.memory,
                    done_rect,
                    &LABEL_DONE,
                    true,
                    contains(done_rect, mx, my),
                );
                layout.book_page_button(
                    cx.sprites,
                    true,
                    fwd_rect[0],
                    fwd_rect[1],
                    contains(fwd_rect, mx, my),
                );
                if *current_page > 0 {
                    layout.book_page_button(
                        cx.sprites,
                        false,
                        back_rect[0],
                        back_rect[1],
                        contains(back_rect, mx, my),
                    );
                }
                layout.book_page_indicator(
                    cx.font,
                    cx.lang,
                    &mut self.memory,
                    left,
                    BOOK_TOP,
                    *current_page,
                    pages.len(),
                );
                // Editable page text: never nick-swapped.
                let (ix, iy) = edit_inner_origin(width);
                let value = field.value();
                let cursor = field.cursor();
                let insert = cursor < value.len();
                let show_cursor = blink_visible(*focused_at);
                let mut cursor_drawn = false;
                let mut end_cx = ix;
                let mut end_cy = iy;
                let mut top = iy;
                for l in field.lines() {
                    let slice = &value[l.begin..l.end];
                    if !slice.is_empty() {
                        layout.text(
                            format_args!("{slice}"),
                            ix,
                            top,
                            BOOK_PAGE_TEXT_COLOUR,
                            false,
                        );
                    }
                    if insert && !cursor_drawn && cursor >= l.begin && cursor <= l.end {
                        let cx_pos = ix + text_width(cx.font, &value[l.begin..cursor]);
                        if show_cursor {
                            layout.over.fill(
                                cx_pos,
                                top - 1,
                                cx_pos + 1,
                                top + BOOK_LINE_HEIGHT,
                                BOOK_PAGE_TEXT_COLOUR,
                            );
                        }
                        cursor_drawn = true;
                    }
                    if !insert {
                        end_cx = ix + text_width(cx.font, slice);
                        end_cy = top;
                    }
                    top += BOOK_LINE_HEIGHT;
                }
                if show_cursor && !insert {
                    layout.text(
                        format_args!("_"),
                        end_cx,
                        end_cy,
                        BOOK_PAGE_TEXT_COLOUR,
                        false,
                    );
                }
                if field.has_selection() {
                    let (a, b) = field.selected();
                    let mut sel_top = iy;
                    for l in field.lines() {
                        if a > l.end {
                            sel_top += BOOK_LINE_HEIGHT;
                            continue;
                        }
                        if l.begin > b {
                            break;
                        }
                        let from = text_width(cx.font, &value[l.begin..a.max(l.begin)]);
                        let to = if b > l.end {
                            BOOK_TEXT_WIDTH
                        } else {
                            text_width(cx.font, &value[l.begin..b])
                        };
                        layout.over.fill(
                            ix + from,
                            sel_top,
                            ix + to,
                            sel_top + BOOK_LINE_HEIGHT,
                            SELECTION_COLOUR,
                        );
                        sel_top += BOOK_LINE_HEIGHT;
                    }
                }
            }
            Mode::Sign {
                owner_tag,
                title_box,
                focused_at,
                ..
            } => {
                let value = title_box.value();
                let can_sign = !value.trim().is_empty();
                let finalize_rect = [width / 2 - 100, BOOK_MENU_CONTROLS_TOP, 98, 20];
                let cancel_rect = [width / 2 + 2, BOOK_MENU_CONTROLS_TOP, 98, 20];
                layout.book_button(
                    cx.sprites,
                    cx.font,
                    cx.lang,
                    &mut self.memory,
                    finalize_rect,
                    &LABEL_FINALIZE,
                    can_sign,
                    can_sign && contains(finalize_rect, mx, my),
                );
                layout.book_button(
                    cx.sprites,
                    cx.font,
                    cx.lang,
                    &mut self.memory,
                    cancel_rect,
                    &LABEL_CANCEL,
                    true,
                    contains(cancel_rect, mx, my),
                );
                // `book.editTitle`, centred in the text area at y = 34.
                let header = self
                    .memory
                    .lines(&LABEL_EDIT_TITLE, Wrap::Single, cx.font, cx.lang)[0]
                    .clone();
                layout.styled(
                    &header,
                    [0, 0],
                    1,
                    left + BOOK_PAGE_TEXT_X + (BOOK_TEXT_WIDTH - header.width) / 2,
                    SIGN_HEADER_Y,
                    BOOK_PAGE_TEXT_COLOUR,
                    false,
                );
                // Centered borderless title EditBox at ((width - 114)/2 - 3, 50, 114, 20).
                let box_x = (width - SIGN_TITLE_BOX_W) / 2 - 3;
                let value_w = text_width(cx.font, &value);
                let tx = box_x + (SIGN_TITLE_BOX_W - value_w) / 2;
                let ty = SIGN_TITLE_BOX_Y + (SIGN_TITLE_BOX_H - 8) / 2;
                if !value.is_empty() {
                    layout.text(
                        format_args!("{value}"),
                        tx,
                        ty,
                        BOOK_PAGE_TEXT_COLOUR,
                        false,
                    );
                }
                let (cursor_u, anchor_u) = title_box.cursor();
                let caret = byte_at_utf16(&value, cursor_u);
                let anchor = byte_at_utf16(&value, anchor_u);
                let cursor_x = tx + text_width(cx.font, &value[..caret]);
                if anchor != caret {
                    let anchor_x = tx + text_width(cx.font, &value[..anchor]);
                    layout.over.fill(
                        cursor_x.min(anchor_x),
                        ty - 1,
                        cursor_x.max(anchor_x),
                        ty + 1 + BOOK_LINE_HEIGHT,
                        SELECTION_COLOUR,
                    );
                }
                if blink_visible(*focused_at) {
                    let units = value.encode_utf16().count();
                    let insert = cursor_u < units || units >= MAX_TITLE_CHARS;
                    if insert {
                        layout.over.fill(
                            cursor_x,
                            ty - 1,
                            cursor_x + 1,
                            ty + BOOK_LINE_HEIGHT,
                            BOOK_PAGE_TEXT_COLOUR,
                        );
                    } else {
                        layout.text(
                            format_args!("_"),
                            cursor_x,
                            ty,
                            BOOK_PAGE_TEXT_COLOUR,
                            false,
                        );
                    }
                }
                // `book.byAuthor(owner)` in dark_gray, centred at y = 60 (Nick Hider applied
                // via `self.memory.lines`!).
                let author =
                    self.memory.lines(owner_tag, Wrap::Single, cx.font, cx.lang)[0].clone();
                layout.styled(
                    &author,
                    [0, 0],
                    1,
                    left + BOOK_PAGE_TEXT_X + (BOOK_TEXT_WIDTH - author.width) / 2,
                    SIGN_AUTHOR_Y,
                    BOOK_PAGE_TEXT_COLOUR,
                    false,
                );
                // `book.finalizeWarning`, word-wrapped to width 114 at (left + 36, 82).
                let warning = self.memory.lines(
                    &LABEL_FINALIZE_WARNING,
                    Wrap::Split(BOOK_TEXT_WIDTH),
                    cx.font,
                    cx.lang,
                );
                for (i, line) in warning.iter().enumerate() {
                    layout.styled(
                        line,
                        [0, 0],
                        1,
                        left + BOOK_PAGE_TEXT_X,
                        SIGN_WARNING_Y + i as i32 * BOOK_LINE_HEIGHT,
                        BOOK_PAGE_TEXT_COLOUR,
                        false,
                    );
                }
            }
        }

        // Hover tooltip over book text, on a layer above the book screen.
        if let Some(tip) = tooltip_to_draw {
            let at = ((mx.floor() as i32, my.floor() as i32), (width, height));
            layers.layer(None);
            let (layout, stacks) = layers.current_and_stacks();
            match tip {
                ChatTooltip::Text(t) | ChatTooltip::Tag(t) => {
                    let lines = self.memory.lines(&t, Wrap::Split(210), cx.font, cx.lang);
                    layout.tooltip_text(cx.sprites, &lines, false, None, at.0, at.1);
                }
                ChatTooltip::Lines(lines) => {
                    let laid: Vec<_> = lines
                        .iter()
                        .map(|l| self.memory.lines(l, Wrap::Single, cx.font, cx.lang)[0].clone())
                        .collect();
                    layout.tooltip_text(cx.sprites, &laid, false, None, at.0, at.1);
                }
                ChatTooltip::Item(item) => {
                    if !layout.tooltip_with_picture(
                        cx.sprites,
                        cx.font,
                        cx.lang,
                        &mut self.memory,
                        stacks,
                        &item,
                        cx.container_preview,
                        at,
                    ) {
                        let laid: Vec<_> = item
                            .lines
                            .iter()
                            .map(|l| {
                                self.memory.lines(l, Wrap::Single, cx.font, cx.lang)[0].clone()
                            })
                            .collect();
                        layout.tooltip_text(
                            cx.sprites,
                            &laid,
                            true,
                            item.style.as_deref(),
                            at.0,
                            at.1,
                        );
                    }
                }
            }
        }
    }
}

/// Top-left of editable page text inside `BookEditScreen`'s `MultiLineEditBox`.
fn edit_inner_origin(width: i32) -> (i32, i32) {
    (
        (width - BOOK_TEXT_WIDTH) / 2 - 8 + EDIT_PADDING,
        EDIT_BOX_Y + EDIT_PADDING,
    )
}

/// `BookEditScreen.eraseEmptyTrailingPages` (`BookEditScreen.java:163-169`).
pub fn trim_trailing_empty_pages(pages: &mut Vec<String>) {
    while pages.last().is_some_and(String::is_empty) {
        pages.pop();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use ruthenium_assets::font::Glyph;
    use ruthenium_assets::meta::GuiScaling;
    use ruthenium_protocol::nbt::Compound;

    use super::*;
    use crate::draw::{DrawList, SpriteInfo};

    fn font() -> Font {
        Font::of_glyphs((' '..='~').map(|c| {
            (
                c,
                Glyph {
                    advance: 6.0,
                    ..Glyph::MISSING
                },
            )
        }))
    }

    struct Names(RefCell<Vec<String>>);

    impl Names {
        fn sprites(&self) -> HudSprites {
            HudSprites::with(99, |id| {
                let mut list = self.0.borrow_mut();
                let idx = list.len();
                list.push(id.path().to_owned());
                SpriteInfo {
                    uv: [idx as f32, 0.0, idx as f32 + 1.0, 1.0],
                    width: 16,
                    height: 16,
                    scaling: GuiScaling::Stretch,
                }
            })
        }

        fn of(&self, list: &DrawList, name: &str) -> Vec<[i32; 4]> {
            let names = self.0.borrow();
            list.quads()
                .iter()
                .filter(|q| {
                    q.texture == 99 && names.get(q.uv[0] as usize).map(String::as_str) == Some(name)
                })
                .map(|q| {
                    [
                        q.rect[0] as i32,
                        q.rect[1] as i32,
                        (q.rect[2] - q.rect[0]) as i32,
                        (q.rect[3] - q.rect[1]) as i32,
                    ]
                })
                .collect()
        }
    }

    fn lang() -> HashMap<String, String> {
        [
            ("gui.done", "Done"),
            ("gui.cancel", "Cancel"),
            ("book.signButton", "Sign..."),
            ("book.finalizeButton", "Sign and Close"),
            ("book.editTitle", "Enter Book Title:"),
            ("book.byAuthor", "by %1$s"),
            (
                "book.finalizeWarning",
                "Note! When you sign the book, it will no longer be editable.",
            ),
            ("book.pageIndicator", "Page %1$s of %2$s"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
    }

    fn drawn_texts(layers: &DialogLayers) -> Vec<(String, i32, i32, u32, bool)> {
        layers
            .layers()
            .iter()
            .flat_map(|l| l.layout.texts[..l.layout.texts_used].iter())
            .map(|t| {
                let s = match &t.line {
                    Some(l) => l.chars.iter().map(|(c, _)| *c).collect(),
                    None => t.text.clone(),
                };
                (s, t.x as i32, t.y as i32, t.color, t.shadow)
            })
            .collect()
    }

    fn key(scancode: u32) -> UiEvent {
        UiEvent::Key(UiKey {
            scancode,
            shift: false,
            ctrl: false,
            clipboard: None,
        })
    }

    fn click(x: i32, y: i32) -> UiEvent {
        UiEvent::Press {
            x: f64::from(x),
            y: f64::from(y),
            button: 1,
            shift: false,
        }
    }

    #[test]
    fn book_view_screen_layout_navigation_and_click_events() {
        let f = font();
        let l = lang();
        let names = Names(RefCell::new(Vec::new()));
        let sprites = names.sprites();

        // Page 0: long wrapping text + clickable change_page and run_command spans.
        let mut jump = Compound::new();
        jump.put("text", Tag::String("Go3".into()));
        let mut jump_ev = Compound::new();
        jump_ev.put("action", Tag::String("change_page".into()));
        jump_ev.put("page", Tag::Int(3));
        jump.put("click_event", Tag::Compound(jump_ev));

        let mut cmd = Compound::new();
        cmd.put("text", Tag::String(" Run".into()));
        let mut cmd_ev = Compound::new();
        cmd_ev.put("action", Tag::String("run_command".into()));
        cmd_ev.put("command", Tag::String("/say hi".into()));
        cmd.put("click_event", Tag::Compound(cmd_ev));

        let mut p0 = Compound::new();
        p0.put("text", Tag::String(String::new()));
        p0.put(
            "extra",
            Tag::List(vec![Tag::Compound(jump), Tag::Compound(cmd)]),
        );

        let twenty_lines = (1..=20)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");

        let pages: Arc<[Arc<Tag>]> = vec![
            Arc::new(Tag::Compound(p0)),
            Arc::new(Tag::String("Page two body".into())),
            Arc::new(Tag::String(twenty_lines)),
        ]
        .into();

        let mut screen = BookScreen::view(pages);
        assert!(screen.is_view() && !screen.wants_text_input());
        screen.layout([480, 270], &f);
        let bl = book_left(480);
        assert_eq!(bl, 144);

        let mut layers = DialogLayers::default();
        let cx = BookDrawContext {
            sprites: &sprites,
            font: &f,
            lang: &l,
            book_texture: Some(7),
            nick: None,
            container_preview: None,
        };
        screen.draw(&mut layers, &cx);

        // Book background drawn once at (144, 2) with size 192x192.
        let book_quads: Vec<_> = layers.layers()[0]
            .layout
            .under
            .quads()
            .iter()
            .filter(|q| q.texture == 7)
            .collect();
        assert_eq!(book_quads.len(), 1);
        assert_eq!(book_quads[0].rect, [144.0, 2.0, 336.0, 194.0]);

        // Done button is 200x20 at ((480-200)/2, 196) = (140, 196).
        assert_eq!(
            names.of(&layers.layers()[0].layout.under, "widget/button"),
            [[140, 196, 200, 20]]
        );
        // Page 0: Forward visible at (bl+116, 159), Back hidden.
        assert_eq!(
            names.of(&layers.layers()[0].layout.under, "widget/page_forward"),
            [[bl + 116, 159, 23, 13]]
        );
        assert!(
            names
                .of(&layers.layers()[0].layout.under, "widget/page_backward")
                .is_empty()
        );
        // Page indicator right-aligned at (bl+148, 18), black, no shadow.
        let t = drawn_texts(&layers);
        let ind = t.iter().find(|t| t.0 == "Page 1 of 3").unwrap();
        assert_eq!(ind.1 + ind.0.len() as i32 * 6, bl + 148);
        assert_eq!((ind.2, ind.3, ind.4), (18, 0xFF00_0000, false));

        // Click on " Run" triggers ClickEvent::RunCommand.
        let out = screen.event(click(bl + 36 + 24, 34), &f);
        assert_eq!(
            out,
            vec![BookOutcome::ClickEvent(ClickEvent::RunCommand(
                "/say hi".into()
            ))]
        );
        // Click on "Go3" triggers ChangePage(3) -> jumps directly to page index 2 without PageTurn sound.
        let out = screen.event(click(bl + 36 + 2, 34), &f);
        assert!(out.is_empty());
        assert_eq!(screen.current_page(), 2);

        // Draw page 2: twenty lines capped to 14 (128 / 9), Forward hidden, Back visible.
        screen.draw(&mut layers, &cx);
        let t = drawn_texts(&layers);
        assert_eq!(t.iter().filter(|t| t.1 == bl + 36).count(), 14);
        assert!(
            names
                .of(&layers.layers()[0].layout.under, "widget/page_forward")
                .is_empty()
        );
        assert_eq!(
            names.of(&layers.layers()[0].layout.under, "widget/page_backward"),
            [[bl + 43, 159, 23, 13]]
        );

        // PageUp turns back with PageTurn sound; PageDown turns forward.
        assert_eq!(
            screen.event(key(SCANCODE_PAGE_UP), &f),
            vec![BookOutcome::PageTurn]
        );
        assert_eq!(screen.current_page(), 1);
        assert_eq!(
            screen.event(key(SCANCODE_PAGE_DOWN), &f),
            vec![BookOutcome::PageTurn]
        );
        assert_eq!(screen.current_page(), 2);
        // Clicking Back button turns back with PageTurn sound.
        assert_eq!(
            screen.event(click(bl + 43 + 5, 159 + 5), &f),
            vec![BookOutcome::PageTurn]
        );
        assert_eq!(screen.current_page(), 1);
        // Inventory key (scancode E = 8) does NOT close the book screen.
        assert!(screen.event(key(8), &f).is_empty());
        // Escape closes.
        assert_eq!(
            screen.event(key(dialog_scancode::ESCAPE), &f),
            vec![BookOutcome::Close]
        );
        // Done button plays Click and closes.
        assert_eq!(
            screen.event(click(240, 206), &f),
            vec![BookOutcome::Click, BookOutcome::Close]
        );
    }

    #[test]
    fn book_view_screen_applies_nick_hider_preserving_styles_and_updating_dynamically() {
        let f = font();
        let l = lang();
        let names = Names(RefCell::new(Vec::new()));
        let sprites = names.sprites();

        // Coloured page mentioning login name and renamed nick.
        let mut span = Compound::new();
        span.put("text", Tag::String("Dear Developer and AltNick!".into()));
        span.put("color", Tag::String("blue".into()));
        let pages: Arc<[Arc<Tag>]> = vec![Arc::new(Tag::Compound(span))].into();

        let mut screen = BookScreen::view(pages);
        screen.layout([480, 270], &f);
        let mut layers = DialogLayers::default();
        let nick = NickSwap::of(&["Developer", "AltNick"], "You").unwrap();
        let cx = BookDrawContext {
            sprites: &sprites,
            font: &f,
            lang: &l,
            book_texture: Some(7),
            nick: Some(&nick),
            container_preview: None,
        };
        screen.draw(&mut layers, &cx);
        let page_lines: Vec<_> = layers.layers()[0].layout.texts
            [..layers.layers()[0].layout.texts_used]
            .iter()
            .filter(|t| t.x as i32 == book_left(480) + 36)
            .collect();
        let shown: String = page_lines
            .iter()
            .map(|t| {
                t.line
                    .as_ref()
                    .unwrap()
                    .chars
                    .iter()
                    .map(|(c, _)| *c)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(shown, "Dear You and You!");
        // Inner blue style (#5555FF) is preserved on every swapped character.
        for t in &page_lines {
            for &(_, style) in &t.line.as_ref().unwrap().chars {
                assert_eq!(style.color, Some(0x5555FF));
            }
        }

        // Dynamic update when Nick Hider changes to another replacement, then turns off.
        let nick2 = NickSwap::of(&["Developer", "AltNick"], "Hero").unwrap();
        let cx2 = BookDrawContext {
            nick: Some(&nick2),
            ..cx
        };
        screen.draw(&mut layers, &cx2);
        let shown2: String = layers.layers()[0].layout.texts
            [..layers.layers()[0].layout.texts_used]
            .iter()
            .filter(|t| t.x as i32 == book_left(480) + 36)
            .map(|t| {
                t.line
                    .as_ref()
                    .unwrap()
                    .chars
                    .iter()
                    .map(|(c, _)| *c)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(shown2, "Dear Hero and Hero!");

        let cx_off = BookDrawContext { nick: None, ..cx };
        screen.draw(&mut layers, &cx_off);
        let shown_off: String = layers.layers()[0].layout.texts
            [..layers.layers()[0].layout.texts_used]
            .iter()
            .filter(|t| t.x as i32 == book_left(480) + 36)
            .map(|t| {
                t.line
                    .as_ref()
                    .unwrap()
                    .chars
                    .iter()
                    .map(|(c, _)| *c)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(shown_off, "Dear Developer and AltNick!");
    }

    #[test]
    fn book_edit_screen_editing_appending_trimming_and_saving_without_nick_hider_mutation() {
        let f = font();
        let l = lang();
        let names = Names(RefCell::new(Vec::new()));
        let sprites = names.sprites();

        let mut screen = BookScreen::edit(Hand::Main, Vec::new(), "Developer".into());
        assert!(screen.is_edit() && screen.wants_text_input());
        assert_eq!(screen.page_count(), 1);
        screen.layout([480, 270], &f);
        let bl = book_left(480);

        // Type into page 1.
        for c in "Hello Developer".chars() {
            screen.event(UiEvent::Char(c), &f);
        }
        assert_eq!(
            screen.edit_pages(),
            Some(&["Hello Developer".to_owned()][..])
        );

        // Drawing with Nick Hider active must NOT swap editable page text.
        let mut layers = DialogLayers::default();
        let nick = NickSwap::new("Developer", "You").unwrap();
        let cx = BookDrawContext {
            sprites: &sprites,
            font: &f,
            lang: &l,
            book_texture: Some(7),
            nick: Some(&nick),
            container_preview: None,
        };
        screen.draw(&mut layers, &cx);
        let texts = drawn_texts(&layers);
        assert!(
            texts.iter().any(|t| t.0 == "Hello Developer"),
            "editable text must not be nick-swapped: {texts:?}"
        );
        // Sign... (width 98 at 240 - 100 = 140, 196) and Done (width 98 at 242, 196).
        assert_eq!(
            names.of(&layers.layers()[0].layout.under, "widget/button"),
            [[140, 196, 98, 20], [242, 196, 98, 20]]
        );

        // Forward button on last page appends an empty page (up to MAX_PAGES = 100).
        let out = screen.event(click(bl + 116 + 5, 159 + 5), &f);
        assert_eq!(out, vec![BookOutcome::PageTurn]);
        assert_eq!((screen.current_page(), screen.page_count()), (1, 2));
        // Append one more blank page via PageDown.
        let out = screen.event(key(SCANCODE_PAGE_DOWN), &f);
        assert_eq!(out, vec![BookOutcome::PageTurn]);
        assert_eq!((screen.current_page(), screen.page_count()), (2, 3));

        // Pressing Done trims trailing empty pages and emits Save(title: None) with raw
        // un-swapped text!
        let out = screen.event(click(242 + 10, 196 + 10), &f);
        assert_eq!(
            out,
            vec![
                BookOutcome::Click,
                BookOutcome::Save {
                    hand: Hand::Main,
                    pages: vec!["Hello Developer".into()],
                    title: None,
                },
                BookOutcome::Close,
            ]
        );

        // Cannot append beyond 100 pages.
        let mut full =
            BookScreen::edit(Hand::Main, vec!["x".into(); MAX_PAGES], "Developer".into());
        full.layout([480, 270], &f);
        for _ in 0..MAX_PAGES {
            full.event(key(SCANCODE_PAGE_DOWN), &f);
        }
        assert_eq!(full.page_count(), MAX_PAGES);
        assert_eq!(full.current_page(), MAX_PAGES - 1);

        // Enforce 14-line limit (126 / 9) when typing newlines.
        let mut lined = BookScreen::edit(Hand::Main, Vec::new(), "Developer".into());
        lined.layout([480, 270], &f);
        for _ in 0..20 {
            lined.event(key(dialog_scancode::RETURN), &f);
        }
        assert_eq!(lined.edit_pages().unwrap()[0].matches('\n').count(), 13);

        // Escape closes without saving.
        assert_eq!(
            lined.event(key(dialog_scancode::ESCAPE), &f),
            vec![BookOutcome::Close]
        );
    }

    /// "Sign and Close" is wider than its button in about 45 of the game's languages: it
    /// scrolls inside it (and once ended the client).
    #[test]
    fn a_label_wider_than_its_button_scrolls_in_it() {
        let f = font();
        let mut l = lang();
        let names = Names(RefCell::new(Vec::new()));
        let sprites = names.sprites();
        let mut screen = BookScreen::edit(Hand::Off, vec!["Page".into()], "Developer".into());
        screen.layout([480, 270], &f);
        screen.event(click(150, 206), &f);
        assert!(screen.is_sign());
        let mut layers = DialogLayers::default();
        // Six wide a letter, in 94: 15 letters fit, 16 don't.
        for (letters, fits) in [(1, true), (15, true), (16, false), (40, false)] {
            let label = "W".repeat(letters);
            l.insert("book.finalizeButton".into(), label.clone());
            let cx = BookDrawContext {
                sprites: &sprites,
                font: &f,
                lang: &l,
                book_texture: Some(7),
                nick: None,
                container_preview: None,
            };
            screen.memory = HudMemory::default();
            screen.draw(&mut layers, &cx);
            let shown = |t: &&super::super::HudText| {
                t.line
                    .as_ref()
                    .is_some_and(|l| l.chars.iter().map(|(c, _)| *c).eq(label.chars()))
            };
            let layout = &layers.layers()[0].layout;
            let t = layout.texts().iter().find(shown).expect("the label");
            let (x, width) = (t.x as i32, letters as i32 * 6);
            assert_eq!(t.y, 202.0);
            if fits {
                assert_eq!((x, t.clip), (189 - width / 2, None), "{letters}");
            } else {
                assert_eq!(t.clip, Some([142, 196, 236, 216]), "{letters}");
                assert!((142 - (width - 94)..=142).contains(&x), "{letters}: {x}");
            }
        }
    }

    #[test]
    fn book_sign_screen_validation_cancel_draft_and_nick_hidden_author() {
        let f = font();
        let l = lang();
        let names = Names(RefCell::new(Vec::new()));
        let sprites = names.sprites();

        let mut screen =
            BookScreen::edit(Hand::Off, vec!["By Developer".into()], "Developer".into());
        screen.layout([480, 270], &f);

        // Click "Sign..." at (240 - 100 = 140, 196, 98, 20).
        let out = screen.event(click(150, 206), &f);
        assert_eq!(out, vec![BookOutcome::Click]);
        assert!(screen.is_sign() && screen.wants_text_input());

        // With empty or whitespace-only title, Sign and Close is disabled and Enter does nothing.
        assert!(screen.event(click(150, 206), &f).is_empty());
        assert!(screen.event(key(dialog_scancode::RETURN), &f).is_empty());
        for c in "   ".chars() {
            screen.event(UiEvent::Char(c), &f);
        }
        assert!(screen.event(click(150, 206), &f).is_empty());
        assert!(screen.event(key(dialog_scancode::RETURN), &f).is_empty());

        // Draw Sign screen with Nick Hider active: author line shows "by You",
        // Sign and Close button uses disabled sprite.
        let mut layers = DialogLayers::default();
        let nick = NickSwap::new("Developer", "You").unwrap();
        let cx = BookDrawContext {
            sprites: &sprites,
            font: &f,
            lang: &l,
            book_texture: Some(7),
            nick: Some(&nick),
            container_preview: None,
        };
        screen.draw(&mut layers, &cx);
        let texts = drawn_texts(&layers);
        assert!(
            texts
                .iter()
                .any(|t| t.0 == "Enter Book Title:" && t.2 == 34)
        );
        assert!(
            texts.iter().any(|t| t.0 == "by You" && t.2 == 60),
            "author line must be nick-hidden: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.2 >= 82 && t.0.contains("Note!")),
            "finalizeWarning must appear at y >= 82: {texts:?}"
        );
        assert_eq!(
            names.of(&layers.layers()[0].layout.under, "widget/button_disabled"),
            [[140, 196, 98, 20]]
        );

        // Clear spaces and type a title longer than 15 chars -> capped at 15.
        screen.event(
            UiEvent::Key(UiKey {
                scancode: dialog_scancode::A,
                shift: false,
                ctrl: true,
                clipboard: None,
            }),
            &f,
        );
        screen.event(key(dialog_scancode::BACKSPACE), &f);
        for c in "  Dev Diary 123456789".chars() {
            screen.event(UiEvent::Char(c), &f);
        }
        assert_eq!(screen.title_value().as_deref(), Some("  Dev Diary 123"));

        // Click Cancel at (242, 196, 98, 20) -> returns to Edit preserving draft title.
        assert_eq!(screen.event(click(250, 206), &f), vec![BookOutcome::Click]);
        assert!(screen.is_edit());
        assert_eq!(screen.title_value().as_deref(), Some("  Dev Diary 123"));

        // Re-enter Sign -> draft title is still there, and clicking Sign and Close emits
        // Save with trimmed title and UNTOUCHED pages (no Nick Hider mutation!).
        screen.event(click(150, 206), &f);
        assert!(screen.is_sign());
        let out = screen.event(click(150, 206), &f);
        assert_eq!(
            out,
            vec![
                BookOutcome::Click,
                BookOutcome::Save {
                    hand: Hand::Off,
                    pages: vec!["By Developer".into()],
                    title: Some("Dev Diary 123".into()),
                },
                BookOutcome::Close,
            ]
        );
    }
}
