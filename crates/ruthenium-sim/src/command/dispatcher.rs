//! Brigadier's `CommandDispatcher` over the server's command graph, as the client's
//! dispatcher runs it (`ClientPacketListener.commands`): `parse` (every way the
//! command may go, the first that read everything, else the first without errors),
//! the context tree it builds (`CommandContextBuilder`), the node before the caret
//! (`findSuggestionContext`), the suggestions there (`getCompletionSuggestions`)
//! and the usage text (`getSmartUsage`).
//!
//! Every node may be used unless the source denies restricted ones: the client's
//! suggestion provider is allowed restricted commands
//! (`ClientPacketListener.ALLOW_RESTRICTED_COMMANDS`), and the graph holds only what
//! the server lets the player use.

use ruthenium_protocol::commands::{CommandNode, CommandTree, NodeKind};

use super::arguments::{self, Listed};
use super::error::{self, CommandError};
use super::reader::Reader;
use super::source::Source;
use super::suggestion::{Builder, Suggestions};

/// `ParsedArgument` in a context: the argument node and the range it read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub name: String,
    pub node: usize,
    pub start: usize,
    pub end: usize,
    /// It is a `MessageArgument.Message`.
    pub message: bool,
}

/// `CommandContextBuilder`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context {
    /// The node it starts from (the root, or the node a redirect went to).
    pub root: usize,
    /// The arguments by name, in the order first read (a `LinkedHashMap`: one read
    /// again under the same name keeps its place).
    pub arguments: Vec<Parsed>,
    /// The nodes read, with their ranges.
    pub nodes: Vec<(usize, usize, usize)>,
    pub range: (usize, usize),
    /// The context a redirect went on in.
    pub child: Option<Box<Context>>,
    /// The last node read may end the command (`withCommand`).
    pub executable: bool,
}

impl Context {
    fn new(root: usize, start: usize) -> Context {
        Context {
            root,
            arguments: Vec::new(),
            nodes: Vec::new(),
            range: (start, start),
            child: None,
            executable: false,
        }
    }

    /// `withArgument`.
    fn with_argument(&mut self, parsed: Parsed) {
        match self.arguments.iter_mut().find(|a| a.name == parsed.name) {
            Some(a) => *a = parsed,
            None => self.arguments.push(parsed),
        }
    }

    /// `withNode`.
    fn with_node(&mut self, node: usize, start: usize, end: usize) {
        self.nodes.push((node, start, end));
        self.range = (self.range.0.min(start), self.range.1.max(end));
    }

    /// `getLastChild`.
    pub fn last_child(&self) -> &Context {
        let mut c = self;
        while let Some(child) = &c.child {
            c = child;
        }
        c
    }

    /// `findSuggestionContext`: the node whose children may go at `cursor`, and
    /// where what they would replace starts.
    pub fn suggestion_context(&self, cursor: usize) -> (&Context, usize, usize) {
        if self.range.1 < cursor {
            if let Some(child) = &self.child {
                return child.suggestion_context(cursor);
            }
            if let Some(&(node, _, end)) = self.nodes.last() {
                return (self, node, end + 1);
            }
            return (self, self.root, self.range.0);
        }
        let mut prev = self.root;
        for &(node, start, end) in &self.nodes {
            if start <= cursor && cursor <= end {
                return (self, prev, start);
            }
            prev = node;
        }
        (self, prev, self.range.0)
    }
}

/// A parse's context, where it stopped and its errors.
type Parse = (Context, usize, Vec<(usize, CommandError)>);

/// `ParseResults`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseResults {
    /// The whole input the reader read (with any slash before the command).
    pub input: Vec<char>,
    pub context: Context,
    /// Where the reader stopped.
    pub cursor: usize,
    /// The nodes that failed where it stopped, with why, in order.
    pub errors: Vec<(usize, CommandError)>,
}

impl ParseResults {
    /// `getReader().canRead()`: it did not read everything.
    pub fn unread(&self) -> bool {
        self.cursor < self.input.len()
    }

    /// `Commands.getParseException`.
    pub fn parse_exception(&self) -> Option<CommandError> {
        if !self.unread() {
            return None;
        }
        if self.errors.len() == 1 {
            return Some(self.errors[0].1.clone());
        }
        let key = if self.context.range.0 == self.context.range.1 {
            error::UNKNOWN_COMMAND
        } else {
            error::UNKNOWN_ARGUMENT
        };
        Some(CommandError::at(key, &[], self.cursor))
    }

    /// `ArgumentVisitor.visitArguments`: each argument node read, with what its
    /// name holds in its context; `reject_root_redirects` stops at a context that
    /// went back to the root (`execute ... run`).
    pub fn visit_arguments(&self, tree: &CommandTree, reject_root_redirects: bool) -> Vec<&Parsed> {
        let mut out = Vec::new();
        let mut context = Some(&self.context);
        let root = self.context.root;
        while let Some(c) = context {
            for &(node, ..) in &c.nodes {
                if let NodeKind::Argument { name, .. } = &tree.nodes[node].kind
                    && let Some(value) = c.arguments.iter().find(|a| &a.name == name)
                {
                    out.push(value);
                }
            }
            context = c
                .child
                .as_deref()
                .filter(|child| !reject_root_redirects || child.root != root);
        }
        out
    }
}

/// What the children of the node before the caret suggest (`getCompletionSuggestions`):
/// each child's own, or a question to the server (`ClientSuggestionProvider.customSuggestion`).
#[derive(Debug, Clone, PartialEq)]
pub struct Completion {
    /// The whole input, which the suggestions are merged over.
    pub input: Vec<char>,
    pub parts: Vec<Listed>,
    /// What a question to the server sends: the input up to the caret.
    pub asked: String,
}

impl Completion {
    /// How many children ask the server.
    pub fn asks(&self) -> usize {
        self.parts
            .iter()
            .filter(|p| matches!(p, Listed::Ask))
            .count()
    }

    /// `Suggestions.merge` of all of them, `answer` in place of the server's, if
    /// they are all there.
    pub fn merge(&self, answer: Option<&Suggestions>) -> Option<Suggestions> {
        let mut all = Vec::with_capacity(self.parts.len());
        for p in &self.parts {
            match p {
                Listed::Ready(s) => all.push(s.clone()),
                Listed::Ask => all.push(answer?.clone()),
            }
        }
        Some(Suggestions::merge(&self.input, all))
    }
}

/// The client's `CommandDispatcher` with its suggestion provider.
#[derive(Debug, Clone, Copy)]
pub struct Dispatcher<'a> {
    pub tree: &'a CommandTree,
    pub source: &'a Source,
}

impl<'a> Dispatcher<'a> {
    pub fn new(tree: &'a CommandTree, source: &'a Source) -> Dispatcher<'a> {
        Dispatcher { tree, source }
    }

    fn node(&self, i: usize) -> &CommandNode {
        &self.tree.nodes[i]
    }

    /// `parse`: `input` from `start` (after a slash).
    pub fn parse(&self, input: &str, start: usize) -> ParseResults {
        let chars: Vec<char> = input.chars().collect();
        if self.tree.nodes.is_empty() {
            return ParseResults {
                context: Context::new(0, start),
                cursor: start,
                errors: Vec::new(),
                input: chars,
            };
        }
        let root = self.tree.root;
        let (context, cursor, errors) =
            self.parse_nodes(&chars, root, start, Context::new(root, start));
        ParseResults {
            input: chars,
            context,
            cursor,
            errors,
        }
    }

    /// `parseNodes`.
    fn parse_nodes(&self, chars: &[char], node: usize, cursor: usize, so_far: Context) -> Parse {
        let mut errors = Vec::new();
        let mut potentials: Vec<Parse> = Vec::new();
        for child in self.relevant(chars, node, cursor) {
            let mut context = so_far.clone();
            let mut r = Reader::new(chars, cursor);
            let n = self.node(child);
            // (`canUse`: a restricted node is not there for who may not use it.)
            if n.restricted && self.source.deny_restricted {
                continue;
            }
            let parsed = match &n.kind {
                NodeKind::Root => Err(CommandError::at(error::UNKNOWN_COMMAND, &[], cursor)),
                NodeKind::Literal(word) => literal(&mut r, word).map(|end| {
                    context.with_node(child, cursor, end);
                }),
                NodeKind::Argument { name, kind, .. } => {
                    let start = r.cursor;
                    arguments::parse(kind, &mut r, self.source).map(|value| {
                        context.with_argument(Parsed {
                            name: name.clone(),
                            node: child,
                            start,
                            end: r.cursor,
                            message: value.message,
                        });
                        context.with_node(child, start, r.cursor);
                    })
                }
            }
            .and_then(|()| {
                if r.can_read() && r.peek() != ' ' {
                    Err(r.error(error::EXPECTED_SEPARATOR, &[]))
                } else {
                    Ok(())
                }
            });
            if let Err(e) = parsed {
                errors.push((child, e));
                continue;
            }
            context.executable = n.executable;
            if r.can_read_n(if n.redirect.is_none() { 2 } else { 1 }) {
                r.skip();
                if let Some(redirect) = n.redirect {
                    let (child_context, end, child_errors) = self.parse_nodes(
                        chars,
                        redirect,
                        r.cursor,
                        Context::new(redirect, r.cursor),
                    );
                    context.child = Some(Box::new(child_context));
                    return (context, end, child_errors);
                }
                potentials.push(self.parse_nodes(chars, child, r.cursor, context));
            } else {
                potentials.push((context, r.cursor, Vec::new()));
            }
        }
        if potentials.is_empty() {
            return (so_far, cursor, errors);
        }
        let len = chars.len();
        // (A stable sort: those that read everything first, then those without errors.)
        potentials.sort_by_key(|(_, end, errors)| (*end < len, !errors.is_empty()));
        potentials.swap_remove(0)
    }

    /// `CommandNode.getRelevantNodes`: the literal the next word spells, else every
    /// argument.
    fn relevant(&self, chars: &[char], node: usize, cursor: usize) -> Vec<usize> {
        let children = &self.node(node).children;
        let mut has_literals = false;
        let word_end = chars[cursor..]
            .iter()
            .position(|&c| c == ' ')
            .map_or(chars.len(), |i| cursor + i);
        let word: String = chars[cursor..word_end].iter().collect();
        for &c in children {
            if let NodeKind::Literal(l) = &self.node(c).kind {
                has_literals = true;
                if *l == word {
                    return vec![c];
                }
            }
        }
        let _ = has_literals;
        children
            .iter()
            .copied()
            .filter(|&c| matches!(self.node(c).kind, NodeKind::Argument { .. }))
            .collect()
    }

    /// `getCompletionSuggestions(parse, cursor)`.
    pub fn completion(&self, parse: &ParseResults, cursor: usize) -> Completion {
        let cursor = cursor.min(parse.input.len());
        let (_, parent, start) = parse.context.suggestion_context(cursor);
        let start = start.min(cursor);
        let truncated = &parse.input[..cursor];
        let mut parts = Vec::new();
        if !self.tree.nodes.is_empty() {
            for &child in &self.node(parent).children {
                let builder = Builder::new(truncated, start);
                parts.push(match &self.node(child).kind {
                    NodeKind::Literal(l) => {
                        let mut b = builder;
                        if super::suggestion::lowercase(l).starts_with(&b.remaining_lower()) {
                            b.suggest(l);
                        }
                        Listed::Ready(b.build())
                    }
                    NodeKind::Argument {
                        kind, suggestions, ..
                    } => arguments::suggest(kind, suggestions.as_deref(), builder, self.source),
                    NodeKind::Root => Listed::Ready(Suggestions::default()),
                });
            }
        }
        Completion {
            input: parse.input.clone(),
            parts,
            asked: truncated.iter().collect(),
        }
    }

    /// `getUsageText`.
    fn usage_text(&self, node: usize) -> String {
        match &self.node(node).kind {
            NodeKind::Root => String::new(),
            NodeKind::Literal(l) => l.clone(),
            NodeKind::Argument { name, .. } => format!("<{name}>"),
        }
    }

    /// `getSmartUsage(node, source)`: each child's usage, by child.
    pub fn smart_usage(&self, node: usize) -> Vec<(usize, String)> {
        if self.tree.nodes.is_empty() {
            return Vec::new();
        }
        let optional = self.node(node).executable;
        self.node(node)
            .children
            .iter()
            .map(|&child| (child, self.smart_usage_of(child, optional, false)))
            .collect()
    }

    fn smart_usage_of(&self, node: usize, optional: bool, deep: bool) -> String {
        let n = self.node(node);
        let own = if optional {
            format!("[{}]", self.usage_text(node))
        } else {
            self.usage_text(node)
        };
        if deep {
            return own;
        }
        let child_optional = n.executable;
        let (open, close) = if child_optional {
            ("[", "]")
        } else {
            ("(", ")")
        };
        if let Some(redirect) = n.redirect {
            let target = if redirect == self.tree.root {
                "...".to_owned()
            } else {
                format!("-> {}", self.usage_text(redirect))
            };
            return format!("{own} {target}");
        }
        match n.children.len() {
            0 => own,
            1 => {
                let usage = self.smart_usage_of(n.children[0], child_optional, child_optional);
                format!("{own} {usage}")
            }
            _ => {
                let mut child_usage: Vec<String> = Vec::new();
                for &c in &n.children {
                    let usage = self.smart_usage_of(c, child_optional, true);
                    if !child_usage.contains(&usage) {
                        child_usage.push(usage);
                    }
                }
                if child_usage.len() == 1 {
                    let usage = &child_usage[0];
                    let usage = if child_optional {
                        format!("[{usage}]")
                    } else {
                        usage.clone()
                    };
                    return format!("{own} {usage}");
                }
                let names: Vec<String> = n.children.iter().map(|&c| self.usage_text(c)).collect();
                format!("{own} {open}{}{close}", names.join("|"))
            }
        }
    }
}

/// `LiteralCommandNode.parse`: the word, ending at a space or the end.
fn literal(r: &mut Reader<'_>, word: &str) -> Result<usize, CommandError> {
    let w: Vec<char> = word.chars().collect();
    let start = r.cursor;
    if r.can_read_n(w.len()) && r.chars[start..start + w.len()] == w[..] {
        let end = start + w.len();
        if end == r.chars.len() || r.chars[end] == ' ' {
            r.cursor = end;
            return Ok(end);
        }
    }
    Err(r.error(error::LITERAL_INCORRECT, &[word]))
}
