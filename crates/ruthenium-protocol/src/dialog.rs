//! Dialogs (26.3's `server/dialog`): what a server asks the player in a screen of its
//! own, read from the NBT the network carries them in (`Dialog.DIRECT_CODEC`, the
//! codec's NBT form: `ByteBufCodecs.fromCodecTrusted`), with the codecs' defaults and
//! the checks that make vanilla refuse one.
//!
//! - The packets' holder (`Dialog.STREAM_CODEC`, `ByteBufCodecs.holder`): a registry id
//!   plus one, or 0 and the dialog itself; configuration sends the dialog alone
//!   (`ClientboundShowDialogPacket.CONTEXT_FREE_STREAM_CODEC`).
//! - The dialog types (`DialogTypes`): notice, confirmation, multi_action,
//!   server_links and dialog_list, each with the common fields (`CommonDialogData`):
//!   title, external title, body, inputs, whether Escape closes it, whether it pauses,
//!   and what happens after an action.
//! - Bodies (`DialogBodyTypes`), inputs (`InputControlTypes`) and the buttons' actions
//!   (`ActionTypes`: every click event a server may send, and the two dynamic ones).
//! - What an action makes of the inputs' values: a command from a template
//!   (`ParsedTemplate`, `StringTemplate`) or a custom action's NBT (`CustomAll`).
//! - Server links (`ClientboundServerLinksPacket`) and the custom click action the
//!   client sends (`ServerboundCustomClickActionPacket`).
//!
//! Text components stay as the tags they came as (shared, so what is laid out of them
//! can be kept); holders of the `minecraft:dialog` registry stay as ids, looked up when
//! used.

use std::sync::Arc;

use crate::nbt::{Compound, Tag};
use crate::wire::{self, Reader, WireError};

/// A text component as its tag.
pub type Text = Arc<Tag>;

/// `PlainMessage.DEFAULT_WIDTH`, `CommonButtonData.DEFAULT_WIDTH`.
pub const MESSAGE_WIDTH: i32 = 200;
pub const BUTTON_WIDTH: i32 = 150;
/// The most a custom action's payload may take (`ServerboundCustomClickActionPacket`:
/// `lengthPrefixed(65536)` around an `NbtAccounter` of 32768 bytes and depth 16).
pub const MAX_PAYLOAD_BYTES: usize = 65536;
/// How many dialogs a dialog may nest (inline `show_dialog` actions, inline dialogs of a
/// list): deeper is refused, so a packet cannot exhaust the stack.
const MAX_NESTING: usize = 16;

/// A dialog that cannot be read, and why (vanilla's codec error).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogError(pub String);

impl std::fmt::Display for DialogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DialogError {}

type Res<T> = Result<T, DialogError>;

fn err<T>(s: impl Into<String>) -> Res<T> {
    Err(DialogError(s.into()))
}

/// `Dialog`: its common part and its type's.
#[derive(Debug, Clone, PartialEq)]
pub struct Dialog {
    pub common: Common,
    pub kind: Kind,
}

/// `CommonDialogData`.
#[derive(Debug, Clone, PartialEq)]
pub struct Common {
    pub title: Text,
    pub external_title: Option<Text>,
    pub can_close_with_escape: bool,
    pub pause: bool,
    pub after_action: AfterAction,
    pub body: Vec<Body>,
    pub inputs: Vec<Input>,
}

impl Common {
    /// `computeExternalTitle`: what a button that opens it says.
    pub fn external_title(&self) -> &Text {
        self.external_title.as_ref().unwrap_or(&self.title)
    }
}

/// `DialogAction`: what the screen does after one of its actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AfterAction {
    /// Back to the screen before it.
    #[default]
    Close,
    /// It stays.
    None,
    /// The waiting screen (`WaitingForResponseScreen`) until the server answers.
    WaitForResponse,
}

impl AfterAction {
    fn parse(s: &str) -> Option<AfterAction> {
        Some(match s {
            "close" => AfterAction::Close,
            "none" => AfterAction::None,
            "wait_for_response" => AfterAction::WaitForResponse,
            _ => return None,
        })
    }

    /// `willUnpause`.
    pub fn will_unpause(self) -> bool {
        matches!(self, AfterAction::Close | AfterAction::WaitForResponse)
    }
}

/// A part of the body (`DialogBody`).
#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    /// `PlainMessage`: text wrapped to `width`.
    Message(Message),
    /// `ItemBody`.
    Item {
        item: ItemTemplate,
        description: Option<Message>,
        show_decorations: bool,
        show_tooltip: bool,
        width: i32,
        height: i32,
    },
}

/// `PlainMessage`.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub contents: Text,
    pub width: i32,
}

/// `ItemStackTemplate`: an item, how many (1 to 99) and its component patch in the
/// codec's form (`DataComponentPatch.CODEC`).
#[derive(Debug, Clone, PartialEq)]
pub struct ItemTemplate {
    pub id: String,
    pub count: i32,
    pub components: Option<Arc<Compound>>,
}

/// `Input`: the key its value goes by, and the control.
#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    pub key: String,
    pub control: Control,
}

/// `InputControl`.
#[derive(Debug, Clone, PartialEq)]
pub enum Control {
    /// `TextInput`.
    Text {
        width: i32,
        label: Text,
        label_visible: bool,
        initial: String,
        /// In UTF-16 units, as `EditBox.setMaxLength` counts.
        max_length: i32,
        multiline: Option<Multiline>,
    },
    /// `BooleanInput`.
    Boolean {
        label: Text,
        initial: bool,
        on_true: String,
        on_false: String,
    },
    /// `SingleOptionInput`.
    SingleOption {
        width: i32,
        options: Vec<OptionEntry>,
        label: Text,
        label_visible: bool,
    },
    /// `NumberRangeInput`.
    NumberRange {
        width: i32,
        label: Text,
        label_format: String,
        range: Range,
    },
}

/// `TextInput.MultilineOptions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Multiline {
    pub max_lines: Option<i32>,
    pub height: Option<i32>,
}

impl Multiline {
    /// The box's height (`TextInputHandler`): as given, else room for the lines at most
    /// (four when not limited), nine units each and eight more, 512 at most.
    pub fn box_height(&self) -> i32 {
        self.height
            .unwrap_or_else(|| (9 * self.max_lines.unwrap_or(4) + 8).min(512))
    }
}

/// `SingleOptionInput.Entry`.
#[derive(Debug, Clone, PartialEq)]
pub struct OptionEntry {
    pub id: String,
    pub display: Option<Text>,
    pub initial: bool,
}

/// `NumberRangeInput.RangeInfo`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    pub start: f32,
    pub end: f32,
    pub initial: Option<f32>,
    pub step: Option<f32>,
}

/// `Mth.lerp` for floats.
fn lerp(t: f32, a: f32, b: f32) -> f32 {
    a + t * (b - a)
}

impl Range {
    /// `computeScaledValue`: the value at a slider position, on a step from the initial
    /// value if there are steps, one step back towards it where that leaves the range.
    pub fn scaled(&self, slider: f32) -> f32 {
        let value = lerp(slider, self.start, self.end);
        let Some(step) = self.step else {
            return value;
        };
        let initial = self.initial_scaled();
        let steps = ((value - initial) / step).round() as i32;
        let result = initial + steps as f32 * step;
        if !self.out_of_range(result) {
            return result;
        }
        let one_less = steps - steps.signum();
        initial + one_less as f32 * step
    }

    fn out_of_range(&self, value: f32) -> bool {
        let slider = self.slider_of(value);
        f64::from(slider) < 0.0 || f64::from(slider) > 1.0
    }

    fn initial_scaled(&self) -> f32 {
        self.initial.unwrap_or((self.start + self.end) / 2.0)
    }

    /// `initialSliderValue`.
    pub fn initial_slider(&self) -> f32 {
        self.slider_of(self.initial_scaled())
    }

    /// `scaledValueToSlider` (`Mth.inverseLerp`).
    fn slider_of(&self, value: f32) -> f32 {
        if self.start == self.end {
            0.5
        } else {
            (value - self.start) / (self.end - self.start)
        }
    }
}

/// `NumberRangeHandler.SliderImpl.valueToString`: a whole number without its point,
/// else Java's `Float.toString`.
pub fn number_text(v: f32) -> String {
    let whole = v as i32;
    if whole as f32 == v {
        whole.to_string()
    } else {
        java_float_string(v)
    }
}

/// `Float.toString`: the shortest digits that read back as the same float, in plain
/// notation from 10^-3 up to 10^7 and computerized scientific notation outside it.
pub fn java_float_string(v: f32) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0.0" } else { "0.0" }.into();
    }
    let a = v.abs();
    if (1e-3..1e7).contains(&a) {
        let s = format!("{v}");
        if s.contains('.') { s } else { format!("{s}.0") }
    } else {
        // Rust's shortest exponent form, as Java writes it: "1.0E10", "1.5E-5".
        let s = format!("{v:e}");
        let (mantissa, exp) = s.split_once('e').unwrap_or((&s, "0"));
        let mantissa = if mantissa.contains('.') {
            mantissa.to_owned()
        } else {
            format!("{mantissa}.0")
        };
        format!("{mantissa}E{exp}")
    }
}

/// `ActionButton`: `CommonButtonData` and what it does.
#[derive(Debug, Clone, PartialEq)]
pub struct Button {
    pub label: Text,
    pub tooltip: Option<Text>,
    pub width: i32,
    pub action: Option<Action>,
}

/// `Action`.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// `StaticAction`: a click event as it is.
    Click(ClickEvent),
    /// `CommandTemplate` (`dynamic/run_command`).
    RunTemplate(Template),
    /// `CustomAll` (`dynamic/custom`): the inputs' values gathered into NBT.
    CustomAll {
        id: String,
        additions: Option<Compound>,
    },
}

/// A dialog named by its id in the `minecraft:dialog` registry, or given inline.
#[derive(Debug, Clone, PartialEq)]
pub enum DialogRef {
    Id(String),
    Inline(Arc<Dialog>),
}

/// A `HolderSet` of dialogs: a tag, or a list.
#[derive(Debug, Clone, PartialEq)]
pub enum DialogSet {
    Tag(String),
    List(Vec<DialogRef>),
}

/// `ClickEvent`, as a server may send it (`isAllowedFromServer`: not `open_file`).
#[derive(Debug, Clone, PartialEq)]
pub enum ClickEvent {
    OpenUrl(String),
    RunCommand(String),
    SuggestCommand(String),
    ChangePage(i32),
    CopyToClipboard(String),
    ShowDialog(DialogRef),
    Custom { id: String, payload: Option<Tag> },
}

/// The dialog types' own parts.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// `NoticeDialog`: one button in the footer.
    Notice { action: Button },
    /// `ConfirmationDialog`.
    Confirmation { yes: Button, no: Button },
    /// `MultiActionDialog`.
    MultiAction {
        actions: Vec<Button>,
        exit: Option<Button>,
        columns: i32,
    },
    /// `ServerLinksDialog`: a button for each of the server's links.
    ServerLinks {
        exit: Option<Button>,
        columns: i32,
        button_width: i32,
    },
    /// `DialogListDialog`: a button for each dialog of the set.
    DialogList {
        dialogs: DialogSet,
        exit: Option<Button>,
        columns: i32,
        button_width: i32,
    },
}

impl Dialog {
    /// `onCancel`: the action Escape runs (the notice's button's, the confirmation's
    /// "no", a list's exit button's).
    pub fn on_cancel(&self) -> Option<&Action> {
        match &self.kind {
            Kind::Notice { action } => action.action.as_ref(),
            Kind::Confirmation { no, .. } => no.action.as_ref(),
            Kind::MultiAction { exit, .. }
            | Kind::ServerLinks { exit, .. }
            | Kind::DialogList { exit, .. } => exit.as_ref()?.action.as_ref(),
        }
    }

    /// The footer's buttons of a simple dialog (`SimpleDialog.mainActions`).
    pub fn main_actions(&self) -> Vec<&Button> {
        match &self.kind {
            Kind::Notice { action } => vec![action],
            Kind::Confirmation { yes, no } => vec![yes, no],
            _ => Vec::new(),
        }
    }

    /// The exit button of a list dialog (`ButtonListDialog.exitAction`).
    pub fn exit_action(&self) -> Option<&Button> {
        match &self.kind {
            Kind::MultiAction { exit, .. }
            | Kind::ServerLinks { exit, .. }
            | Kind::DialogList { exit, .. } => exit.as_ref(),
            _ => None,
        }
    }

    /// Reads a dialog from its NBT (`Dialog.DIRECT_CODEC`).
    pub fn from_tag(tag: &Tag) -> Res<Dialog> {
        read_dialog(tag, 0)
    }
}

/// A translatable component's tag.
pub fn translatable(key: &str) -> Text {
    let mut c = Compound::new();
    c.put("translate", Tag::String(key.into()));
    Arc::new(Tag::Compound(c))
}

/// A literal component's tag.
pub fn literal(text: &str) -> Text {
    Arc::new(Tag::String(text.into()))
}

fn compound<'a>(tag: &'a Tag, what: &str) -> Res<&'a Compound> {
    tag.as_compound()
        .ok_or_else(|| DialogError(format!("{what}: not a map")))
}

/// A registry name (`Registry.byNameCodec`): an identifier, the namespace spelled out.
fn type_name(c: &Compound, field: &str) -> Res<String> {
    let s = c
        .string(field)
        .ok_or_else(|| DialogError(format!("No key {field}")))?;
    if !wire::valid_identifier(s) {
        return err(format!("Not a valid resource location: {s}"));
    }
    Ok(wire::full_identifier(s))
}

fn identifier(c: &Compound, field: &str) -> Res<String> {
    type_name(c, field)
}

/// `ComponentSerialization.CODEC`: a string, a list or a map.
fn text_of(tag: &Tag) -> Res<Text> {
    match tag {
        Tag::String(_) | Tag::List(_) | Tag::Compound(_) => Ok(Arc::new(tag.clone())),
        _ => err("Not a text component"),
    }
}

fn text(c: &Compound, field: &str) -> Res<Text> {
    text_of(
        c.get(field)
            .ok_or_else(|| DialogError(format!("No key {field}")))?,
    )
}

fn opt_text(c: &Compound, field: &str) -> Res<Option<Text>> {
    c.get(field).map(text_of).transpose()
}

/// `Codec.BOOL` from NBT: any number, true when not zero.
fn opt_bool(c: &Compound, field: &str, default: bool) -> Res<bool> {
    match c.get(field) {
        None => Ok(default),
        Some(_) => c
            .boolean(field)
            .ok_or_else(|| DialogError(format!("{field}: not a boolean"))),
    }
}

fn opt_int(c: &Compound, field: &str) -> Res<Option<i32>> {
    match c.get(field) {
        None => Ok(None),
        Some(_) => c
            .int(field)
            .map(Some)
            .ok_or_else(|| DialogError(format!("{field}: not a number"))),
    }
}

fn opt_float(c: &Compound, field: &str) -> Res<Option<f32>> {
    match c.get(field) {
        None => Ok(None),
        Some(_) => c
            .float(field)
            .map(Some)
            .ok_or_else(|| DialogError(format!("{field}: not a number"))),
    }
}

fn string(c: &Compound, field: &str) -> Res<String> {
    c.string(field)
        .map(str::to_owned)
        .ok_or_else(|| DialogError(format!("No key {field}")))
}

fn opt_string(c: &Compound, field: &str, default: &str) -> Res<String> {
    match c.get(field) {
        None => Ok(default.to_owned()),
        Some(Tag::String(s)) => Ok(s.clone()),
        Some(_) => err(format!("{field}: not a string")),
    }
}

/// `ExtraCodecs.intRange(min, max)` with a default.
fn int_in(c: &Compound, field: &str, default: i32, min: i32, max: i32) -> Res<i32> {
    let v = opt_int(c, field)?.unwrap_or(default);
    if (min..=max).contains(&v) {
        Ok(v)
    } else {
        err(format!("Value {v} outside of range [{min}:{max}]"))
    }
}

/// `Dialog.WIDTH_CODEC`: 1 to 1024.
fn width(c: &Compound, field: &str, default: i32) -> Res<i32> {
    int_in(c, field, default, 1, 1024)
}

/// `ExtraCodecs.POSITIVE_INT`.
fn positive(c: &Compound, field: &str, default: Option<i32>) -> Res<Option<i32>> {
    match opt_int(c, field)?.or(default) {
        Some(v) if v <= 0 => err(format!("Value must be positive: {v}")),
        v => Ok(v),
    }
}

/// A list field, where a single element stands for a list of one
/// (`ExtraCodecs.compactListCodec`) when `compact`.
fn list<'a>(c: &'a Compound, field: &str, compact: bool) -> Res<Option<Vec<&'a Tag>>> {
    match c.get(field) {
        None => Ok(None),
        Some(Tag::List(l)) => Ok(Some(l.iter().collect())),
        Some(t) if compact => Ok(Some(vec![t])),
        Some(_) => err(format!("{field}: not a list")),
    }
}

fn read_dialog(tag: &Tag, depth: usize) -> Res<Dialog> {
    if depth > MAX_NESTING {
        return err("Dialogs nested too deep");
    }
    let c = compound(tag, "dialog")?;
    let common = read_common(c, depth)?;
    let kind = match type_name(c, "type")?.as_str() {
        "minecraft:notice" => Kind::Notice {
            action: match c.get("action") {
                Some(t) => read_button(t, depth)?,
                // `NoticeDialog.DEFAULT_ACTION`.
                None => Button {
                    label: translatable("gui.ok"),
                    tooltip: None,
                    width: BUTTON_WIDTH,
                    action: None,
                },
            },
        },
        "minecraft:confirmation" => Kind::Confirmation {
            yes: read_button(c.get("yes").ok_or(DialogError("No key yes".into()))?, depth)?,
            no: read_button(c.get("no").ok_or(DialogError("No key no".into()))?, depth)?,
        },
        "minecraft:multi_action" => {
            let actions = list(c, "actions", false)?.ok_or(DialogError("No key actions".into()))?;
            if actions.is_empty() {
                return err("List must have contents");
            }
            Kind::MultiAction {
                actions: actions
                    .into_iter()
                    .map(|t| read_button(t, depth))
                    .collect::<Res<_>>()?,
                exit: read_exit(c, depth)?,
                columns: positive(c, "columns", Some(2))?.unwrap_or(2),
            }
        }
        "minecraft:server_links" => Kind::ServerLinks {
            exit: read_exit(c, depth)?,
            columns: positive(c, "columns", Some(2))?.unwrap_or(2),
            button_width: width(c, "button_width", BUTTON_WIDTH)?,
        },
        "minecraft:dialog_list" => Kind::DialogList {
            dialogs: read_set(
                c.get("dialogs")
                    .ok_or(DialogError("No key dialogs".into()))?,
                depth,
            )?,
            exit: read_exit(c, depth)?,
            columns: positive(c, "columns", Some(2))?.unwrap_or(2),
            button_width: width(c, "button_width", BUTTON_WIDTH)?,
        },
        other => return err(format!("Unknown dialog type: {other}")),
    };
    Ok(Dialog { common, kind })
}

fn read_exit(c: &Compound, depth: usize) -> Res<Option<Button>> {
    c.get("exit_action")
        .map(|t| read_button(t, depth))
        .transpose()
}

fn read_common(c: &Compound, depth: usize) -> Res<Common> {
    let after_action = match c.get("after_action") {
        None => AfterAction::Close,
        Some(Tag::String(s)) => AfterAction::parse(s)
            .ok_or_else(|| DialogError(format!("Unknown after_action: {s}")))?,
        Some(_) => return err("after_action: not a string"),
    };
    let pause = opt_bool(c, "pause", true)?;
    if pause && !after_action.will_unpause() {
        return err(
            "Dialogs that pause the game must use after_action values that unpause it after user action!",
        );
    }
    let body = list(c, "body", true)?
        .unwrap_or_default()
        .into_iter()
        .map(read_body)
        .collect::<Res<_>>()?;
    let inputs = list(c, "inputs", false)?
        .unwrap_or_default()
        .into_iter()
        .map(read_input)
        .collect::<Res<_>>()?;
    let _ = depth;
    Ok(Common {
        title: text(c, "title")?,
        external_title: opt_text(c, "external_title")?,
        can_close_with_escape: opt_bool(c, "can_close_with_escape", true)?,
        pause,
        after_action,
        body,
        inputs,
    })
}

/// `PlainMessage.MAP_CODEC`.
fn read_message_map(c: &Compound) -> Res<Message> {
    Ok(Message {
        contents: text(c, "contents")?,
        width: width(c, "width", MESSAGE_WIDTH)?,
    })
}

/// `PlainMessage.CODEC`: the map, else a component alone (of the default width).
fn read_message(tag: &Tag) -> Res<Message> {
    if let Some(c) = tag.as_compound()
        && let Ok(m) = read_message_map(c)
    {
        return Ok(m);
    }
    Ok(Message {
        contents: text_of(tag)?,
        width: MESSAGE_WIDTH,
    })
}

fn read_body(tag: &Tag) -> Res<Body> {
    let c = compound(tag, "body")?;
    match type_name(c, "type")?.as_str() {
        "minecraft:plain_message" => Ok(Body::Message(read_message_map(c)?)),
        "minecraft:item" => Ok(Body::Item {
            item: read_item(c.get("item").ok_or(DialogError("No key item".into()))?)?,
            description: c.get("description").map(read_message).transpose()?,
            show_decorations: opt_bool(c, "show_decorations", true)?,
            show_tooltip: opt_bool(c, "show_tooltip", true)?,
            width: int_in(c, "width", 16, 1, 256)?,
            height: int_in(c, "height", 16, 1, 256)?,
        }),
        other => err(format!("Unknown dialog body type: {other}")),
    }
}

/// `ItemStackTemplate.CODEC`: `{id, count, components}`, or the item's id alone.
fn read_item(tag: &Tag) -> Res<ItemTemplate> {
    match tag {
        Tag::String(s) => item_template(s.clone(), 1, None),
        Tag::Compound(c) => read_item_fields(c),
        _ => err("Not an item"),
    }
}

/// `ItemStackTemplate.MAP_CODEC`: `{id, count, components}` (a `show_item` hover
/// event's fields).
pub fn read_item_fields(c: &Compound) -> Res<ItemTemplate> {
    let count = int_in(c, "count", 1, 1, 99)?;
    let components = match c.get("components") {
        None => None,
        Some(Tag::Compound(p)) => Some(Arc::new(p.clone())),
        Some(_) => return err("components: not a map"),
    };
    item_template(string(c, "id")?, count, components)
}

fn item_template(id: String, count: i32, components: Option<Arc<Compound>>) -> Res<ItemTemplate> {
    if !wire::valid_identifier(&id) {
        return err(format!("Not a valid resource location: {id}"));
    }
    let id = wire::full_identifier(&id);
    if id == "minecraft:air" {
        return err("Item must be non-empty");
    }
    Ok(ItemTemplate {
        id,
        count,
        components,
    })
}

/// `StringTemplate.isValidVariableName`: letters, digits and underscores (Java's
/// `Character.isLetterOrDigit`).
pub fn valid_variable_name(s: &str) -> bool {
    s.chars().all(|c| c.is_alphanumeric() || c == '_')
}

fn read_input(tag: &Tag) -> Res<Input> {
    let c = compound(tag, "input")?;
    let key = string(c, "key")?;
    if !valid_variable_name(&key) {
        return err(format!("{key} is not a valid input name"));
    }
    let control = match type_name(c, "type")?.as_str() {
        "minecraft:text" => {
            let max_length = positive(c, "max_length", Some(32))?.unwrap_or(32);
            let initial = opt_string(c, "initial", "")?;
            if initial.encode_utf16().count() > max_length as usize {
                return err("Default text length exceeds allowed size");
            }
            let multiline = match c.get("multiline") {
                None => None,
                Some(t) => {
                    let m = compound(t, "multiline")?;
                    Some(Multiline {
                        max_lines: positive(m, "max_lines", None)?,
                        height: match opt_int(m, "height")? {
                            None => None,
                            Some(_) => Some(int_in(m, "height", 0, 1, 512)?),
                        },
                    })
                }
            };
            Control::Text {
                width: width(c, "width", MESSAGE_WIDTH)?,
                label: text(c, "label")?,
                label_visible: opt_bool(c, "label_visible", true)?,
                initial,
                max_length,
                multiline,
            }
        }
        "minecraft:boolean" => Control::Boolean {
            label: text(c, "label")?,
            initial: opt_bool(c, "initial", false)?,
            on_true: opt_string(c, "on_true", "true")?,
            on_false: opt_string(c, "on_false", "false")?,
        },
        "minecraft:single_option" => {
            let entries = list(c, "options", false)?.ok_or(DialogError("No key options".into()))?;
            if entries.is_empty() {
                return err("List must have contents");
            }
            let options = entries
                .into_iter()
                .map(|t| match t {
                    Tag::String(id) => Ok(OptionEntry {
                        id: id.clone(),
                        display: None,
                        initial: false,
                    }),
                    t => {
                        let e = compound(t, "option")?;
                        Ok(OptionEntry {
                            id: string(e, "id")?,
                            display: opt_text(e, "display")?,
                            initial: opt_bool(e, "initial", false)?,
                        })
                    }
                })
                .collect::<Res<Vec<_>>>()?;
            if options.iter().filter(|o| o.initial).count() > 1 {
                return err("Multiple initial values");
            }
            Control::SingleOption {
                width: width(c, "width", MESSAGE_WIDTH)?,
                options,
                label: text(c, "label")?,
                label_visible: opt_bool(c, "label_visible", true)?,
            }
        }
        "minecraft:number_range" => {
            let number =
                |f: &str| opt_float(c, f)?.ok_or_else(|| DialogError(format!("No key {f}")));
            let range = Range {
                start: number("start")?,
                end: number("end")?,
                initial: opt_float(c, "initial")?,
                step: match opt_float(c, "step")? {
                    Some(s) if s <= 0.0 => return err(format!("Value must be positive: {s}")),
                    s => s,
                },
            };
            if let Some(initial) = range.initial {
                let (initial, start, end) = (
                    f64::from(initial),
                    f64::from(range.start),
                    f64::from(range.end),
                );
                let (min, max) = (start.min(end), start.max(end));
                if initial < min || initial > max {
                    return err(format!(
                        "Initial value {initial} is outside of range [{min}, {max}]"
                    ));
                }
            }
            Control::NumberRange {
                width: width(c, "width", MESSAGE_WIDTH)?,
                label: text(c, "label")?,
                label_format: opt_string(c, "label_format", "options.generic_value")?,
                range,
            }
        }
        other => return err(format!("Unknown input type: {other}")),
    };
    Ok(Input { key, control })
}

fn read_button(tag: &Tag, depth: usize) -> Res<Button> {
    let c = compound(tag, "button")?;
    Ok(Button {
        label: text(c, "label")?,
        tooltip: opt_text(c, "tooltip")?,
        width: width(c, "width", BUTTON_WIDTH)?,
        action: c.get("action").map(|t| read_action(t, depth)).transpose()?,
    })
}

/// `ExtraCodecs.CHAT_STRING`: no section sign, no control characters, no delete.
fn chat_string(c: &Compound, field: &str) -> Res<String> {
    let s = string(c, field)?;
    match s
        .chars()
        .find(|&ch| ch == '\u{a7}' || ch < ' ' || ch == '\u{7f}')
    {
        Some(ch) => err(format!("Disallowed chat character: '{ch}'")),
        None => Ok(s),
    }
}

/// `Util.parseAndValidateUntrustedUri`: a URI whose scheme is http or https.
pub fn untrusted_uri(s: &str) -> Option<&str> {
    let (scheme, rest) = s.split_once(':')?;
    let scheme_ok = scheme
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    // (`java.net.URI` refuses spaces and other characters it does not quote.)
    let chars_ok = !rest.is_empty()
        && !s.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, '"' | '<' | '>' | '\\' | '^' | '\x60' | '{' | '|' | '}')
        });
    let allowed = matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https");
    (scheme_ok && chars_ok && allowed).then_some(s)
}

/// A click event's fields (`ClickEvent.Action.valueCodec`) under its action's name.
pub fn read_click_event(action: &str, c: &Compound, depth: usize) -> Res<ClickEvent> {
    Ok(match action {
        "minecraft:open_url" => {
            let url = string(c, "url")?;
            if untrusted_uri(&url).is_none() {
                return err(format!("Unsupported protocol in URI: {url}"));
            }
            ClickEvent::OpenUrl(url)
        }
        "minecraft:run_command" => ClickEvent::RunCommand(chat_string(c, "command")?),
        "minecraft:suggest_command" => ClickEvent::SuggestCommand(chat_string(c, "command")?),
        "minecraft:change_page" => ClickEvent::ChangePage(
            positive(c, "page", None)?.ok_or(DialogError("No key page".into()))?,
        ),
        "minecraft:copy_to_clipboard" => ClickEvent::CopyToClipboard(string(c, "value")?),
        "minecraft:show_dialog" => ClickEvent::ShowDialog(read_ref(
            c.get("dialog").ok_or(DialogError("No key dialog".into()))?,
            depth + 1,
        )?),
        "minecraft:custom" => ClickEvent::Custom {
            id: identifier(c, "id")?,
            payload: c.get("payload").cloned(),
        },
        other => return err(format!("Unknown action: {other}")),
    })
}

fn read_action(tag: &Tag, depth: usize) -> Res<Action> {
    let c = compound(tag, "action")?;
    let kind = type_name(c, "type")?;
    Ok(match kind.as_str() {
        "minecraft:dynamic/run_command" => {
            Action::RunTemplate(Template::parse(&string(c, "template")?)?)
        }
        "minecraft:dynamic/custom" => Action::CustomAll {
            id: identifier(c, "id")?,
            additions: match c.get("additions") {
                None => None,
                Some(Tag::Compound(a)) => Some(a.clone()),
                Some(_) => return err("additions: not a map"),
            },
        },
        _ => Action::Click(read_click_event(&kind, c, depth)?),
    })
}

/// `Dialog.CODEC` (a holder): an id, or the dialog itself.
fn read_ref(tag: &Tag, depth: usize) -> Res<DialogRef> {
    match tag {
        Tag::String(s) => {
            if !wire::valid_identifier(s) {
                return err(format!("Not a valid resource location: {s}"));
            }
            Ok(DialogRef::Id(wire::full_identifier(s)))
        }
        t => Ok(DialogRef::Inline(Arc::new(read_dialog(t, depth + 1)?))),
    }
}

/// `Dialog.LIST_CODEC` (a holder set): `#tag`, a list, or one holder.
fn read_set(tag: &Tag, depth: usize) -> Res<DialogSet> {
    match tag {
        Tag::String(s) if s.starts_with('#') => {
            let id = &s[1..];
            if !wire::valid_identifier(id) {
                return err(format!("Not a valid resource location: {id}"));
            }
            Ok(DialogSet::Tag(wire::full_identifier(id)))
        }
        Tag::List(l) => Ok(DialogSet::List(
            l.iter().map(|t| read_ref(t, depth)).collect::<Res<_>>()?,
        )),
        t => Ok(DialogSet::List(vec![read_ref(t, depth)?])),
    }
}

/// `StringTemplate`: text with `$(name)` variables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    pub raw: String,
    segments: Vec<String>,
    variables: Vec<String>,
}

impl Template {
    /// `StringTemplate.fromString`: `$(` starts a variable up to the next `)`; a template
    /// without variables is refused.
    pub fn parse(input: &str) -> Res<Template> {
        let fail = |why: String| DialogError(format!("Failed to parse template {input}: {why}"));
        let mut segments = Vec::new();
        let mut variables = Vec::new();
        let mut start = 0;
        let mut search = 0;
        while let Some(found) = input[search..].find('$') {
            let index = search + found;
            if input[index + 1..].starts_with('(') {
                segments.push(input[start..index].to_owned());
                let Some(close) = input[index + 1..].find(')') else {
                    return Err(fail("Unterminated macro variable".into()));
                };
                let end = index + 1 + close;
                let variable = &input[index + 2..end];
                if !valid_variable_name(variable) {
                    return Err(fail(format!("Invalid macro variable name '{variable}'")));
                }
                variables.push(variable.to_owned());
                start = end + 1;
                search = start;
            } else {
                search = index + 1;
            }
        }
        if start == 0 {
            return Err(fail("No variables in macro".into()));
        }
        if start != input.len() {
            segments.push(input[start..].to_owned());
        }
        Ok(Template {
            raw: input.to_owned(),
            segments,
            variables,
        })
    }

    /// `ParsedTemplate.instantiate`: each variable's value (none: empty) in its place.
    pub fn instantiate(&self, value: impl Fn(&str) -> Option<String>) -> String {
        let mut out = String::new();
        for (i, v) in self.variables.iter().enumerate() {
            out.push_str(&self.segments[i]);
            out.push_str(&value(v).unwrap_or_default());
        }
        if self.segments.len() > self.variables.len()
            && let Some(last) = self.segments.last()
        {
            out.push_str(last);
        }
        out
    }
}

/// `StringTag.escapeWithoutQuotes`: quotes and backslashes behind a backslash, and
/// control characters as SNBT escapes them (`SnbtGrammar.escapeControlCharacters`).
pub fn escape_without_quotes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' | '\'' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if c < ' ' => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// An input's value, as an action takes it (`Action.ValueGetter`).
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A text box's text: escaped in a template, a string tag in NBT.
    Text(String),
    /// A checkbox: its `on_true`/`on_false` in a template, a byte in NBT.
    Boolean { on: bool, text: String },
    /// A slider: its text in a template, a float in NBT.
    Number { value: f32, text: String },
    /// A cycle button's option id (`ValueGetter.of`): the same in both.
    Plain(String),
}

impl Value {
    /// `asTemplateSubstitution`.
    pub fn substitution(&self) -> String {
        match self {
            Value::Text(s) => escape_without_quotes(s),
            Value::Boolean { text, .. } | Value::Number { text, .. } => text.clone(),
            Value::Plain(s) => s.clone(),
        }
    }

    /// `asTag`.
    pub fn tag(&self) -> Tag {
        match self {
            Value::Text(s) | Value::Plain(s) => Tag::String(s.clone()),
            Value::Boolean { on, .. } => Tag::Byte(i8::from(*on)),
            Value::Number { value, .. } => Tag::Float(*value),
        }
    }
}

impl Action {
    /// `Action.createAction`: the click event the action makes of the inputs' values,
    /// by key in the order the inputs come.
    pub fn click_event(&self, values: &[(String, Value)]) -> ClickEvent {
        let get = |k: &str| {
            values
                .iter()
                .rev()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v)
        };
        match self {
            Action::Click(e) => e.clone(),
            Action::RunTemplate(t) => {
                ClickEvent::RunCommand(t.instantiate(|k| get(k).map(Value::substitution)))
            }
            Action::CustomAll { id, additions } => {
                let mut tag = additions.clone().unwrap_or_default();
                for (key, value) in values {
                    tag.put(key, value.tag());
                }
                ClickEvent::Custom {
                    id: id.clone(),
                    payload: Some(Tag::Compound(tag)),
                }
            }
        }
    }
}

/// `Commands.trimOptionalPrefix`: a command without its slash.
pub fn trim_slash(command: &str) -> &str {
    command.strip_prefix('/').unwrap_or(command)
}

/// What a show_dialog packet carries.
#[derive(Debug, Clone, PartialEq)]
pub enum Shown {
    /// The registry's entry of this network id.
    Registry(u32),
    Inline(Arc<Dialog>),
    /// A dialog that could not be read (vanilla fails the packet and disconnects;
    /// here it is logged and not shown).
    Unreadable(String),
}

/// `Dialog.STREAM_CODEC` (play): a holder.
pub fn read_holder(r: &mut Reader<'_>) -> Result<Shown, WireError> {
    let id = r.varint()?;
    if id == 0 {
        return read_inline(r);
    }
    Ok(Shown::Registry((id - 1) as u32))
}

/// `Dialog.CONTEXT_FREE_STREAM_CODEC` (configuration): the dialog's tag.
pub fn read_inline(r: &mut Reader<'_>) -> Result<Shown, WireError> {
    let tag = r.nbt()?.ok_or(WireError::Invalid("dialog"))?;
    Ok(match Dialog::from_tag(&tag) {
        Ok(d) => Shown::Inline(Arc::new(d)),
        Err(e) => Shown::Unreadable(e.0),
    })
}

/// `ServerLinks.KnownLinkType`, by id.
pub const KNOWN_LINKS: [&str; 10] = [
    "report_bug",
    "community_guidelines",
    "support",
    "status",
    "feedback",
    "community",
    "website",
    "forums",
    "news",
    "announcements",
];

/// One of the server's links (`ServerLinks.UntrustedEntry`).
#[derive(Debug, Clone, PartialEq)]
pub struct ServerLink {
    /// A known kind's id, or the link's own name.
    pub kind: LinkKind,
    pub link: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LinkKind {
    Known(u32),
    Named(Text),
}

impl ServerLink {
    /// `Entry.displayName`: a known kind's translation (`known_server_link.<name>`), else
    /// its own name.
    pub fn name(&self) -> Text {
        match &self.kind {
            LinkKind::Known(i) => translatable(&format!(
                "known_server_link.{}",
                KNOWN_LINKS[*i as usize % KNOWN_LINKS.len()]
            )),
            LinkKind::Named(t) => t.clone(),
        }
    }
}

/// `ServerLinks.UNTRUSTED_LINKS_STREAM_CODEC`: each entry is a known kind's id (an
/// unknown id is the first kind, `OutOfBoundsStrategy.ZERO`) or a component, and its link.
pub fn read_server_links(r: &mut Reader<'_>) -> Result<Vec<ServerLink>, WireError> {
    let n = r.count(usize::MAX)?;
    let mut out = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        let kind = if r.bool()? {
            let id = r.varint()?;
            LinkKind::Known(if (0..KNOWN_LINKS.len() as i32).contains(&id) {
                id as u32
            } else {
                0
            })
        } else {
            LinkKind::Named(Arc::new(
                r.nbt()?.ok_or(WireError::Invalid("server link name"))?,
            ))
        };
        let link = r.string(wire::MAX_STRING)?.to_owned();
        out.push(ServerLink { kind, link });
    }
    Ok(out)
}

/// `ClientCommonPacketListenerImpl.handleServerLinks`: the links whose address is a
/// valid http or https URI (the others are dropped with a warning).
pub fn trusted_links(links: Vec<ServerLink>) -> Vec<ServerLink> {
    links
        .into_iter()
        .filter(|l| {
            let ok = untrusted_uri(&l.link).is_some();
            if !ok {
                eprintln!("[dialog] an invalid server link was dropped: {:?}", l.link);
            }
            ok
        })
        .collect()
}

/// The body of `ServerboundCustomClickActionPacket`: the id, then the payload's NBT
/// (an end tag for none) behind its length. `None` if the payload is over the limit.
pub fn write_custom_click_action(out: &mut Vec<u8>, id: &str, payload: Option<&Tag>) -> Option<()> {
    wire::write_string(out, &wire::full_identifier(id));
    let mut nbt = Vec::new();
    match payload {
        Some(tag) => crate::nbt::write_network(&mut nbt, tag).ok()?,
        None => nbt.push(0),
    }
    if nbt.len() > MAX_PAYLOAD_BYTES {
        return None;
    }
    wire::write_varint(out, nbt.len() as i32);
    out.extend_from_slice(&nbt);
    Some(())
}

#[cfg(test)]
mod tests;
