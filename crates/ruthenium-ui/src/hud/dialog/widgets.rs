//! The screens' widgets, state, layout, input and drawing (see the parent module).

use std::sync::Arc;
use std::time::Instant;

use ruthenium_assets::Font;
use ruthenium_protocol::dialog::{
    self as d, AfterAction, Body, ClickEvent, Control, Dialog, Kind, Text, Value,
};
use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_protocol::text::{Active, Lang};
use ruthenium_sim::item::Stack;
use ruthenium_sim::menu::work::edit_box::{EditBox, EditKey};
use ruthenium_sim::session::ItemTooltip;

use super::DialogLayers;
use super::layout::{self, Cell, Grid, Node, Scroll};
use super::multiline::{self, MultiField};
use crate::draw::SpriteInfo;
use crate::hud::text::{HudMemory, TextLine, Wrap, head_by_width};
use crate::hud::{
    ChatFind, ChatHits, ChatPose, ChatTooltip, HitLine, HudSprites, WHITE, text_width,
};

/// Vanilla's widget and screen numbers.
const BUTTON_HEIGHT: i32 = 20;
const HEADER: i32 = 33;
/// `ButtonListDialogScreen.FOOTER_MARGIN`: a list's footer without an exit button.
const FOOTER_MARGIN: i32 = 5;
/// The scroll bar's width and the room beside it (`AbstractScrollArea.SCROLLBAR_WIDTH`,
/// `ScrollableLayout.DEFAULT_SCROLLBAR_SPACING`), and how far a notch scrolls.
const SCROLLBAR: i32 = 6;
const SCROLLBAR_SPACING: i32 = 4;
const SCROLL_RATE: f64 = 10.0;
const SCROLLER_MIN: i32 = 32;
/// `Checkbox.getBoxSize`: the font's line height and 8.
const BOX: i32 = 9 + 8;
/// `FocusableTextWidget.DEFAULT_PADDING`.
const PADDING: i32 = 4;
/// `Tooltip.MAX_WIDTH`.
const TOOLTIP_WIDTH: i32 = 170;
/// Colours: an inactive label (`-6250336`), an edit box's text (`-2039584`), the
/// multi-line box's caret (`-3092272`) and the warning under a link (`-13108`).
const GREY: u32 = 0xFFA0_A0A0;
const EDIT_TEXT: u32 = 0xFFE0_E0E0;
const MULTI_CURSOR: u32 = 0xFFD0_D0D0;
const LINK_WARNING: u32 = 0xFFFF_CCCC;
/// The selection, see-through blue as the chat's is drawn.
const SELECTION: u32 = 0x8000_00FF;
/// A caret blinks every 300 ms (`TextCursorUtils.isCursorVisible`).
const BLINK_MS: u128 = 300;

/// SDL scancodes the screens read.
pub mod scancode {
    pub const A: u32 = 4;
    pub const C: u32 = 6;
    pub const V: u32 = 25;
    pub const X: u32 = 27;
    pub const RETURN: u32 = 40;
    pub const ESCAPE: u32 = 41;
    pub const BACKSPACE: u32 = 42;
    pub const TAB: u32 = 43;
    pub const SPACE: u32 = 44;
    pub const HOME: u32 = 74;
    pub const DELETE: u32 = 76;
    pub const END: u32 = 77;
    pub const RIGHT: u32 = 79;
    pub const LEFT: u32 = 80;
    pub const DOWN: u32 = 81;
    pub const UP: u32 = 82;
    pub const KP_ENTER: u32 = 88;
}

/// The sprites the screens draw with.
#[derive(Debug, Clone)]
pub(in crate::hud) struct DialogSprites {
    /// Normal, disabled, highlighted.
    button: [SpriteInfo; 3],
    warning: [SpriteInfo; 3],
    /// Normal, highlighted (focused).
    text_field: [SpriteInfo; 2],
    /// Plain, highlighted, selected, selected and highlighted.
    checkbox: [SpriteInfo; 4],
    slider: [SpriteInfo; 2],
    handle: [SpriteInfo; 2],
    scroller: SpriteInfo,
    scroller_background: SpriteInfo,
}

impl DialogSprites {
    pub(in crate::hud) fn with(s: &impl Fn(&str) -> SpriteInfo) -> DialogSprites {
        DialogSprites {
            button: [
                "widget/button",
                "widget/button_disabled",
                "widget/button_highlighted",
            ]
            .map(s),
            warning: [
                "dialog/warning_button",
                "dialog/warning_button_disabled",
                "dialog/warning_button_highlighted",
            ]
            .map(s),
            text_field: ["widget/text_field", "widget/text_field_highlighted"].map(s),
            checkbox: [
                "widget/checkbox",
                "widget/checkbox_highlighted",
                "widget/checkbox_selected",
                "widget/checkbox_selected_highlighted",
            ]
            .map(s),
            slider: ["widget/slider", "widget/slider_highlighted"].map(s),
            handle: ["widget/slider_handle", "widget/slider_handle_highlighted"].map(s),
            scroller: s("widget/scroller"),
            scroller_background: s("widget/scroller_background"),
        }
    }
}

/// `WidgetSprites.get`: disabled, else highlighted or not.
fn pick(sprites: &[SpriteInfo; 3], active: bool, lit: bool) -> &SpriteInfo {
    match (active, lit) {
        (false, _) => &sprites[1],
        (true, true) => &sprites[2],
        (true, false) => &sprites[0],
    }
}

/// An item body's stack, made by the session (`ItemStackTemplate.create`), and its
/// tooltip.
#[derive(Debug, Clone)]
pub struct DialogItem {
    pub stack: Stack,
    pub tooltip: Option<Arc<ItemTooltip>>,
}

/// What a screen is.
#[derive(Debug, Clone)]
pub enum ScreenKind {
    /// A server's dialog: `list` is the buttons of its list (a multi-action dialog's
    /// actions, the server's links, the dialogs of a list), `items` its item bodies'
    /// stacks.
    Dialog {
        dialog: Arc<Dialog>,
        list: Vec<d::Button>,
        items: Vec<DialogItem>,
    },
    /// `ConfirmScreen`: a title, a message, a line in red under it (`ConfirmLinkScreen`'s
    /// warning) and buttons with their widths.
    Confirm {
        title: Text,
        message: Text,
        warning: Option<Text>,
        buttons: Vec<(Text, i32)>,
    },
    /// `WaitingForResponseScreen`, since it opened.
    Waiting { since: Instant },
}

/// What the player did, in GUI units.
#[derive(Debug, Clone, PartialEq)]
pub enum UiEvent {
    /// A mouse button (SDL's numbering: 1 is the left) went down.
    Press {
        x: f64,
        y: f64,
        button: u8,
        shift: bool,
    },
    Release {
        x: f64,
        y: f64,
        button: u8,
    },
    /// The pointer moved (a drag while a button is held).
    Moved {
        x: f64,
        y: f64,
    },
    /// The wheel: notches up are positive.
    Scroll {
        x: f64,
        y: f64,
        amount: f64,
    },
    Key(UiKey),
    Char(char),
}

/// A key press (a held key's repeats too).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiKey {
    pub scancode: u32,
    pub shift: bool,
    /// The platform's shortcut key (control, or command on macOS).
    pub ctrl: bool,
    /// The clipboard's text, for a paste.
    pub clipboard: Option<String>,
}

/// What a screen asks of its owner.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// A dialog's button (`DialogScreen.runAction`): the click event its action made of
    /// the inputs (none: no action), and what to show after.
    Run(Option<ClickEvent>, AfterAction),
    /// The dialog closes (`onClose`: Escape): its cancel action, then back.
    Close(Option<ClickEvent>),
    /// The warning button (`DialogScreen.WarningScreen`).
    Warning,
    /// A confirmation's button, by its index.
    Pressed(usize),
    /// Escape on a confirmation (its "no").
    Escape,
    /// The waiting screen's Back.
    Back,
    /// Text for the clipboard.
    Copy(String),
    /// A button's click sound.
    Click,
}

/// A widget of a screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Title,
    Warning,
    /// A plain message body, by its body's index.
    Message(usize),
    /// An item body's item and its description, by body index.
    Item(usize),
    ItemText(usize),
    /// A text input's label, by input index.
    Label(usize),
    Input(usize),
    /// A list button, a footer button (a simple dialog's main actions, a list's exit
    /// button), a confirmation's button.
    List(usize),
    Footer(usize),
    /// A confirmation's message and its warning line.
    ConfirmText,
    ConfirmWarning,
}

impl Part {
    /// Whether the widget takes the focus (`AbstractWidget.nextFocusPath`: active ones).
    fn focusable(self) -> bool {
        !matches!(
            self,
            Part::Title | Part::Label(_) | Part::ConfirmText | Part::ConfirmWarning
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Placed {
    part: Part,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    /// In the scrolled body: its y is as if not scrolled.
    body: bool,
}

/// An input's state.
#[derive(Debug, Clone)]
enum InputState {
    Text {
        edit: EditBox,
        display: usize,
        focused_at: Instant,
    },
    /// The initial text waits for the font, at the first layout.
    Multi {
        field: MultiField,
        initial: Option<String>,
        scroll: f64,
        focused_at: Instant,
    },
    Check(bool),
    Cycle {
        index: usize,
        message: Text,
    },
    Slider {
        value: f64,
        can_change: bool,
        dragging: bool,
        message: Text,
    },
}

/// The laid out screen for one size.
#[derive(Debug, Clone, Default)]
struct Laid {
    size: [i32; 2],
    widgets: Vec<Placed>,
    /// The scroll container (x, y, w, h) and its content's height.
    scroll: Option<([i32; 4], i32)>,
    /// The tab order: widget indices.
    tab: Vec<usize>,
    /// The body texts' lines that do anything, where they are drawn with the body not
    /// scrolled, for the pointer (`AbstractStringWidget.visitLines`).
    texts: Vec<(Part, ChatHits)>,
}

/// See the module docs.
#[derive(Debug)]
pub struct DialogScreen {
    pub kind: ScreenKind,
    inputs: Vec<InputState>,
    memory: HudMemory,
    laid: Laid,
    focus: Option<Part>,
    /// The last input was the keyboard's (`getLastInputType().isKeyboard()`).
    keyboard: bool,
    scroll: f64,
    scrolling: bool,
    /// The left button is held over the focused widget (`isDragging`).
    dragging: bool,
    pointer: (f64, f64),
    /// Translated texts made here.
    texts: Vec<(String, Text)>,
    /// What the body text under the pointer shows, as the owner made it
    /// ([`DialogScreen::text_hover`], [`DialogScreen::set_text_tooltip`]).
    text_tip: Option<ChatTooltip>,
}

/// A plain message body's, or an item body's description's, message.
fn body_message(dialog: &Dialog, i: usize) -> Option<&d::Message> {
    match dialog.common.body.get(i)? {
        Body::Message(m)
        | Body::Item {
            description: Some(m),
            ..
        } => Some(m),
        Body::Item { .. } => None,
    }
}

/// `Component.translatable(key, args...)` as a tag.
fn translated(key: &str, args: Vec<Tag>) -> Text {
    let mut c = Compound::new();
    c.put("translate", Tag::String(key.into()));
    c.put("with", Tag::List(args));
    Arc::new(Tag::Compound(c))
}

/// `Mth.lerp` of doubles.
fn lerp(t: f64, a: f64, b: f64) -> f64 {
    a + t * (b - a)
}

fn inside(r: [i32; 4], x: f64, y: f64) -> bool {
    x >= f64::from(r[0])
        && y >= f64::from(r[1])
        && x < f64::from(r[0] + r[2])
        && y < f64::from(r[1] + r[3])
}

fn intersect(a: Option<[i32; 4]>, b: [i32; 4]) -> [i32; 4] {
    match a {
        None => b,
        Some(a) => [
            a[0].max(b[0]),
            a[1].max(b[1]),
            a[2].min(b[2]),
            a[3].min(b[3]),
        ],
    }
}

/// The key an edit box reads (`EditBox.keyPressed`).
fn edit_key(code: u32, ctrl: bool) -> EditKey {
    use scancode as s;
    match code {
        s::BACKSPACE => EditKey::Backspace,
        s::DELETE => EditKey::Delete,
        s::HOME => EditKey::Home,
        s::END => EditKey::End,
        s::RIGHT => EditKey::Right,
        s::LEFT => EditKey::Left,
        s::A if ctrl => EditKey::SelectAll,
        s::C if ctrl => EditKey::Copy,
        s::X if ctrl => EditKey::Cut,
        s::V if ctrl => EditKey::Paste,
        _ => EditKey::Other,
    }
}

fn multi_key(code: u32, ctrl: bool) -> multiline::Key {
    use multiline::Key as K;
    use scancode as s;
    match code {
        s::BACKSPACE => K::Backspace,
        s::DELETE => K::Delete,
        s::HOME => K::Home,
        s::END => K::End,
        s::RIGHT => K::Right,
        s::LEFT => K::Left,
        s::UP => K::Up,
        s::DOWN => K::Down,
        s::RETURN | s::KP_ENTER => K::Enter,
        s::A if ctrl => K::SelectAll,
        s::C if ctrl => K::Copy,
        s::X if ctrl => K::Cut,
        s::V if ctrl => K::Paste,
        _ => K::Other,
    }
}

/// `KeyEvent.isSelection`: Enter, Space or the keypad's Enter.
fn is_selection(code: u32) -> bool {
    matches!(
        code,
        scancode::RETURN | scancode::SPACE | scancode::KP_ENTER
    )
}

/// UTF-16 units to a byte offset in `s`.
fn byte_at(s: &str, units: usize) -> usize {
    let mut n = 0;
    for (i, c) in s.char_indices() {
        if n >= units {
            return i;
        }
        n += c.len_utf16();
    }
    s.len()
}

/// `EditBox.scrollTo`: where the box shows its text from, with the caret at `caret`
/// (bytes), having shown it from `display`.
fn scroll_to(display: usize, value: &str, caret: usize, font: &Font, width: i32) -> usize {
    let mut d = display.min(value.len());
    while !value.is_char_boundary(d) {
        d -= 1;
    }
    let last = d + head_by_width(&value[d..], width, font).len();
    if caret == d {
        let back = crate::hud::text::tail_by_width(value, width, font)
            .chars()
            .count();
        for _ in 0..back {
            d = value[..d].char_indices().next_back().map_or(0, |(i, _)| i);
        }
    }
    if caret > last {
        let past = value[last..caret].chars().count();
        for _ in 0..past {
            d += value[d..].chars().next().map_or(0, char::len_utf8);
        }
    } else if caret <= d {
        d = caret;
    }
    d.min(value.len())
}

impl DialogScreen {
    pub fn new(kind: ScreenKind) -> DialogScreen {
        let mut inputs = Vec::new();
        if let ScreenKind::Dialog { dialog, .. } = &kind {
            for input in &dialog.common.inputs {
                inputs.push(match &input.control {
                    Control::Text {
                        width,
                        initial,
                        max_length,
                        multiline: None,
                        ..
                    } => {
                        let _ = width;
                        let mut edit = EditBox::new(*max_length as usize);
                        edit.set_value(initial);
                        InputState::Text {
                            edit,
                            display: 0,
                            focused_at: Instant::now(),
                        }
                    }
                    Control::Text {
                        width,
                        initial,
                        max_length,
                        multiline: Some(m),
                        ..
                    } => {
                        let lines = m.max_lines.map(|n| n as usize);
                        InputState::Multi {
                            field: MultiField::new(
                                width - 2 * PADDING,
                                *max_length as usize,
                                lines,
                            ),
                            initial: Some(initial.clone()),
                            scroll: 0.0,
                            focused_at: Instant::now(),
                        }
                    }
                    Control::Boolean { initial, .. } => InputState::Check(*initial),
                    Control::SingleOption { options, .. } => {
                        let index = options.iter().position(|o| o.initial).unwrap_or(0);
                        InputState::Cycle {
                            index,
                            message: d::literal(""),
                        }
                    }
                    Control::NumberRange { range, .. } => InputState::Slider {
                        value: f64::from(range.initial_slider()),
                        can_change: false,
                        dragging: false,
                        message: d::literal(""),
                    },
                });
            }
        }
        let mut s = DialogScreen {
            kind,
            inputs,
            memory: HudMemory::default(),
            laid: Laid::default(),
            focus: None,
            keyboard: false,
            scroll: 0.0,
            scrolling: false,
            dragging: false,
            pointer: (-1.0, -1.0),
            texts: Vec::new(),
            text_tip: None,
        };
        for i in 0..s.inputs.len() {
            s.update_message(i);
        }
        s
    }

    fn dialog(&self) -> Option<&Arc<Dialog>> {
        match &self.kind {
            ScreenKind::Dialog { dialog, .. } => Some(dialog),
            _ => None,
        }
    }

    /// A cycle button's or a slider's message after its value changed
    /// (`CycleButton.createLabelForValue`, `SliderImpl.computeMessage`).
    fn update_message(&mut self, i: usize) {
        let Some(dialog) = self.dialog().cloned() else {
            return;
        };
        let control = &dialog.common.inputs[i].control;
        match (&mut self.inputs[i], control) {
            (
                InputState::Cycle { index, message },
                Control::SingleOption {
                    options,
                    label,
                    label_visible,
                    ..
                },
            ) => {
                let o = &options[*index];
                let value = o.display.clone().unwrap_or_else(|| d::literal(&o.id));
                *message = if *label_visible {
                    translated(
                        "options.generic_value",
                        vec![(**label).clone(), (*value).clone()],
                    )
                } else {
                    value
                };
            }
            (
                InputState::Slider { value, message, .. },
                Control::NumberRange {
                    label,
                    label_format,
                    range,
                    ..
                },
            ) => {
                let text = d::number_text(range.scaled(*value as f32));
                *message = translated(label_format, vec![(**label).clone(), Tag::String(text)]);
            }
            _ => {}
        }
    }

    /// A translatable text made once.
    fn text(&mut self, key: &str) -> Text {
        if let Some((_, t)) = self.texts.iter().find(|(k, _)| k == key) {
            return t.clone();
        }
        let t = d::translatable(key);
        self.texts.push((key.to_owned(), t.clone()));
        t
    }

    /// The inputs' values, by key, in order (`DialogControlSet.valueGetters`).
    pub fn values(&self) -> Vec<(String, Value)> {
        let Some(dialog) = self.dialog() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (input, state) in dialog.common.inputs.iter().zip(&self.inputs) {
            let value = match (state, &input.control) {
                (InputState::Text { edit, .. }, _) => Value::Text(edit.value()),
                (InputState::Multi { field, .. }, _) => Value::Text(field.value().to_owned()),
                (
                    InputState::Check(on),
                    Control::Boolean {
                        on_true, on_false, ..
                    },
                ) => Value::Boolean {
                    on: *on,
                    text: if *on {
                        on_true.clone()
                    } else {
                        on_false.clone()
                    },
                },
                (InputState::Cycle { index, .. }, Control::SingleOption { options, .. }) => {
                    Value::Plain(options[*index].id.clone())
                }
                (InputState::Slider { value, .. }, Control::NumberRange { range, .. }) => {
                    let v = range.scaled(*value as f32);
                    Value::Number {
                        value: v,
                        text: d::number_text(v),
                    }
                }
                _ => continue,
            };
            out.push((input.key.clone(), value));
        }
        out
    }

    fn width_of(&mut self, text: &Text, font: &Font, lang: &dyn Lang) -> i32 {
        self.memory.lines(text, Wrap::Single, font, lang)[0].width
    }

    /// `FocusableTextWidget` of a text of `max` width, no background: its size.
    fn text_widget(&mut self, text: &Text, max: i32, font: &Font, lang: &dyn Lang) -> (i32, i32) {
        let lines = self
            .memory
            .lines(text, Wrap::Split(max - 2 * PADDING), font, lang);
        let widest = lines.iter().map(|l| l.width).max().unwrap_or(0);
        let n = self
            .memory
            .lines(text, Wrap::Split(widest), font, lang)
            .len() as i32;
        (max, 9 * n + 2 * PADDING)
    }

    /// Lays the screen out for a GUI of `size` (`init` and `repositionElements`), if it
    /// is not laid out for it already.
    pub fn layout(&mut self, size: [i32; 2], font: &Font, lang: &dyn Lang) {
        if self.laid.size == size && !self.laid.widgets.is_empty() {
            return;
        }
        let first = self.laid.widgets.is_empty();
        for input in &mut self.inputs {
            if let InputState::Multi { field, initial, .. } = input
                && let Some(text) = initial.take()
            {
                field.set_value(&text, font);
            }
        }
        self.laid = match self.kind.clone() {
            ScreenKind::Dialog { dialog, list, .. } => {
                self.lay_dialog(&dialog, &list, size, font, lang)
            }
            ScreenKind::Confirm {
                title,
                message,
                warning,
                buttons,
            } => self.lay_confirm(
                &title,
                &message,
                warning.as_ref(),
                &buttons,
                size,
                font,
                lang,
            ),
            ScreenKind::Waiting { .. } => self.lay_waiting(size, font, lang),
        };
        self.laid.size = size;
        self.refresh_scroll();
        // `setInitialFocus`: from the keyboard, the first in the tab order.
        if first && self.keyboard {
            self.focus = self.laid.tab.first().map(|&i| self.laid.widgets[i].part);
        }
    }

    fn lay_dialog(
        &mut self,
        dialog: &Dialog,
        list: &[d::Button],
        size: [i32; 2],
        font: &Font,
        lang: &dyn Lang,
    ) -> Laid {
        let mut widgets: Vec<Placed> = Vec::new();
        let mut leaf = |part: Part, w: i32, h: i32, body: bool| {
            widgets.push(Placed {
                part,
                x: 0,
                y: 0,
                w,
                h,
                body,
            });
            Node::Leaf {
                id: widgets.len() - 1,
                w,
                h,
            }
        };
        // The header: the title and the warning button, ten apart, centred.
        let title_w = self.width_of(&dialog.common.title, font, lang);
        let mut header = Grid::horizontal(10);
        header.push_column(leaf(Part::Title, title_w, 9, false), Cell::CENTRE);
        header.push_column(leaf(Part::Warning, 20, 20, false), Cell::CENTRE);
        // The body: its parts, the inputs, a list's buttons, ten apart, centred.
        let column = Cell::align(0.5, 0.0);
        let mut body = Grid::vertical(10);
        for (i, b) in dialog.common.body.iter().enumerate() {
            match b {
                Body::Message(m) => {
                    let (w, h) = self.text_widget(&m.contents, m.width, font, lang);
                    body.push_row(leaf(Part::Message(i), w, h, true), column);
                }
                Body::Item {
                    description: None,
                    width,
                    height,
                    ..
                } => body.push_row(leaf(Part::Item(i), *width, *height, true), column),
                Body::Item {
                    description: Some(m),
                    width,
                    height,
                    ..
                } => {
                    let mut row = Grid::horizontal(2);
                    let middle = Cell::align(0.0, 0.5);
                    row.push_column(leaf(Part::Item(i), *width, *height, true), middle);
                    let (w, h) = self.text_widget(&m.contents, m.width, font, lang);
                    row.push_column(leaf(Part::ItemText(i), w, h, true), middle);
                    body.push_row(Node::Grid(row), column);
                }
            }
        }
        for (i, input) in dialog.common.inputs.iter().enumerate() {
            let (w, h, label) = match &input.control {
                Control::Text {
                    width,
                    label,
                    label_visible,
                    multiline,
                    ..
                } => {
                    let h = multiline.map_or(BUTTON_HEIGHT, |m| m.box_height());
                    (*width, h, label_visible.then_some(label))
                }
                Control::Boolean { label, .. } => {
                    (BOX + 4 + self.width_of(label, font, lang), BOX, None)
                }
                Control::SingleOption { width, .. } | Control::NumberRange { width, .. } => {
                    (*width, BUTTON_HEIGHT, None)
                }
            };
            let control = leaf(Part::Input(i), w, h, true);
            match label {
                // `CommonLayouts.labeledElement`: the label over it, four apart.
                Some(label) => {
                    let label_w = self.width_of(label, font, lang);
                    let mut g = Grid::vertical(4);
                    g.push_row(leaf(Part::Label(i), label_w, 9, true), Cell::LEFT_TOP);
                    g.push_row(control, Cell::LEFT_TOP);
                    body.push_row(Node::Grid(g), column);
                }
                None => body.push_row(control, column),
            }
        }
        // `packControlsIntoColumns`.
        if matches!(
            dialog.kind,
            Kind::MultiAction { .. } | Kind::ServerLinks { .. } | Kind::DialogList { .. }
        ) {
            let columns = match &dialog.kind {
                Kind::MultiAction { columns, .. }
                | Kind::ServerLinks { columns, .. }
                | Kind::DialogList { columns, .. } => (*columns).max(1) as usize,
                _ => 1,
            };
            let centred = Cell::align(0.5, 0.0);
            let mut grid = Grid {
                row_spacing: 2,
                column_spacing: 2,
                ..Grid::default()
            };
            let full = list.len() / columns * columns;
            for (i, b) in list.iter().enumerate().take(full) {
                grid.add(
                    leaf(Part::List(i), b.width, BUTTON_HEIGHT, true),
                    i / columns,
                    i % columns,
                    1,
                    1,
                    centred,
                );
            }
            if full != list.len() {
                let mut last = Grid::horizontal(2);
                for (i, b) in list.iter().enumerate().skip(full) {
                    last.push_column(leaf(Part::List(i), b.width, BUTTON_HEIGHT, true), centred);
                }
                grid.add(Node::Grid(last), full / columns, 0, 1, columns, centred);
            }
            body.push_row(Node::Grid(grid), column);
        }
        // The footer: a simple dialog's buttons eight apart, or a list's exit button.
        let mut footer_height = HEADER;
        let mut footer = None;
        match &dialog.kind {
            Kind::Notice { .. } | Kind::Confirmation { .. } => {
                let mut row = Grid::horizontal(8);
                for (i, b) in dialog.main_actions().into_iter().enumerate() {
                    row.push_column(
                        leaf(Part::Footer(i), b.width, BUTTON_HEIGHT, false),
                        Cell::LEFT_TOP,
                    );
                }
                footer = Some(Node::Grid(row));
            }
            _ => match dialog.exit_action() {
                Some(b) => footer = Some(leaf(Part::Footer(0), b.width, BUTTON_HEIGHT, false)),
                None => footer_height = FOOTER_MARGIN,
            },
        }
        let mut places = vec![[0; 2]; widgets.len()];
        let mut header = Node::Grid(header);
        let mut contents = Node::Scroll(Box::new(Scroll {
            content: Node::Grid(body),
            max_height: size[1] - HEADER - footer_height,
            reserve: SCROLLBAR_SPACING + SCROLLBAR,
            x: 0,
            y: 0,
            h: 0,
        }));
        layout::header_and_footer(
            size,
            HEADER,
            footer_height,
            Some(&mut header),
            Some(&mut contents),
            footer.as_mut(),
            &mut places,
        );
        // `makeSureWarningButtonIsInBounds`.
        if let Some(i) = widgets.iter().position(|w| w.part == Part::Warning) {
            let [x, y] = places[i];
            if x < 0 || y < 0 || x > size[0] - 20 || y > size[1] - 20 {
                places[i] = [(size[0] - 40).max(0), 5.min(size[1])];
            }
        }
        for (w, p) in widgets.iter_mut().zip(&places) {
            (w.x, w.y) = (p[0], p[1]);
        }
        // Each body text's lines as `MultiLineTextWidget.visitLines` lays them out,
        // centred (`setCentered`: `TextAlignment.CENTER` about the widget's middle), from
        // the padding down (`FocusableTextWidget.getTextY`).
        let mut texts = Vec::new();
        for w in &widgets {
            let (Part::Message(i) | Part::ItemText(i)) = w.part else {
                continue;
            };
            let Some(message) = body_message(dialog, i) else {
                continue;
            };
            let wrap = Wrap::Active(w.w - 2 * PADDING);
            let lines = self.memory.lines(&message.contents, wrap, font, lang);
            let hits = ChatHits {
                lines: lines
                    .iter()
                    .enumerate()
                    .filter_map(|(n, line)| {
                        let at = (w.x + w.w / 2 - line.width / 2, w.y + PADDING + 9 * n as i32);
                        HitLine::of(line, font, ChatPose::IDENTITY, at, 1.0)
                    })
                    .collect(),
                tips: Vec::new(),
            };
            if !hits.lines.is_empty() {
                texts.push((w.part, hits));
            }
        }
        let scroll = contents.scroll().map(|s| {
            (
                [s.x, s.y, s.content.width() + 2 * s.reserve, s.h],
                s.content.height(),
            )
        });
        let mut order = Vec::new();
        header.leaves(&mut order);
        contents.leaves(&mut order);
        if let Some(f) = &footer {
            f.leaves(&mut order);
        }
        // (The warning button's tab order group, -10, puts it first: where the header's
        // place in the order has it already.)
        order.retain(|&i| widgets[i].part.focusable());
        Laid {
            size,
            widgets,
            scroll,
            tab: order,
            texts,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn lay_confirm(
        &mut self,
        title: &Text,
        message: &Text,
        warning: Option<&Text>,
        buttons: &[(Text, i32)],
        size: [i32; 2],
        font: &Font,
        lang: &dyn Lang,
    ) -> Laid {
        let mut widgets: Vec<Placed> = Vec::new();
        let mut leaf = |part: Part, w: i32, h: i32| {
            widgets.push(Placed {
                part,
                x: 0,
                y: 0,
                w,
                h,
                body: false,
            });
            Node::Leaf {
                id: widgets.len() - 1,
                w,
                h,
            }
        };
        let centred = Cell::align(0.5, 0.0);
        let mut column = Grid::vertical(8);
        let title_w = self.width_of(title, font, lang);
        column.push_row(leaf(Part::Title, title_w, 9), centred);
        // `MultiLineTextWidget`: as wide as `width - 50`, 15 lines at most.
        let lines = self
            .memory
            .lines(message, Wrap::Split(size[0] - 50), font, lang);
        let n = lines.len().min(15) as i32;
        let widest = lines.iter().take(15).map(|l| l.width).max().unwrap_or(0);
        column.push_row(leaf(Part::ConfirmText, widest, 9 * n), centred);
        if let Some(w) = warning {
            let width = self.width_of(w, font, lang);
            column.push_row(leaf(Part::ConfirmWarning, width, 9), centred);
        }
        let mut row = Grid::horizontal(4);
        for (i, (_, width)) in buttons.iter().enumerate() {
            row.push_column(
                leaf(Part::Footer(i), *width, BUTTON_HEIGHT),
                Cell::LEFT_TOP.pad_top(16),
            );
        }
        column.push_row(Node::Grid(row), centred);
        let mut places = vec![[0; 2]; widgets.len()];
        let mut node = Node::Grid(column);
        node.arrange(&mut places);
        // `FrameLayout.centerInRectangle`.
        let x = layout::align_in(0, size[0], node.width(), 0.5);
        let y = layout::align_in(0, size[1], node.height(), 0.5);
        node.set_x(x, &mut places);
        node.set_y(y, &mut places);
        for (w, p) in widgets.iter_mut().zip(&places) {
            (w.x, w.y) = (p[0], p[1]);
        }
        let mut tab = Vec::new();
        node.leaves(&mut tab);
        tab.retain(|&i| widgets[i].part.focusable());
        Laid {
            size,
            widgets,
            scroll: None,
            tab,
            texts: Vec::new(),
        }
    }

    fn lay_waiting(&mut self, size: [i32; 2], font: &Font, lang: &dyn Lang) -> Laid {
        let title = self.text("gui.waitingForResponse.title");
        let title_w = self.width_of(&title, font, lang);
        let mut widgets = vec![
            Placed {
                part: Part::Title,
                x: 0,
                y: 0,
                w: title_w,
                h: 9,
                body: false,
            },
            Placed {
                part: Part::Footer(0),
                x: 0,
                y: 0,
                w: 200,
                h: BUTTON_HEIGHT,
                body: false,
            },
        ];
        let mut places = vec![[0; 2]; 2];
        let mut header = Node::Leaf {
            id: 0,
            w: title_w,
            h: 9,
        };
        let mut button = Node::Leaf {
            id: 1,
            w: 200,
            h: BUTTON_HEIGHT,
        };
        layout::header_and_footer(
            size,
            HEADER,
            0,
            Some(&mut header),
            Some(&mut button),
            None,
            &mut places,
        );
        for (w, p) in widgets.iter_mut().zip(&places) {
            (w.x, w.y) = (p[0], p[1]);
        }
        Laid {
            size,
            widgets,
            scroll: None,
            tab: vec![1],
            texts: Vec::new(),
        }
    }

    /// The body's scroll, kept within what the content allows (`refreshScrollAmount`).
    fn refresh_scroll(&mut self) {
        let max = self.max_scroll();
        self.scroll = self.scroll.clamp(0.0, f64::from(max));
    }

    fn max_scroll(&self) -> i32 {
        self.laid
            .scroll
            .map_or(0, |(r, content)| (content - r[3]).max(0))
    }

    /// Where a widget is now (a body widget moved by the scroll).
    fn rect(&self, w: &Placed) -> [i32; 4] {
        let dy = if w.body { self.scroll as i32 } else { 0 };
        [w.x, w.y - dy, w.w, w.h]
    }

    fn find(&self, part: Part) -> Option<&Placed> {
        self.laid.widgets.iter().find(|w| w.part == part)
    }

    /// What the body text `part` has under the pointer, for `what`
    /// (`ActiveTextCollector.ClickableStyleFinder` at `(int) x, (int) y`, or the hover
    /// scan): its lines were placed with the body not scrolled, so the pointer is moved
    /// down by the scroll instead.
    fn text_at(&self, part: Part, what: ChatFind) -> Option<&Active> {
        let w = self.find(part)?;
        let hits = &self.laid.texts.iter().find(|(p, _)| *p == part)?.1;
        let dy = if w.body { self.scroll as i32 } else { 0 };
        let (x, y) = self.pointer;
        hits.find((x as i32, y as i32 + dy), what)
    }

    /// The first click event of a body text's message (`FocusableTextWidget.keyPressed`'s
    /// `getMessage().visit`), as its lines hold it: a click event only on empty text, or
    /// on the space a line was broken at, is not found.
    fn first_click(&self, part: Part) -> Option<ClickEvent> {
        let hits = &self.laid.texts.iter().find(|(p, _)| *p == part)?.1;
        hits.lines.iter().find_map(|l| {
            l.chars
                .iter()
                .find_map(|(_, s)| l.actives.get(s.active? as usize)?.click.clone())
        })
    }

    /// A body text's click event run as the dialog's action
    /// (`DialogBodyHandlers.runActionOnParent`: `runAction(Optional.of(event))`, then
    /// the dialog's after action).
    fn run_text(&self, event: ClickEvent) -> Option<Outcome> {
        let ScreenKind::Dialog { dialog, .. } = &self.kind else {
            return None;
        };
        Some(Outcome::Run(Some(event), dialog.common.after_action))
    }

    /// What the body text under the pointer does when it has a hover event, while its
    /// widget is hovered (`AbstractStringWidget.extractWidgetRenderState`: the hover scan
    /// only then).
    pub fn text_hover(&self) -> Option<&Active> {
        self.laid.texts.iter().find_map(|(part, _)| {
            let w = self.find(*part)?;
            if !self.hovered(w) {
                return None;
            }
            self.text_at(*part, ChatFind::Hover)
        })
    }

    /// What the body text under the pointer shows over it this frame
    /// (`componentHoverEffect`), made by the owner from [`Self::text_hover`] (an item's
    /// tooltip needs the session). A widget's own tooltip comes first
    /// (`setTooltipForNextFrame` keeps it: the text's is asked for last).
    pub fn set_text_tooltip(&mut self, tip: Option<ChatTooltip>) {
        self.text_tip = tip;
    }

    /// The waiting screen's Back: seconds since it opened, at most five (each second of
    /// the countdown, `ticks / 20`).
    fn waiting_seconds(&self) -> Option<u32> {
        match &self.kind {
            ScreenKind::Waiting { since } => {
                Some((since.elapsed().as_millis() / 1000).min(5) as u32)
            }
            _ => None,
        }
    }

    /// Whether a widget can be pressed.
    fn active(&self, part: Part) -> bool {
        match (part, self.waiting_seconds()) {
            (Part::Footer(0), Some(s)) => s >= 5,
            _ => true,
        }
    }

    /// Whether it is drawn at all (the waiting screen's button shows after a second).
    fn visible(&self, part: Part) -> bool {
        match (part, self.waiting_seconds()) {
            (Part::Footer(0), Some(s)) => s >= 1,
            _ => true,
        }
    }

    /// `isHovered`: under the pointer, and in the body's scissor if it is in the body.
    fn hovered(&self, w: &Placed) -> bool {
        let (x, y) = self.pointer;
        let in_scissor = !w.body || self.laid.scroll.is_some_and(|(r, _)| inside(r, x, y));
        inside(self.rect(w), x, y) && in_scissor && self.visible(w.part)
    }

    /// Escape closes it (`shouldCloseOnEsc`).
    pub fn closes_on_escape(&self) -> bool {
        match &self.kind {
            ScreenKind::Dialog { dialog, .. } => dialog.common.can_close_with_escape,
            ScreenKind::Confirm { .. } => true,
            ScreenKind::Waiting { .. } => self.active(Part::Footer(0)),
        }
    }

    /// The widget focused, and how (`setFocused`: a slider takes the arrows when the
    /// mouse or Tab focused it).
    fn set_focus(&mut self, part: Option<Part>, by_tab_or_mouse: bool) {
        if self.focus == part {
            return;
        }
        if let Some(Part::Input(i)) = self.focus
            && let Some(InputState::Slider { can_change, .. }) = self.inputs.get_mut(i)
        {
            *can_change = false;
        }
        self.focus = part;
        if let Some(Part::Input(i)) = part {
            match self.inputs.get_mut(i) {
                Some(InputState::Slider { can_change, .. }) if by_tab_or_mouse => {
                    *can_change = true
                }
                Some(
                    InputState::Text { focused_at, .. } | InputState::Multi { focused_at, .. },
                ) => {
                    *focused_at = Instant::now();
                }
                _ => {}
            }
        }
        // `ScrollableLayout.Container.setFocused`: from the keyboard, the body scrolls to it.
        if self.keyboard
            && let Some(w) = part.and_then(|p| self.find(p)).filter(|w| w.body).copied()
            && let Some((area, _)) = self.laid.scroll
        {
            let r = self.rect(&w);
            let top = r[1] - area[1];
            let bottom = (r[1] + r[3]) - (area[1] + area[3]);
            if top < 0 {
                self.scroll += f64::from(top) - SCROLL_RATE;
            } else if bottom > 0 {
                self.scroll += f64::from(bottom) + SCROLL_RATE;
            }
            self.refresh_scroll();
        }
    }

    /// What a dialog's button runs (`DialogControlSet.createActionButton`).
    fn run(&self, part: Part) -> Option<Outcome> {
        let ScreenKind::Dialog { dialog, list, .. } = &self.kind else {
            return None;
        };
        let button = match part {
            Part::List(i) => list.get(i)?,
            Part::Footer(i) => match &dialog.kind {
                Kind::Notice { .. } | Kind::Confirmation { .. } => *dialog.main_actions().get(i)?,
                _ => dialog.exit_action()?,
            },
            _ => return None,
        };
        let event = button
            .action
            .as_ref()
            .map(|a| a.click_event(&self.values()));
        Some(Outcome::Run(event, dialog.common.after_action))
    }

    /// A press of a button-like widget (`onPress`), by mouse or key.
    fn press(&mut self, part: Part, shift: bool, out: &mut Vec<Outcome>) {
        match part {
            Part::Warning => {
                out.push(Outcome::Click);
                out.push(Outcome::Warning);
            }
            Part::Footer(i) | Part::List(i) => {
                out.push(Outcome::Click);
                match &self.kind {
                    ScreenKind::Dialog { .. } => out.extend(self.run(part)),
                    ScreenKind::Confirm { .. } => out.push(Outcome::Pressed(i)),
                    ScreenKind::Waiting { .. } => out.push(Outcome::Back),
                }
            }
            Part::Input(i) => match &mut self.inputs[i] {
                InputState::Check(on) => {
                    out.push(Outcome::Click);
                    *on = !*on;
                }
                InputState::Cycle { index, .. } => {
                    out.push(Outcome::Click);
                    let n = match &self.kind {
                        ScreenKind::Dialog { dialog, .. } => match &dialog.common.inputs[i].control
                        {
                            Control::SingleOption { options, .. } => options.len(),
                            _ => 1,
                        },
                        _ => 1,
                    };
                    let step = if shift { n - 1 } else { 1 };
                    *index = (*index + step) % n;
                    self.update_message(i);
                }
                _ => {}
            },
            Part::Item(_) => out.push(Outcome::Click),
            _ => {}
        }
    }

    /// The slider's value from where the pointer is (`setValueFromMouse`).
    fn slide(&mut self, i: usize, x: f64) {
        let Some(w) = self.find(Part::Input(i)).copied() else {
            return;
        };
        if let Some(InputState::Slider { value, .. }) = self.inputs.get_mut(i) {
            *value = ((x - f64::from(w.x + 4)) / f64::from(w.w - 8)).clamp(0.0, 1.0);
        }
        self.update_message(i);
    }

    /// A text box's caret to the pointer (`EditBox.onClick`; `seekCursorScreen`).
    fn seek(&mut self, i: usize, x: f64, y: f64, select: bool, font: &Font) {
        let Some(w) = self.find(Part::Input(i)).copied() else {
            return;
        };
        let r = self.rect(&w);
        match &mut self.inputs[i] {
            InputState::Text { edit, display, .. } => {
                let value = edit.value();
                let shown = head_by_width(&value[(*display).min(value.len())..], w.w - 8, font);
                let at = (x.floor() as i32) - (r[0] + 4);
                let upto = head_by_width(shown, at, font);
                let units = value[..*display].encode_utf16().count() + upto.encode_utf16().count();
                edit.move_cursor_to(units, select);
            }
            InputState::Multi { field, scroll, .. } => {
                let mx = x - f64::from(r[0] + PADDING);
                let my = y - f64::from(r[1] + PADDING) + *scroll;
                field.seek(mx, my, select, font);
            }
            _ => {}
        }
    }

    /// Handles what the player did; what the screen asks for comes back.
    pub fn event(&mut self, e: UiEvent, font: &Font) -> Vec<Outcome> {
        let mut out = Vec::new();
        match e {
            UiEvent::Press {
                x,
                y,
                button,
                shift,
            } => {
                self.keyboard = false;
                self.pointer = (x, y);
                if button != 1 {
                    return out;
                }
                // `updateScrolling`: on the body's scroll bar.
                if let Some((r, _)) = self.laid.scroll
                    && self.max_scroll() > 0
                {
                    let bar = f64::from(r[0] + r[2] - SCROLLBAR);
                    self.scrolling = x >= bar
                        && x <= bar + f64::from(SCROLLBAR)
                        && y >= f64::from(r[1])
                        && y < f64::from(r[1] + r[3]);
                }
                // The screen's children in their order: the body's, the footer's, then
                // the warning button, added last.
                let mut order: Vec<usize> = self.laid.tab.clone();
                if let Some(at) = order
                    .iter()
                    .position(|&i| self.laid.widgets[i].part == Part::Warning)
                {
                    let w = order.remove(at);
                    order.push(w);
                }
                let hit = order.into_iter().map(|i| self.laid.widgets[i]).find(|w| {
                    self.active(w.part) && self.visible(w.part) && inside(self.rect(w), x, y)
                });
                if let Some(w) = hit {
                    self.set_focus(Some(w.part), true);
                    self.dragging = true;
                    match w.part {
                        // `AbstractStringWidget.onClick`: the style clicked runs its event
                        // (no sound: `FocusableTextWidget.playDownSound`).
                        Part::Message(_) | Part::ItemText(_) => {
                            let event = self
                                .text_at(w.part, ChatFind::Click { insertions: false })
                                .and_then(|a| a.click.clone());
                            out.extend(event.and_then(|e| self.run_text(e)));
                        }
                        Part::Input(i) => match self.inputs[i] {
                            InputState::Slider { .. } => {
                                if let InputState::Slider { dragging, .. } = &mut self.inputs[i] {
                                    *dragging = true;
                                }
                                self.slide(i, x);
                            }
                            InputState::Text { .. } | InputState::Multi { .. } => {
                                self.seek(i, x, y, shift, font)
                            }
                            _ => self.press(w.part, shift, &mut out),
                        },
                        part => self.press(part, shift, &mut out),
                    }
                } else if self.scrolling {
                    self.dragging = true;
                }
            }
            UiEvent::Moved { x, y } => {
                let (_, py) = self.pointer;
                self.pointer = (x, y);
                if !self.dragging {
                    return out;
                }
                if self.scrolling
                    && let Some((r, content)) = self.laid.scroll
                {
                    // `AbstractScrollArea.mouseDragged`.
                    let max = self.max_scroll();
                    if y < f64::from(r[1]) {
                        self.scroll = 0.0;
                    } else if y > f64::from(r[1] + r[3]) {
                        self.scroll = f64::from(max);
                    } else {
                        let bar = scroller_height(r[3], content);
                        let scale = (f64::from(max.max(1)) / f64::from(r[3] - bar)).max(1.0);
                        self.scroll += (y - py) * scale;
                    }
                    self.refresh_scroll();
                }
                if let Some(Part::Input(i)) = self.focus {
                    match self.inputs[i] {
                        InputState::Slider { .. } => self.slide(i, x),
                        InputState::Text { .. } | InputState::Multi { .. } => {
                            self.seek(i, x, y, true, font)
                        }
                        _ => {}
                    }
                }
            }
            UiEvent::Release { x, y, button } => {
                self.pointer = (x, y);
                if button != 1 {
                    return out;
                }
                self.scrolling = false;
                if std::mem::take(&mut self.dragging)
                    && let Some(Part::Input(i)) = self.focus
                    && let InputState::Slider { dragging, .. } = &mut self.inputs[i]
                    && std::mem::take(dragging)
                {
                    // (`onRelease` plays the slider's click.)
                    out.push(Outcome::Click);
                }
            }
            UiEvent::Scroll { x, y, amount } => {
                self.pointer = (x, y);
                if let Some((r, _)) = self.laid.scroll
                    && inside(r, x, y)
                {
                    self.scroll -= amount * SCROLL_RATE;
                    self.refresh_scroll();
                }
            }
            UiEvent::Char(c) => {
                if let Some(Part::Input(i)) = self.focus {
                    match &mut self.inputs[i] {
                        InputState::Text { edit, .. } => {
                            edit.insert_text(&c.to_string());
                        }
                        InputState::Multi { field, .. } => field.insert(&c.to_string(), font),
                        _ => {}
                    }
                }
            }
            UiEvent::Key(k) => self.key(k, font, &mut out),
        }
        out
    }

    fn key(&mut self, k: UiKey, font: &Font, out: &mut Vec<Outcome>) {
        self.keyboard = true;
        let code = k.scancode;
        if code == scancode::ESCAPE {
            match &self.kind {
                ScreenKind::Dialog { dialog, .. } if dialog.common.can_close_with_escape => {
                    let event = dialog.on_cancel().map(|a| a.click_event(&self.values()));
                    out.push(Outcome::Close(event));
                }
                ScreenKind::Confirm { .. } => out.push(Outcome::Escape),
                ScreenKind::Waiting { .. } if self.active(Part::Footer(0)) => {
                    out.push(Outcome::Back)
                }
                _ => {}
            }
            return;
        }
        let clipboard = k.clipboard.as_deref().unwrap_or("");
        let mut taken = false;
        if let Some(part) = self.focus {
            match part {
                Part::Input(i) => match &mut self.inputs[i] {
                    InputState::Text { edit, .. } => {
                        let key = edit_key(code, k.ctrl);
                        if matches!(key, EditKey::Copy | EditKey::Cut) {
                            out.push(Outcome::Copy(edit.highlighted()));
                        }
                        taken = edit.key(key, k.shift, k.ctrl, clipboard).0;
                    }
                    InputState::Multi { field, .. } => {
                        let (t, copied) =
                            field.key(multi_key(code, k.ctrl), k.shift, k.ctrl, clipboard, font);
                        taken = t;
                        out.extend(copied.map(Outcome::Copy));
                    }
                    InputState::Slider {
                        value, can_change, ..
                    } => {
                        if is_selection(code) {
                            *can_change = !*can_change;
                            taken = true;
                        } else if *can_change && matches!(code, scancode::LEFT | scancode::RIGHT) {
                            let w = self
                                .laid
                                .widgets
                                .iter()
                                .find(|w| w.part == part)
                                .map_or(9, |w| w.w);
                            let dir = if code == scancode::LEFT { -1.0 } else { 1.0 };
                            *value = (*value + dir / f64::from(w - 8)).clamp(0.0, 1.0);
                            self.update_message(i);
                            taken = true;
                        }
                    }
                    _ => {
                        if is_selection(code) {
                            self.press(part, k.shift, out);
                            taken = true;
                        }
                    }
                },
                Part::Warning | Part::Footer(_) | Part::List(_)
                    if is_selection(code) && self.active(part) =>
                {
                    self.press(part, k.shift, out);
                    taken = true;
                }
                // `FocusableTextWidget.keyPressed`: the message's first click event runs;
                // without one the key goes on.
                Part::Message(_) | Part::ItemText(_) if is_selection(code) => {
                    if let Some(event) = self.first_click(part) {
                        out.extend(self.run_text(event));
                        taken = true;
                    }
                }
                _ => {}
            }
        }
        if taken {
            return;
        }
        match code {
            scancode::TAB => self.tab(!k.shift),
            scancode::LEFT | scancode::RIGHT | scancode::UP | scancode::DOWN => self.arrow(code),
            _ => {}
        }
    }

    /// Tab and Shift+Tab: the next or previous widget, round to the first or last.
    fn tab(&mut self, forward: bool) {
        let tab: Vec<Part> = self
            .laid
            .tab
            .iter()
            .map(|&i| self.laid.widgets[i].part)
            .filter(|&p| self.active(p) && self.visible(p))
            .collect();
        if tab.is_empty() {
            return;
        }
        let at = self.focus.and_then(|f| tab.iter().position(|&p| p == f));
        let next = match (at, forward) {
            (None, true) => 0,
            (None, false) => tab.len() - 1,
            (Some(i), true) => (i + 1) % tab.len(),
            (Some(i), false) => (i + tab.len() - 1) % tab.len(),
        };
        self.set_focus(Some(tab[next]), true);
    }

    /// The arrow keys: the nearest widget that way (`ArrowNavigation`, by distance).
    fn arrow(&mut self, code: u32) {
        let Some(from) = self.focus.and_then(|f| self.find(f)).copied() else {
            self.tab(true);
            return;
        };
        let a = self.rect(&from);
        let centre = |r: [i32; 4]| (r[0] * 2 + r[2], r[1] * 2 + r[3]);
        let (ax, ay) = centre(a);
        let best = self
            .laid
            .tab
            .iter()
            .map(|&i| self.laid.widgets[i])
            .filter(|w| w.part != from.part && self.active(w.part) && self.visible(w.part))
            .filter_map(|w| {
                let r = self.rect(&w);
                let (bx, by) = centre(r);
                let ahead = match code {
                    scancode::RIGHT => r[0] >= a[0] + a[2],
                    scancode::LEFT => r[0] + r[2] <= a[0],
                    scancode::DOWN => r[1] >= a[1] + a[3],
                    _ => r[1] + r[3] <= a[1],
                };
                ahead.then(|| ((bx - ax).pow(2) + (by - ay).pow(2), w.part))
            })
            .min_by_key(|(d, _)| *d);
        if let Some((_, part)) = best {
            self.set_focus(Some(part), false);
        }
    }

    /// Every widget's name and place now (for tests).
    #[cfg(test)]
    pub(super) fn debug_rects(&self) -> Vec<(String, [i32; 4])> {
        self.laid
            .widgets
            .iter()
            .map(|w| (format!("{:?}", w.part), self.rect(w)))
            .collect()
    }

    #[cfg(test)]
    pub(super) fn debug_focus(&self) -> String {
        self.focus.map_or_else(String::new, |p| format!("{p:?}"))
    }

    /// What the first body text has at `(x, y)` for `what`.
    #[cfg(test)]
    pub(super) fn debug_text_at(&mut self, at: (f64, f64), what: ChatFind) -> Option<&Active> {
        self.pointer = at;
        let part = self.laid.texts.first()?.0;
        self.text_at(part, what)
    }

    #[cfg(test)]
    pub(super) fn debug_scroll(&self) -> Option<[i32; 4]> {
        self.laid.scroll.map(|s| s.0)
    }

    /// Takes in where the pointer is (between events).
    pub fn pointer(&mut self, x: f64, y: f64) {
        self.pointer = (x, y);
    }

    /// Draws the screen into `layers` for this frame (`extractRenderStateWithTooltipAndSubtitles`).
    pub fn draw(&mut self, layers: &mut DialogLayers, cx: &DrawContext<'_>) {
        layers.begin();
        layers.size = self.laid.size;
        layers.shown = true;
        // `Screen.extractBackground`: no screen of a dialog is in-game UI, so each blurs
        // what is under it (`extractBlurredBackground`), then lays the menu background
        // over it.
        layers.blur = cx.blur;
        self.memory.begin();
        let mut memory = std::mem::take(&mut self.memory);
        let mut p = Painter {
            layers,
            sprites: cx.sprites,
            font: cx.font,
            lang: cx.lang,
            memory: &mut memory,
            millis: cx.millis,
            container_preview: cx.container_preview,
        };
        let [w, h] = self.laid.size;
        p.layers.layer(None);
        // `extractMenuBackground`: the in-world background, 32 units a tile.
        if let Some(t) = cx.background {
            let tile = SpriteInfo {
                uv: [0.0, 0.0, 1.0, 1.0],
                width: 32,
                height: 32,
                scaling: ruthenium_assets::meta::GuiScaling::Tile {
                    width: 32,
                    height: 32,
                },
            };
            p.layers.current().under.blit(&tile, t, 0, 0, w, h, WHITE);
        }
        let widgets = self.laid.widgets.clone();
        // The header and the confirmation's widgets, then the body in its scissor, then
        // the footer; the warning button last (`addRenderableWidget` after the rest).
        for wd in widgets
            .iter()
            .filter(|w| !w.body && w.part != Part::Warning && !matches!(w.part, Part::Footer(_)))
        {
            self.draw_widget(wd, &mut p);
        }
        if let Some((area, content)) = self.laid.scroll {
            let clip = [area[0], area[1], area[0] + area[2], area[1] + area[3]];
            p.layers.layer(Some(clip));
            for wd in widgets.iter().filter(|w| w.body) {
                self.draw_widget(wd, &mut p);
            }
            p.layers.layer(None);
            let max = self.max_scroll();
            if max > 0 {
                // `extractScrollbar`.
                let x = area[0] + area[2] - SCROLLBAR;
                let bar = scroller_height(area[3], content);
                let y = area[1].max((self.scroll as i32) * (area[3] - bar) / max + area[1]);
                p.sprite(
                    &cx.sprites.dialog.scroller_background,
                    x,
                    area[1],
                    SCROLLBAR,
                    area[3],
                );
                p.sprite(&cx.sprites.dialog.scroller, x, y, SCROLLBAR, bar);
            }
        }
        for wd in widgets
            .iter()
            .filter(|w| matches!(w.part, Part::Footer(_)) || w.part == Part::Warning)
        {
            self.draw_widget(wd, &mut p);
        }
        // The tooltip, over everything (`extractDeferredElements`).
        p.layers.layer(None);
        self.draw_tooltip(&mut p);
        self.memory = memory;
    }

    fn draw_widget(&mut self, wd: &Placed, p: &mut Painter<'_, '_>) {
        if !self.visible(wd.part) {
            return;
        }
        let r = self.rect(wd);
        let [x, y, w, h] = r;
        let focused = self.focus == Some(wd.part);
        let hovered = self.hovered(wd);
        let s = &p.sprites.dialog;
        match wd.part {
            Part::Title => {
                let title = match &self.kind {
                    ScreenKind::Dialog { dialog, .. } => dialog.common.title.clone(),
                    ScreenKind::Confirm { title, .. } => title.clone(),
                    ScreenKind::Waiting { .. } => self.text("gui.waitingForResponse.title"),
                };
                let line = p.line(&title);
                p.text(&line, x, y + (h - 9) / 2, WHITE);
            }
            Part::Warning => {
                let sprite = pick(&s.warning, true, hovered || focused).to_owned();
                p.sprite(&sprite, x, y, w, h);
            }
            Part::Message(i) | Part::ItemText(i) => {
                let Some(dialog) = self.dialog().cloned() else {
                    return;
                };
                let message = match &dialog.common.body[i] {
                    Body::Message(m) => m,
                    Body::Item {
                        description: Some(m),
                        ..
                    } => m,
                    _ => return,
                };
                if focused {
                    p.outline(x, y, w, h, WHITE);
                }
                let lines = p.memory.lines(
                    &message.contents,
                    Wrap::Active(w - 2 * PADDING),
                    p.font,
                    p.lang,
                );
                let mid = x + w / 2;
                for (n, line) in lines.iter().enumerate() {
                    p.text(
                        line,
                        mid - line.width / 2,
                        y + PADDING + 9 * n as i32,
                        WHITE,
                    );
                }
            }
            Part::Item(i) => {
                let ScreenKind::Dialog { dialog, items, .. } = &self.kind else {
                    return;
                };
                let n = dialog.common.body[..i]
                    .iter()
                    .filter(|b| matches!(b, Body::Item { .. }))
                    .count();
                let (
                    Some(item),
                    Body::Item {
                        show_decorations, ..
                    },
                ) = (items.get(n), &dialog.common.body[i])
                else {
                    return;
                };
                let fits = p
                    .layers
                    .current_clip()
                    .is_none_or(|c| x >= c[0] && y >= c[1] && x + 16 <= c[2] && y + 16 <= c[3]);
                if fits && !item.stack.is_empty() {
                    let slot = p.layers.stacks.len();
                    p.layers.stacks.push(item.stack.clone());
                    p.layers.current().items.push(crate::hud::HudItem {
                        slot,
                        x,
                        y,
                        squeeze: None,
                        z: 0.0,
                    });
                }
                if *show_decorations {
                    let stack = item.stack.clone();
                    p.layers
                        .current()
                        .decorations(p.font, &stack, x, y, None, 0.0);
                }
                if focused {
                    p.outline(x, y, w, h, WHITE);
                }
            }
            Part::Label(i) => {
                let Some(Control::Text { label, .. }) =
                    self.dialog().map(|d| d.common.inputs[i].control.clone())
                else {
                    return;
                };
                let line = p.line(&label);
                p.text(&line, x, y, WHITE);
            }
            Part::Input(i) => self.draw_input(i, r, focused, hovered, p),
            Part::List(_) | Part::Footer(_) => {
                let label = self.label_of(wd.part);
                let active = self.active(wd.part);
                let sprite = pick(&s.button, active, hovered || focused).to_owned();
                p.sprite(&sprite, x, y, w, h);
                let colour = if active { WHITE } else { GREY };
                if let Some(label) = label {
                    p.scrolling(&label, x + 2, x + w - 2, y, y + h, colour);
                }
            }
            Part::ConfirmText => {
                let ScreenKind::Confirm { message, .. } = &self.kind else {
                    return;
                };
                let width = self.laid.size[0] - 50;
                let lines = p.memory.lines(message, Wrap::Split(width), p.font, p.lang);
                let mid = x + w / 2;
                for (n, line) in lines.iter().take(15).enumerate() {
                    p.text(line, mid - line.width / 2, y + 9 * n as i32, WHITE);
                }
            }
            Part::ConfirmWarning => {
                let ScreenKind::Confirm {
                    warning: Some(warning),
                    ..
                } = &self.kind
                else {
                    return;
                };
                let line = p.line(warning);
                p.text(&line, x, y, LINK_WARNING);
            }
        }
    }

    /// A button's label (a waiting screen's counts down).
    fn label_of(&mut self, part: Part) -> Option<Text> {
        match (&self.kind, part) {
            (ScreenKind::Dialog { list, .. }, Part::List(i)) => {
                list.get(i).map(|b| b.label.clone())
            }
            (ScreenKind::Dialog { dialog, .. }, Part::Footer(i)) => match &dialog.kind {
                Kind::Notice { .. } | Kind::Confirmation { .. } => {
                    dialog.main_actions().get(i).map(|b| b.label.clone())
                }
                _ => dialog.exit_action().map(|b| b.label.clone()),
            },
            (ScreenKind::Confirm { buttons, .. }, Part::Footer(i)) => {
                buttons.get(i).map(|b| b.0.clone())
            }
            (ScreenKind::Waiting { .. }, Part::Footer(_)) => {
                let s = self.waiting_seconds().unwrap_or(0);
                Some(if s >= 5 {
                    self.text("gui.back")
                } else {
                    let key = format!("gui.waitingForResponse.button.inactive:{}", 5 - s);
                    if let Some((_, t)) = self.texts.iter().find(|(k, _)| *k == key) {
                        t.clone()
                    } else {
                        let t = translated(
                            "gui.waitingForResponse.button.inactive",
                            vec![Tag::String((5 - s).to_string())],
                        );
                        self.texts.push((key, t.clone()));
                        t
                    }
                })
            }
            _ => None,
        }
    }

    fn tooltip_of(&mut self, part: Part) -> Option<Tooltip> {
        match (&self.kind, part) {
            (_, Part::Warning) => Some(Tooltip::Text(self.text("menu.custom_screen_info.tooltip"))),
            (ScreenKind::Dialog { list, .. }, Part::List(i)) => {
                list.get(i)?.tooltip.clone().map(Tooltip::Text)
            }
            (ScreenKind::Dialog { dialog, .. }, Part::Footer(i)) => {
                let b = match &dialog.kind {
                    Kind::Notice { .. } | Kind::Confirmation { .. } => {
                        *dialog.main_actions().get(i)?
                    }
                    _ => dialog.exit_action()?,
                };
                b.tooltip.clone().map(Tooltip::Text)
            }
            (ScreenKind::Dialog { dialog, items, .. }, Part::Item(i)) => {
                let Body::Item {
                    show_tooltip: true, ..
                } = &dialog.common.body[i]
                else {
                    return None;
                };
                let n = dialog.common.body[..i]
                    .iter()
                    .filter(|b| matches!(b, Body::Item { .. }))
                    .count();
                items.get(n)?.tooltip.clone().map(Tooltip::Item)
            }
            _ => None,
        }
    }

    fn draw_tooltip(&mut self, p: &mut Painter<'_, '_>) {
        let widgets = self.laid.widgets.clone();
        let hovered = widgets.iter().rev().find(|w| self.hovered(w)).copied();
        let focused = self
            .focus
            .and_then(|f| widgets.iter().find(|w| w.part == f))
            .copied()
            .filter(|_| self.keyboard);
        let shown = hovered.map(|w| (w, true)).or(focused.map(|w| (w, false)));
        // (Item tooltips show only while hovered.)
        let widget_tip = shown.and_then(|(w, by_mouse)| {
            let tip = self
                .tooltip_of(w.part)
                .filter(|t| by_mouse || !matches!(t, Tooltip::Item(_)))?;
            Some((tip, w, by_mouse))
        });
        // `extractDeferredElements`: the body text's hover event, if no widget's tooltip
        // was asked for before it.
        let text_tip = match (&widget_tip, &self.text_tip) {
            (None, Some(t)) => Some(t.clone()),
            _ => None,
        };
        let [sw, sh] = self.laid.size;
        let (mx, my) = (self.pointer.0.floor() as i32, self.pointer.1.floor() as i32);
        // An item's with a picture (a bundle's, Container Preview's slots), as a container
        // screen draws it (`setTooltipForNextFrame` of the stack).
        if let (Some((Tooltip::Item(t), ..)), _) | (None, Some(ChatTooltip::Item(t))) =
            (&widget_tip, &text_tip)
        {
            let (layout, stacks) = p.layers.current_and_stacks();
            let at = ((mx, my), (sw, sh));
            let (sprites, font, lang) = (p.sprites, p.font, p.lang);
            let preview = p.container_preview;
            if layout.tooltip_with_picture(sprites, font, lang, p.memory, stacks, t, preview, at) {
                return;
            }
        }
        // (`extraSpaceAfterFirstLine`: an item's tooltip has two more units under its name.)
        let (lines, style, extra) = match (&widget_tip, &text_tip) {
            (Some((Tooltip::Text(t), ..)), _) => (
                p.memory
                    .lines(t, Wrap::Split(TOOLTIP_WIDTH), p.font, p.lang)
                    .to_vec(),
                None,
                false,
            ),
            (Some((Tooltip::Item(t), ..)), _) | (None, Some(ChatTooltip::Item(t))) => (
                t.lines
                    .iter()
                    .map(|l| p.memory.lines(l, Wrap::Single, p.font, p.lang)[0].clone())
                    .collect(),
                t.style.clone(),
                true,
            ),
            // `componentHoverEffect`: `show_text` broken into lines half the screen wide,
            // 200 at least; `show_entity`'s lines as they are.
            (None, Some(ChatTooltip::Text(t))) => (
                p.memory
                    .lines(t, Wrap::Split((sw / 2).max(200)), p.font, p.lang)
                    .to_vec(),
                None,
                false,
            ),
            (None, Some(ChatTooltip::Tag(t))) => (
                p.memory.lines(t, Wrap::Split(210), p.font, p.lang).to_vec(),
                None,
                false,
            ),
            (None, Some(ChatTooltip::Lines(l))) => (
                l.iter()
                    .map(|l| p.memory.lines(l, Wrap::Single, p.font, p.lang)[0].clone())
                    .collect(),
                None,
                false,
            ),
            (None, None) => return,
        };
        if lines.is_empty() {
            return;
        }
        // `GuiGraphicsExtractor.tooltip`: ten units a line, two less with one line or
        // without the extra space.
        let tw = lines.iter().map(|l| l.width).max().unwrap_or(0);
        let th = 10 * lines.len() as i32 - if extra && lines.len() != 1 { 0 } else { 2 };
        let (x, y) = match widget_tip {
            Some((Tooltip::Text(_), w, true)) => {
                menu_tooltip(self.rect(&w), sw, sh, mx, my, tw, th)
            }
            // `BelowOrAboveWidgetTooltipPositioner`.
            Some((Tooltip::Text(_), w, false)) => {
                let r = self.rect(&w);
                let mut x = r[0] + 3;
                let mut y = r[1] + r[3] + 3 + 1;
                if y + th + 3 > sh {
                    y = r[1] - th - 3 - 1;
                }
                if x + tw > sw {
                    x = (r[0] + r[2] - tw - 3).max(4);
                }
                (x, y)
            }
            // `DefaultTooltipPositioner`: an item's, and the text's hover event.
            _ => {
                let (mut x, mut y) = (mx + 12, my - 12);
                if x + tw > sw {
                    x = (x - 24 - tw).max(4);
                }
                if y + th + 3 > sh {
                    y = sh - (th + 3);
                }
                (x, y)
            }
        };
        p.layers
            .current()
            .tooltip_box(p.sprites, style.as_deref(), x, y, tw, th);
        for (i, line) in lines.iter().enumerate() {
            let ly = 10 * i as i32 + if extra && i > 0 { 2 } else { 0 };
            p.text(line, x, y + ly, WHITE);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_input(
        &mut self,
        i: usize,
        r: [i32; 4],
        focused: bool,
        hovered: bool,
        p: &mut Painter<'_, '_>,
    ) {
        let [x, y, w, h] = r;
        let s = p.sprites.dialog.clone();
        let blink = |at: &Instant| (at.elapsed().as_millis() / BLINK_MS).is_multiple_of(2);
        let Some(dialog) = self.dialog().cloned() else {
            return;
        };
        let control = &dialog.common.inputs[i].control;
        match &mut self.inputs[i] {
            InputState::Text {
                edit,
                display,
                focused_at,
            } => {
                p.sprite(&s.text_field[usize::from(focused)], x, y, w, h);
                let max = match control {
                    Control::Text { max_length, .. } => *max_length as usize,
                    _ => 32,
                };
                let value = edit.value();
                let (cursor_units, anchor_units) = edit.cursor();
                let caret = byte_at(&value, cursor_units);
                let inner = w - 8;
                *display = scroll_to(*display, &value, caret, p.font, inner);
                let (tx, ty) = (x + 4, y + (h - 8) / 2);
                let shown = head_by_width(&value[*display..], inner, p.font);
                let shown_end = *display + shown.len();
                let on_screen = (*display..=shown_end).contains(&caret);
                let mut draw_x = tx;
                if !shown.is_empty() {
                    let half = if on_screen {
                        &value[*display..caret]
                    } else {
                        shown
                    };
                    if !half.is_empty() {
                        p.plain(half, draw_x, ty, EDIT_TEXT);
                    }
                    draw_x += text_width(p.font, half) + 1;
                }
                let units = value.encode_utf16().count();
                let insert = cursor_units < units || units >= max;
                let mut cursor_x = draw_x;
                if !on_screen {
                    cursor_x = if caret > *display { tx + w } else { tx };
                } else if insert {
                    cursor_x -= 1;
                    draw_x -= 1;
                }
                if !shown.is_empty() && on_screen && caret < shown_end {
                    p.plain(&value[caret..shown_end], draw_x, ty, EDIT_TEXT);
                }
                let anchor = byte_at(&value, anchor_units).clamp(*display, shown_end);
                if anchor != caret {
                    let hx = tx + text_width(p.font, &value[*display..anchor]);
                    let right = x + w;
                    let (x0, x1) = (cursor_x.min(right), (hx - 1).min(right));
                    p.fill(x0.min(x1), ty - 1, x0.max(x1), ty + 1 + 9, SELECTION);
                }
                if focused && blink(focused_at) && on_screen {
                    if insert {
                        p.fill(cursor_x, ty - 1, cursor_x + 1, ty + 9, EDIT_TEXT);
                    } else {
                        p.plain("_", cursor_x, ty, EDIT_TEXT);
                    }
                }
            }
            InputState::Multi {
                field,
                scroll,
                focused_at,
                ..
            } => {
                p.sprite(&s.text_field[usize::from(focused)], x, y, w, h);
                let lines = field.lines().to_vec();
                let content = 9 * lines.len() as i32 + 2 * PADDING;
                // `scrollToCursor`.
                let line_view = |n: usize| lines[n.min(lines.len() - 1)];
                let first = line_view((*scroll / 9.0) as usize);
                let at = field.line_at_cursor() as f64;
                if field.cursor() <= first.begin {
                    *scroll = at * 9.0;
                } else {
                    let last =
                        line_view((((*scroll + f64::from(h)) / 9.0) as usize).saturating_sub(1));
                    if field.cursor() > last.end {
                        *scroll = at * 9.0 - f64::from(h) + 9.0 + f64::from(2 * PADDING);
                    }
                }
                let max_scroll = (content - h).max(0);
                *scroll = scroll.clamp(0.0, f64::from(max_scroll));
                let value = field.value().to_owned();
                let old = p.layers.current_clip();
                p.layers
                    .layer(Some(intersect(old, [x + 1, y + 1, x + w - 1, y + h - 1])));
                let (left, mut top) = (x + PADDING, y + PADDING - *scroll as i32);
                let cursor = field.cursor();
                let insert = cursor < value.len();
                let show = focused && blink(focused_at);
                let (mut cx, mut cy) = (left, top);
                for l in &lines {
                    let text = &value[l.begin..l.end];
                    p.plain(text, left, top, EDIT_TEXT);
                    if insert
                        && cursor >= l.begin
                        && cursor <= l.end
                        && (cx, cy) == (left, y + PADDING - *scroll as i32)
                    {
                        cx = left + text_width(p.font, &value[l.begin..cursor]);
                        cy = top;
                        if show {
                            p.fill(cx, cy - 1, cx + 1, cy + 9, MULTI_CURSOR);
                        }
                    }
                    if !insert {
                        cx = left + text_width(p.font, text);
                        cy = top;
                    }
                    top += 9;
                }
                if show && !insert {
                    p.plain("_", cx, cy, MULTI_CURSOR);
                }
                if field.has_selection() {
                    let (a, b) = field.selected();
                    let mut top = y + PADDING - *scroll as i32;
                    for l in &lines {
                        if a > l.end {
                            top += 9;
                            continue;
                        }
                        if l.begin > b {
                            break;
                        }
                        let from = text_width(p.font, &value[l.begin..a.max(l.begin)]);
                        let to = if b > l.end {
                            w - PADDING
                        } else {
                            text_width(p.font, &value[l.begin..b])
                        };
                        p.fill(left + from, top, left + to, top + 9, SELECTION);
                        top += 9;
                    }
                }
                p.layers.layer(old);
                if max_scroll > 0 {
                    let bar = scroller_height(h, content);
                    let by = y.max((*scroll as i32) * (h - bar) / max_scroll + y);
                    p.sprite(&s.scroller_background, x + w, y, SCROLLBAR, h);
                    p.sprite(&s.scroller, x + w, by, SCROLLBAR, bar);
                }
                // `extractDecorations`: how much of the limit the text takes, under it.
                if let Control::Text { max_length, .. } = control {
                    let count = format!("{}/{}", value.encode_utf16().count(), max_length);
                    let cw = text_width(p.font, &count);
                    p.plain(&count, x + w - cw, y + h + 4, GREY);
                }
            }
            InputState::Check(on) => {
                let sprite = &s.checkbox[usize::from(*on) * 2 + usize::from(focused)];
                p.sprite(sprite, x, y, BOX, BOX);
                if let Control::Boolean { label, .. } = control {
                    let line = p.line(label);
                    p.text(&line, x + BOX + 4, y + BOX / 2 - 9 / 2, WHITE);
                }
            }
            InputState::Cycle { message, .. } => {
                p.sprite(pick(&s.button, true, hovered || focused), x, y, w, h);
                let message = message.clone();
                p.scrolling(&message, x + 2, x + w - 2, y, y + h, WHITE);
            }
            InputState::Slider {
                value,
                can_change,
                message,
                ..
            } => {
                p.sprite(&s.slider[usize::from(focused && !*can_change)], x, y, w, h);
                let hx = x + (*value * f64::from(w - 8)) as i32;
                p.sprite(&s.handle[usize::from(hovered || *can_change)], hx, y, 8, h);
                let message = message.clone();
                p.scrolling(&message, x + 2, x + w - 2, y, y + h, WHITE);
            }
        }
    }
}

/// A tooltip: a text wrapped to 170 units, or an item's lines.
#[derive(Debug, Clone)]
enum Tooltip {
    Text(Text),
    Item(Arc<ItemTooltip>),
}

/// `MenuTooltipPositioner` over the widget `r`.
fn menu_tooltip(r: [i32; 4], sw: i32, sh: i32, mx: i32, my: i32, tw: i32, th: i32) -> (i32, i32) {
    let offset = |mouse: i32, widget: i32, height: i32| {
        let distance = (mouse - widget).abs().min(height);
        let t = distance as f32 / height.max(1) as f32;
        layout::java_round((height - 3) as f32 + t * (5.0 - (height - 3) as f32))
    };
    let mut x = mx + 12;
    if x + tw > sw - 5 {
        x = (mx - 12 - tw).max(9);
    }
    let mut y = my + 3;
    let padded = th + 3 + 3;
    let lowest = r[1] + r[3] + 3 + offset(0, 0, r[3]);
    if lowest + padded <= sh - 5 {
        y += offset(y, r[1], r[3]);
    } else {
        y -= padded + offset(y, r[1] + r[3], r[3]);
    }
    (x, y)
}

/// `AbstractScrollArea.scrollerHeight`.
fn scroller_height(height: i32, content: i32) -> i32 {
    let h = (height * height) as f32 / content.max(1) as f32;
    (h as i32).clamp(SCROLLER_MIN, (height - 8).max(SCROLLER_MIN))
}

/// What drawing a screen needs.
#[allow(missing_debug_implementations)]
pub struct DrawContext<'a> {
    pub sprites: &'a HudSprites,
    pub font: &'a Font,
    pub lang: &'a dyn Lang,
    /// A clock in milliseconds (`Util.getMillis`): long labels scroll by it.
    pub millis: i64,
    /// The in-world menu background's texture, once it is there.
    pub background: Option<u32>,
    /// Menu Background Blur (`menuBackgroundBlurriness`): how far the world under the
    /// screen is blurred (`Screen.extractBlurredBackground`), none below 1.
    pub blur: u32,
    /// Ruthenium's Container Preview, while it is on: an item's tooltip shows a
    /// container's slots, as in a container screen.
    pub container_preview: Option<crate::hud::ContainerPreviewStyle>,
}

struct Painter<'a, 'b> {
    layers: &'a mut DialogLayers,
    sprites: &'b HudSprites,
    font: &'b Font,
    lang: &'b dyn Lang,
    memory: &'a mut HudMemory,
    millis: i64,
    container_preview: Option<crate::hud::ContainerPreviewStyle>,
}

impl Painter<'_, '_> {
    fn sprite(&mut self, s: &SpriteInfo, x: i32, y: i32, w: i32, h: i32) {
        let t = self.sprites.texture;
        self.layers.current().over.blit(s, t, x, y, w, h, WHITE);
    }

    fn line(&mut self, t: &Text) -> Arc<TextLine> {
        self.memory.lines(t, Wrap::Single, self.font, self.lang)[0].clone()
    }

    fn text(&mut self, line: &Arc<TextLine>, x: i32, y: i32, colour: u32) {
        self.layers
            .current()
            .styled(line, [0, 0], 1, x, y, colour, true);
    }

    fn plain(&mut self, s: &str, x: i32, y: i32, colour: u32) {
        if !s.is_empty() {
            self.layers
                .current()
                .text(format_args!("{s}"), x, y, colour, true);
        }
    }

    fn fill(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, colour: u32) {
        self.layers.current().over.fill(x0, y0, x1, y1, colour);
    }

    /// `GuiGraphicsExtractor.outline`.
    fn outline(&mut self, x: i32, y: i32, w: i32, h: i32, colour: u32) {
        self.fill(x, y, x + w, y + 1, colour);
        self.fill(x, y + h - 1, x + w, y + h, colour);
        self.fill(x, y + 1, x + 1, y + h - 1, colour);
        self.fill(x + w - 1, y + 1, x + w, y + h - 1, colour);
    }

    /// `ActiveTextCollector.defaultScrollingHelper`: centred if it fits, else scrolling
    /// to and fro in its room.
    #[allow(clippy::too_many_arguments)]
    fn scrolling(
        &mut self,
        text: &Text,
        left: i32,
        right: i32,
        top: i32,
        bottom: i32,
        colour: u32,
    ) {
        let line = self.line(text);
        let width = line.width;
        let text_top = (top + bottom - 9) / 2 + 1;
        let room = right - left;
        if width > room {
            let max = f64::from(width - room);
            let time = self.millis as f64 / 1000.0;
            let period = (max * 0.5).max(3.0);
            let alpha =
                (std::f64::consts::FRAC_PI_2 * (std::f64::consts::TAU * time / period).cos()).sin()
                    / 2.0
                    + 0.5;
            let pos = lerp(alpha, 0.0, max);
            let old = self.layers.current_clip();
            self.layers
                .layer(Some(intersect(old, [left, top, right, bottom])));
            self.text(&line, left - pos as i32, text_top, colour);
            self.layers.layer(old);
        } else {
            let centre = (left + right) / 2;
            let x = centre.max(left + width / 2).min(right - width / 2);
            self.text(&line, x - width / 2, text_top, colour);
        }
    }
}
