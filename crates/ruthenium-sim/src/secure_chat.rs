//! Checking what other players say (\`ClientPacketListener.initializeChatSession\`,
//! \`RemoteChatSession\`, \`ProfilePublicKey\`, \`SignedMessageValidator\`, \`ChatTrustLevel\`).
//!
//! A player's chat session comes with the player list (\`INITIALIZE_CHAT\`): an id and the
//! profile's public key, which Mojang's services signed (SHA-1 with RSA over the profile's
//! id, the key's expiry in milliseconds and the key as X.509, all big-endian). A key the
//! services didn't sign, or with no services' keys to check it with, leaves the player
//! without a session (\`clearChatSession\`): their messages are then taken unsigned, or
//! refused where the server enforces secure chat and the client can check keys.
//!
//! Each of their messages is checked against the session (\`SignedMessageValidator.KeyBased\`):
//! the key not expired more than 8 hours ago, the signature (SHA-256 with RSA over
//! [\`crate::chat::signed_payload\`]), and the chain (the same message again, or a later
//! index of the same session). The first that fails breaks the player's chain for good,
//! until a new session comes: every message after it is an error in the chat
//! (\`chat.validation_error\`). The client does not disconnect for it: that is the
//! server's side (\`SignedMessageChain.Decoder\`); the client leaves only on a missed or
//! reordered message index or a reference to a signature it doesn't keep.
//!
//! A message that passes is then judged (\`ChatTrustLevel.evaluate\`): not secure without a
//! signature or older than 7 minutes, modified where the decorated message lacks the
//! words signed or the server's own content uses another font, else secure.

use std::sync::Arc;

use ruthenium_protocol::nbt::Tag;
use ruthenium_protocol::packets::play::{ChatSessionData, FilterMask};
use ruthenium_protocol::text::Lang;

use crate::chat::{Signature, signed_payload};

/// \`ProfilePublicKey.EXPIRY_GRACE_PERIOD\`: how long after its expiry a key still checks
/// messages, in milliseconds.
pub const KEY_GRACE: i64 = 8 * 60 * 60 * 1000;
/// \`PlayerChatMessage.MESSAGE_EXPIRES_AFTER_CLIENT\`: after this long a message is not
/// secure, in milliseconds.
pub const MESSAGE_EXPIRES: i64 = 7 * 60 * 1000;

/// Mojang's services' keys, as the client has them (\`Services\`).
pub trait ServicesKeys: Send + Sync + std::fmt::Debug {
    /// \`Services.canValidateProfileKeys\`: there are keys to check chat keys with.
    fn can_validate(&self) -> bool;
    /// Whether one of the services' chat-key keys signed \`payload\` with \`signature\`
    /// (\`profileKeySignatureValidator().validate\`); \`None\` without any such key.
    fn verify_profile_key(&self, payload: &[u8], signature: &[u8]) -> Option<bool>;
}

/// A player's public key, checked (\`ProfilePublicKey\`).
#[derive(Debug, Clone)]
pub struct ProfilePublicKey {
    /// In milliseconds of the epoch.
    pub expires_at: i64,
    key: rsa::PublicKey,
}

/// What Mojang signs of a player's key (\`ProfilePublicKey.Data.signedPayload\`): the
/// profile's id, the expiry and the key as Java encodes it (X.509 DER).
pub fn key_payload(profile: u128, expires_at: i64, encoded: &[u8]) -> Vec<u8> {
    let mut o = Vec::with_capacity(24 + encoded.len());
    o.extend_from_slice(&profile.to_be_bytes());
    o.extend_from_slice(&expires_at.to_be_bytes());
    o.extend_from_slice(encoded);
    o
}

/// Why a chat session was not set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionRefused {
    /// No services' keys to check it with (\`Ignoring chat session ... missing Services
    /// public key\`).
    NoServicesKeys,
    /// The services didn't sign it
    /// (\`multiplayer.disconnect.invalid_public_key_signature\`).
    InvalidSignature,
}

impl ProfilePublicKey {
    /// The key as the packet's codec reads it (\`ByteBufCodecs.PUBLIC_KEY\`, an RSA key in
    /// X.509); an error where it would fail to decode.
    pub fn read(der: &[u8]) -> Result<rsa::PublicKey, String> {
        use rsa::pkcs8::DecodePublicKey;
        rsa::PublicKey::from_public_key_der(der)
            .map_err(|e| format!("a chat key can't be read: {e}"))
    }

    /// \`ProfilePublicKey.createValidated\` for the player \`profile\`.
    pub fn validated(
        data: &ChatSessionData,
        key: rsa::PublicKey,
        profile: u128,
        services: &dyn ServicesKeys,
    ) -> Result<ProfilePublicKey, SessionRefused> {
        use rsa::pkcs8::EncodePublicKey;
        // (\`PublicKey.getEncoded\`: the key as Java writes it again.)
        let encoded = key
            .to_public_key_der()
            .map_err(|_| SessionRefused::InvalidSignature)?;
        let payload = key_payload(profile, data.expires_at, encoded.as_bytes());
        match services.verify_profile_key(&payload, &data.key_signature) {
            None => Err(SessionRefused::NoServicesKeys),
            Some(false) => Err(SessionRefused::InvalidSignature),
            Some(true) => Ok(ProfilePublicKey {
                expires_at: data.expires_at,
                key,
            }),
        }
    }

    /// \`Data.hasExpired(gracePeriod)\` at \`now\` (milliseconds).
    pub fn expired(&self, now: i64, grace: i64) -> bool {
        self.expires_at.saturating_add(grace) < now
    }

    /// Whether \`signature\` is this key's over \`payload\` (\`SHA256withRSA\`).
    fn verify(&self, payload: &[u8], signature: &[u8]) -> bool {
        use rsa::sha2::{Digest, Sha256};
        let digest = Sha256::digest(payload);
        self.key
            .verify(rsa::Pkcs1v15Sign::new::<Sha256>(), &digest, signature)
            .is_ok()
    }
}

/// A player's chat session (\`RemoteChatSession\`).
#[derive(Debug, Clone)]
pub struct RemoteChatSession {
    pub id: u128,
    pub key: ProfilePublicKey,
}

impl RemoteChatSession {
    /// \`RemoteChatSession.Data.validate\`: the session \`data\` of the player \`profile\`.
    /// An error (\`Err\` of \`Err\`) where the packet would not have decoded.
    pub fn validate(
        data: &ChatSessionData,
        profile: u128,
        services: &dyn ServicesKeys,
    ) -> Result<Result<RemoteChatSession, SessionRefused>, String> {
        let key = ProfilePublicKey::read(&data.key)?;
        Ok(ProfilePublicKey::validated(data, key, profile, services)
            .map(|key| RemoteChatSession { id: data.id, key }))
    }
}

/// A player's chat message as the client reads it (\`PlayerChatMessage\`): its link
/// (\`SignedMessageLink\`: index, sender, session), signature, signed body
/// (\`SignedMessageBody\`: content, time in milliseconds, salt, last seen), the server's
/// own content, and the filter's mask.
#[derive(Debug, Clone, PartialEq)]
pub struct SignedMessage {
    pub index: i32,
    pub sender: u128,
    pub session: u128,
    pub signature: Option<Signature>,
    pub content: String,
    pub time: i64,
    pub salt: i64,
    pub last_seen: Vec<Signature>,
    pub unsigned_content: Option<Tag>,
    pub filter: FilterMask,
}

impl SignedMessage {
    /// \`removeSignature\`: unsigned, received at \`now\`, its words and the server's own
    /// content kept.
    fn without_signature(self, now: i64) -> SignedMessage {
        SignedMessage {
            index: 0,
            session: 0,
            signature: None,
            time: now,
            salt: 0,
            last_seen: Vec::new(),
            ..self
        }
    }

    /// \`removeUnsignedContent\`.
    pub fn without_unsigned_content(&self) -> SignedMessage {
        SignedMessage {
            unsigned_content: None,
            ..self.clone()
        }
    }

    /// \`verify\`: signed, and by this key.
    fn verify(&self, key: &ProfilePublicKey) -> bool {
        self.signature.as_ref().is_some_and(|s| {
            let payload = signed_payload(
                self.sender,
                self.session,
                self.index,
                &self.content,
                self.time,
                self.salt,
                &self.last_seen,
            );
            key.verify(&payload, &s[..])
        })
    }

    /// \`SignedMessageLink.isDescendantOf\`.
    fn descends_from(&self, other: &SignedMessage) -> bool {
        self.index > other.index && self.sender == other.sender && self.session == other.session
    }
}

/// How a player's messages are checked (\`SignedMessageValidator\`).
#[derive(Debug, Clone)]
pub enum MessageValidator {
    /// \`ACCEPT_UNSIGNED\`: without a session; any signature is taken off.
    AcceptUnsigned,
    /// \`REJECT_ALL\`: without a session where secure chat is enforced.
    RejectAll,
    /// \`KeyBased\`: by the session's key, down its chain.
    KeyBased {
        session: Arc<RemoteChatSession>,
        last: Option<Box<SignedMessage>>,
        valid: bool,
    },
}

impl MessageValidator {
    /// \`PlayerInfo.fallbackMessageValidator\`.
    pub fn fallback(enforces_secure_chat: bool) -> MessageValidator {
        if enforces_secure_chat {
            MessageValidator::RejectAll
        } else {
            MessageValidator::AcceptUnsigned
        }
    }

    /// \`updateAndValidate\` at \`now\` (milliseconds): the message to show, or \`None\` for an
    /// error in its place.
    pub fn update_and_validate(
        &mut self,
        message: SignedMessage,
        now: i64,
    ) -> Option<SignedMessage> {
        match self {
            MessageValidator::AcceptUnsigned => Some(message.without_signature(now)),
            MessageValidator::RejectAll => {
                eprintln!(
                    "[chat] a message from {:032x}, who has no chat session where secure chat is enforced",
                    message.sender
                );
                None
            }
            MessageValidator::KeyBased {
                session,
                last,
                valid,
            } => {
                *valid = *valid && validate(session, last.as_deref(), &message, now);
                if !*valid {
                    return None;
                }
                *last = Some(Box::new(message.clone()));
                Some(message)
            }
        }
    }
}

/// \`KeyBased.validate\`.
fn validate(
    session: &RemoteChatSession,
    last: Option<&SignedMessage>,
    message: &SignedMessage,
    now: i64,
) -> bool {
    if session.key.expired(now, KEY_GRACE) {
        eprintln!(
            "[chat] a message from {:032x} with an expired profile key",
            message.sender
        );
        return false;
    }
    if !message.verify(&session.key) {
        eprintln!(
            "[chat] a message from {:032x} with an invalid signature: {:?}, message #{}",
            message.sender, message.content, message.index
        );
        return false;
    }
    // \`validateChain\`.
    match last {
        Some(last) if message != last && !message.descends_from(last) => {
            eprintln!(
                "[chat] an out-of-order message from {:032x}: expected index > {}, but was {}",
                message.sender, last.index, message.index
            );
            false
        }
        _ => true,
    }
}

/// What the client keeps of a player's chat (\`PlayerInfo\`'s \`chatSession\` and
/// \`messageValidator\`).
#[derive(Debug, Clone)]
pub struct SenderChat {
    pub session: Option<Arc<RemoteChatSession>>,
    pub validator: MessageValidator,
}

impl SenderChat {
    /// A new player's (\`new PlayerInfo\`).
    pub fn new(enforces_secure_chat: bool) -> SenderChat {
        SenderChat {
            session: None,
            validator: MessageValidator::fallback(enforces_secure_chat),
        }
    }

    /// \`setChatSession\`: a new chain.
    pub fn set_session(&mut self, session: RemoteChatSession) {
        let session = Arc::new(session);
        self.validator = MessageValidator::KeyBased {
            session: session.clone(),
            last: None,
            valid: true,
        };
        self.session = Some(session);
    }

    /// \`clearChatSession\`.
    pub fn clear_session(&mut self, enforces_secure_chat: bool) {
        self.session = None;
        self.validator = MessageValidator::fallback(enforces_secure_chat);
    }

    /// The message a \`player_chat\` packet makes of the sender's words
    /// (\`handlePlayerChat\`): linked into its session, or unsigned without one.
    pub fn message(
        &self,
        chat: &ruthenium_protocol::packets::play::PlayerChat,
        last_seen: Vec<Signature>,
    ) -> SignedMessage {
        let (index, session) = match &self.session {
            Some(s) => (chat.index, s.id),
            None => (0, 0),
        };
        SignedMessage {
            index,
            sender: chat.sender,
            session,
            signature: chat.signature.clone(),
            content: chat.content.clone(),
            time: chat.time,
            salt: chat.salt,
            last_seen,
            unsigned_content: chat.unsigned_content.clone(),
            filter: chat.filter.clone(),
        }
    }
}

/// How far a message is trusted (\`ChatTrustLevel\`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustLevel {
    Secure,
    Modified,
    NotSecure,
}

impl TrustLevel {
    /// \`ChatTrustLevel.evaluate\` of \`message\` shown as \`decorated\` (its plain text, as
    /// \`getString\` makes it), received at \`received\` (milliseconds).
    pub fn evaluate(
        message: &SignedMessage,
        decorated: &str,
        received: i64,
        lang: &dyn Lang,
    ) -> TrustLevel {
        if message.signature.is_none() || received > message.time.saturating_add(MESSAGE_EXPIRES) {
            TrustLevel::NotSecure
        } else if !decorated.contains(message.content.as_str())
            || message
                .unsigned_content
                .as_ref()
                .is_some_and(|c| other_font(c, None, lang, 0))
        {
            TrustLevel::Modified
        } else {
            TrustLevel::Secure
        }
    }
}

/// Whether \`font\` (a style's, \`None\` unset) is not the default one.
fn not_default(font: Option<&str>) -> bool {
    font.is_some_and(|f| f != "default" && f != "minecraft:default")
}

/// \`ChatTrustLevel.containsModifiedStyle\`: whether any part of \`tag\` that is visited
/// (\`Component.visit\`: text that is not empty, every piece of a translation, keys' names)
/// has a font other than the default, its own or inherited from \`font\`.
fn other_font(tag: &Tag, font: Option<&str>, lang: &dyn Lang, depth: u32) -> bool {
    if depth > 64 {
        return false;
    }
    match tag {
        // (\`Component.literal("")\` is \`PlainTextContents.EMPTY\`, which is not visited.)
        Tag::String(s) => !s.is_empty() && not_default(font),
        // The first is the root; the others follow it as its siblings.
        Tag::List(items) => match items.split_first() {
            Some((first, rest)) => {
                let own = match first {
                    Tag::Compound(c) => c.string("font").or(font),
                    _ => font,
                };
                other_font(first, font, lang, depth + 1)
                    || rest.iter().any(|t| other_font(t, own, lang, depth + 1))
            }
            None => false,
        },
        Tag::Compound(c) => {
            let font = c.string("font").or(font);
            let contents = if let Some(key) = c.string("translate") {
                translation_font(c, key, font, lang, depth)
            } else if let Some(text) = c.string("text") {
                !text.is_empty() && not_default(font)
            } else if c.get("keybind").is_some() || c.get("object").is_some() {
                not_default(font)
            } else {
                // (Scores, selectors and NBT shown as the server left them: nothing.)
                false
            };
            contents
                || c.list("extra")
                    .iter()
                    .any(|t| other_font(t, font, lang, depth + 1))
        }
        // A number as a component: its digits.
        _ => not_default(font),
    }
}

/// \`TranslatableContents.visit\`: the translation's pieces in the translatable's style, and
/// the arguments it names in it; a translation that can't be laid out is one piece.
fn translation_font(
    c: &ruthenium_protocol::nbt::Compound,
    key: &str,
    font: Option<&str>,
    lang: &dyn Lang,
    depth: u32,
) -> bool {
    let format = lang
        .get(key)
        .or_else(|| c.string("fallback"))
        .unwrap_or(key);
    let args = c.list("with");
    match decompose(format, args.len()) {
        // (An argument that isn't a component is its text, visited even when empty.)
        Some(parts) => parts.into_iter().any(|p| match p {
            Piece::Text => not_default(font),
            Piece::Arg(i) => match &args[i] {
                Tag::Compound(_) | Tag::List(_) => other_font(&args[i], font, lang, depth + 1),
                _ => not_default(font),
            },
        }),
        None => not_default(font),
    }
}

/// A piece of a translation: text of its own, or an argument.
enum Piece {
    Text,
    Arg(usize),
}

/// \`TranslatableContents.decomposeTemplate\` (\`%(?:(\d+)\$)?([A-Za-z%]|$)\`): the pieces,
/// or \`None\` where it throws (another conversion than \`s\`, an argument not there, a
/// \`%\` left over).
fn decompose(format: &str, args: usize) -> Option<Vec<Piece>> {
    let b = format.as_bytes();
    let mut parts = Vec::new();
    let (mut next_arg, mut current, mut i) = (0usize, 0usize, 0usize);
    while i < b.len() {
        if b[i] != b'%' {
            i += 1;
            continue;
        }
        // A match at \`i\`: digits and \`$\` (only together), then a letter, \`%\` or the end.
        let mut j = i + 1;
        let digits_end = (j..b.len())
            .find(|&k| !b[k].is_ascii_digit())
            .unwrap_or(b.len());
        let mut position = None;
        if digits_end > j && b.get(digits_end) == Some(&b'$') {
            position = Some(&format[j..digits_end]);
            j = digits_end + 1;
        }
        let kind = match b.get(j) {
            None => None,
            Some(c) if c.is_ascii_alphabetic() || *c == b'%' => Some(*c),
            Some(_) => {
                // No match here: the regex looks on from the next character.
                i += 1;
                continue;
            }
        };
        let end = if kind.is_some() { j + 1 } else { j };
        if i > current {
            if format[current..i].contains('%') {
                return None;
            }
            parts.push(Piece::Text);
        }
        match kind {
            Some(b'%') if end - i == 2 => parts.push(Piece::Text),
            Some(b's') => {
                let index = match position {
                    Some(p) => p.parse::<usize>().ok()?.checked_sub(1)?,
                    None => {
                        next_arg += 1;
                        next_arg - 1
                    }
                };
                if index >= args {
                    return None;
                }
                parts.push(Piece::Arg(index));
            }
            _ => return None,
        }
        current = end;
        i = end.max(i + 1);
    }
    if current < b.len() {
        if format[current..].contains('%') {
            return None;
        }
        parts.push(Piece::Text);
    }
    Some(parts)
}

/// What a play connection keeps for checking players' messages
/// (\`ClientPacketListener\`'s \`PlayerInfo\`s, \`serverEnforcesSecureChat\`,
/// \`seenInsecureChatWarning\`), and the option that hides what can't be verified.
#[derive(Debug, Default)]
pub struct SecureChat {
    /// Mojang's services' keys (none: \`ServicesKeySet.EMPTY\`, as a client without them).
    pub services: Option<Arc<dyn ServicesKeys>>,
    /// Each listed player's chat (keyed by profile id, as the player list).
    players: std::collections::HashMap<u128, SenderChat>,
    server_enforces: bool,
    /// The warning that the server doesn't enforce secure chat has been shown on this
    /// connection.
    warned: bool,
    /// Only Show Secure Chat (\`onlyShowSecureChat\`).
    pub only_show: bool,
}

impl SecureChat {
    /// \`ClientPacketListener.enforcesSecureChat\`: the server enforces it and the client can
    /// check keys (which waits for the services' keys' first fetch, as vanilla does).
    pub fn enforces(&self) -> bool {
        self.server_enforces && self.services.as_ref().is_some_and(|s| s.can_validate())
    }

    /// \`handleLogin\`'s part: whether the server enforces secure chat. True where the
    /// warning that messages can't be verified is to be shown now (once a connection,
    /// \`UNSECURE_SERVER_WARNING\`).
    pub fn secure_login(&mut self, server_enforces: bool) -> bool {
        self.server_enforces = server_enforces;
        if self.warned || self.enforces() {
            return false;
        }
        self.warned = true;
        true
    }

    /// A new play listener after a reconfiguration: no players, what the server said and
    /// the warning shown kept (\`CommonListenerCookie.seenInsecureChatWarning\`).
    pub fn secure_reconfigure(&mut self) {
        self.players.clear();
    }

    /// \`handlePlayerInfoUpdate\`'s part: new players (\`new PlayerInfo\`, an existing one
    /// kept), then \`INITIALIZE_CHAT\` (\`initializeChatSession\`). An error where a key in it
    /// can't be read.
    pub fn secure_player_info(
        &mut self,
        actions: u8,
        entries: &[ruthenium_protocol::packets::play::PlayerInfoEntry],
    ) -> Result<(), String> {
        use ruthenium_protocol::packets::play::{PLAYER_INFO_ADD, PLAYER_INFO_CHAT};
        let enforces = self.enforces();
        if actions & PLAYER_INFO_ADD != 0 {
            for e in entries.iter().filter(|e| e.name.is_some()) {
                self.players
                    .entry(e.uuid)
                    .or_insert_with(|| SenderChat::new(enforces));
            }
        }
        if actions & PLAYER_INFO_CHAT == 0 {
            return Ok(());
        }
        for e in entries {
            let (Some(data), Some(player)) = (&e.chat_session, self.players.get_mut(&e.uuid))
            else {
                continue;
            };
            let Some(services) = self.services.as_deref().filter(|s| s.can_validate()) else {
                eprintln!("[chat] a chat session ignored: no services' public keys");
                player.clear_session(enforces);
                continue;
            };
            let Some(data) = data else {
                player.clear_session(enforces);
                continue;
            };
            match RemoteChatSession::validate(data, e.uuid, services)? {
                Ok(session) => player.set_session(session),
                Err(why) => {
                    eprintln!(
                        "[chat] the profile key of {:032x} is refused: {why:?}",
                        e.uuid
                    );
                    player.clear_session(enforces);
                }
            }
        }
        Ok(())
    }

    /// \`handlePlayerInfoRemove\`.
    pub fn secure_remove(&mut self, ids: &[u128]) {
        for id in ids {
            self.players.remove(id);
        }
    }

    /// A listed player's chat.
    pub fn sender(&mut self, id: u128) -> Option<&mut SenderChat> {
        self.players.get_mut(&id)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::chat::tests::keys;
    use ruthenium_data::v26_3::packets::play as pl;
    use ruthenium_protocol::nbt;
    use ruthenium_protocol::packets::play::{self, Clientbound, PlayerChat};
    use ruthenium_protocol::text::StyledText;

    /// One message of a golden chain (see `CHAINS`).
    type Chained = (
        i32,
        &'static str,
        i64,
        i64,
        &'static [u32],
        &'static str,
        u8,
        bool,
    );
    /// One case of `TRUST`.
    type Trusted = (
        bool,
        &'static str,
        &'static str,
        &'static str,
        i64,
        u8,
        Option<(u32, bool, &'static str)>,
    );

    include!("secure_chat_golden.rs");

    /// Bob's chat session as the server passes it on, his key good until LATER.
    pub(crate) fn later_session() -> ChatSessionData {
        ChatSessionData {
            id: SESSION,
            expires_at: LATER,
            key: hex(PLAYER_KEY),
            key_signature: hex(KEY_SIGNATURE_LATER),
        }
    }

    pub(crate) const SENDER: u128 = 0x0123456789abcdeffedcba9876543210;
    pub(crate) const SESSION: u128 = 0x11112222333344445555666677778888;

    pub(crate) fn hex(s: &str) -> Vec<u8> {
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap())
            .collect()
    }

    /// A made-up signature, as chat.rs's tests make them.
    pub(crate) fn sig(seed: u32) -> Signature {
        let mut s = i64::from(seed).wrapping_mul(2_654_435_761).wrapping_add(1);
        let mut b = [0u8; play::SIGNATURE_BYTES];
        for v in &mut b {
            s = s
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            *v = (s as u64 >> 56) as u8;
        }
        Box::new(b)
    }

    /// The services' keys of the golden by number (1 the signing one, 2 the other), as
    /// the client has them (\`ruthenium_auth::services_keys\`).
    #[derive(Debug)]
    pub(crate) struct Services(ruthenium_auth::services_keys::ServicesKeySet);

    impl ServicesKeys for Services {
        fn can_validate(&self) -> bool {
            self.0.has_certificate_keys()
        }
        fn verify_profile_key(&self, payload: &[u8], signature: &[u8]) -> Option<bool> {
            self.0.verify_certificate(payload, signature)
        }
    }

    pub(crate) fn services(which: &[u8]) -> Services {
        use rsa::pkcs8::DecodePublicKey;
        let keys = which
            .iter()
            .map(|&k| {
                let der = hex(if k == 1 {
                    SERVICES_KEY
                } else {
                    OTHER_SERVICES_KEY
                });
                rsa::PublicKey::from_public_key_der(&der).unwrap()
            })
            .collect();
        Services(ruthenium_auth::services_keys::ServicesKeySet::with_certificate_keys(keys))
    }

    /// The player's chat session of the goldens, its key expiring at \`expires_at\`.
    pub(crate) fn session(expires_at: i64) -> RemoteChatSession {
        RemoteChatSession {
            id: SESSION,
            key: ProfilePublicKey {
                expires_at,
                key: ProfilePublicKey::read(&hex(PLAYER_KEY)).unwrap(),
            },
        }
    }

    /// The messages of the golden chains whose signatures are good, in the order of their
    /// indices: \`player_chat\` packets from SENDER, as the server sends them.
    pub(crate) fn signed_messages() -> Vec<PlayerChat> {
        let mut found: Vec<PlayerChat> = Vec::new();
        for (_, chain) in CHAINS.iter().take(5) {
            for &(index, content, time, salt, seen, signature, change, _) in chain.iter() {
                if change != 0 || found.iter().any(|m| m.index == index) {
                    continue;
                }
                found.push(PlayerChat {
                    global_index: 0,
                    sender: SENDER,
                    index,
                    signature: Some(Box::new(hex(signature).try_into().unwrap())),
                    content: content.to_owned(),
                    time,
                    salt,
                    last_seen: seen
                        .iter()
                        .map(|&s| play::PackedSignature::Full(sig(s)))
                        .collect(),
                    unsigned_content: None,
                    filter: FilterMask::PassThrough,
                    kind: play::BoundChatType {
                        kind: play::ChatTypeRef::Id(0),
                        name: Tag::String("Bob".into()),
                        target: None,
                    },
                });
            }
        }
        found.sort_by_key(|m| m.index);
        found
    }

    /// SENDER's chat with the golden session (its key good until \`expires_at\`).
    pub(crate) fn sender(expires_at: i64) -> SenderChat {
        let mut s = SenderChat::new(false);
        s.set_session(session(expires_at));
        s
    }

    #[test]
    fn the_key_is_encoded_as_java_encodes_it() {
        use rsa::pkcs8::{DecodePrivateKey, EncodePublicKey};
        let private = rsa::PrivateKey::from_pkcs8_der(&keys().private_key).unwrap();
        let ours = private.to_public_key().to_public_key_der().unwrap();
        assert_eq!(ours.as_bytes(), hex(PLAYER_KEY));
        let key = ProfilePublicKey::read(&hex(PLAYER_KEY)).unwrap();
        let again = key.to_public_key_der().unwrap();
        assert_eq!(
            key_payload(SENDER, EXPIRES, again.as_bytes()),
            hex(KEY_PAYLOAD)
        );
        assert!(ProfilePublicKey::read(&hex(PLAYER_KEY)[1..]).is_err());
        assert!(ProfilePublicKey::read(&[]).is_err());
    }

    #[test]
    fn players_keys_are_checked_against_the_services_keys_as_vanilla_checks_them() {
        let good = hex(KEY_SIGNATURE);
        for (i, &(set, profile, change, signature, expected)) in KEY_CASES.iter().enumerate() {
            let key_signature = match signature {
                0 => good.clone(),
                1 => hex(KEY_SIGNATURE_OTHER),
                2 => [&good[..], &[0]].concat(),
                3 => good[..good.len() - 1].to_vec(),
                4 => {
                    let mut f = good.clone();
                    f[0] ^= 0x80;
                    f
                }
                _ => Vec::new(),
            };
            let data = ChatSessionData {
                id: SESSION,
                expires_at: EXPIRES + change,
                key: hex(PLAYER_KEY),
                key_signature,
            };
            let profile = if profile == 0 { SENDER } else { 5 << 64 | 6 };
            let found = RemoteChatSession::validate(&data, profile, &services(set)).unwrap();
            assert_eq!(found.is_ok(), expected, "case {i}");
            if let Ok(s) = found {
                assert_eq!((s.id, s.key.expires_at), (SESSION, EXPIRES + change));
            } else {
                assert_eq!(
                    found.unwrap_err(),
                    SessionRefused::InvalidSignature,
                    "case {i}"
                );
            }
        }
        // No keys: no validator at all.
        let data = ChatSessionData {
            id: SESSION,
            expires_at: EXPIRES,
            key: hex(PLAYER_KEY),
            key_signature: good,
        };
        assert_eq!(
            RemoteChatSession::validate(&data, SENDER, &services(&[]))
                .unwrap()
                .unwrap_err(),
            SessionRefused::NoServicesKeys
        );
        // A key that can't be read is an error, as the packet wouldn't decode.
        let broken = ChatSessionData {
            key: vec![1, 2, 3],
            ..data
        };
        assert!(RemoteChatSession::validate(&broken, SENDER, &services(&[1])).is_err());
    }

    #[test]
    fn chains_are_checked_as_vanillas() {
        let now = 1_800_000_000_000;
        for (c, &(hours, chain)) in CHAINS.iter().enumerate() {
            let mut validator = MessageValidator::KeyBased {
                session: Arc::new(session(now + hours * 3_600_000)),
                last: None,
                valid: true,
            };
            for (m, &(index, content, time, salt, seen, signature, change, expected)) in
                chain.iter().enumerate()
            {
                let message = SignedMessage {
                    index,
                    sender: SENDER,
                    session: SESSION,
                    signature: (change != 2).then(|| Box::new(hex(signature).try_into().unwrap())),
                    content: content.to_owned(),
                    time,
                    salt,
                    last_seen: seen.iter().map(|&s| sig(s)).collect(),
                    unsigned_content: None,
                    filter: FilterMask::PassThrough,
                };
                let passed = validator.update_and_validate(message.clone(), now);
                assert_eq!(passed.is_some(), expected, "chain {c}, message {m}");
                if let Some(p) = passed {
                    assert_eq!(p, message);
                }
            }
        }
        // Just within the grace and just past it.
        let message = |validator: &mut MessageValidator| {
            let m = &signed_messages()[0];
            let s = SenderChat {
                session: Some(Arc::new(session(0))),
                validator: MessageValidator::AcceptUnsigned,
            };
            let message = s.message(m, Vec::new());
            validator.update_and_validate(message, now).is_some()
        };
        let grace = 8 * 3_600_000;
        for (expires, ok) in [(now - grace, true), (now - grace - 1, false)] {
            let mut v = MessageValidator::KeyBased {
                session: Arc::new(session(expires)),
                last: None,
                valid: true,
            };
            assert_eq!(message(&mut v), ok, "{expires}");
        }
    }

    #[test]
    fn without_a_session_messages_are_taken_unsigned_or_refused() {
        let m = &signed_messages()[1];
        let s = SenderChat::new(false);
        let message = s.message(m, vec![sig(7)]);
        assert_eq!((message.index, message.session), (0, 0));
        let taken = MessageValidator::fallback(false)
            .update_and_validate(message.clone(), 77)
            .unwrap();
        assert_eq!(
            (
                taken.signature,
                taken.time,
                taken.salt,
                taken.last_seen.len()
            ),
            (None, 77, 0, 0)
        );
        assert_eq!(taken.content, m.content);
        assert!(
            MessageValidator::fallback(true)
                .update_and_validate(message, 77)
                .is_none()
        );
        // A session set starts a new chain; cleared, the fallback again.
        let mut s = sender(i64::MAX / 2);
        for m in signed_messages().iter().take(2) {
            let seen = m
                .last_seen
                .iter()
                .map(|p| match p {
                    play::PackedSignature::Full(s) => s.clone(),
                    play::PackedSignature::Cached(_) => unreachable!(),
                })
                .collect();
            let message = s.message(m, seen);
            assert!(s.validator.update_and_validate(message, 0).is_some());
        }
        s.clear_session(true);
        assert!(s.session.is_none());
        assert!(matches!(s.validator, MessageValidator::RejectAll));
    }

    /// The language the goldens' messages were judged in, as far as they need it.
    pub(crate) fn english() -> HashMap<String, String> {
        [
            ("chat.type.text", "<%s> %s"),
            ("chat.type.emote", "* %s %s"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
    }

    fn component(hex_nbt: &str) -> Option<Tag> {
        (!hex_nbt.is_empty()).then(|| sorted(&nbt::read_network(&hex(hex_nbt)).unwrap().0.unwrap()))
    }

    /// A component with its compounds' entries in the order of their names (Java's
    /// writes them in its codecs' order).
    pub(crate) fn sorted(tag: &Tag) -> Tag {
        match tag {
            Tag::Compound(c) => {
                let mut entries: Vec<(&str, &Tag)> = c.iter().collect();
                entries.sort_by_key(|(n, _)| *n);
                let mut out = nbt::Compound::new();
                for (n, t) in entries {
                    out.put(n, sorted(t));
                }
                Tag::Compound(out)
            }
            Tag::List(l) => Tag::List(l.iter().map(sorted).collect()),
            t => t.clone(),
        }
    }

    #[test]
    fn trust_levels_and_their_tags_are_vanillas() {
        let lang = english();
        let time = 1_764_158_400_123;
        for (i, &(signed, content, decorated, unsigned, received, level, tag)) in
            TRUST.iter().enumerate()
        {
            let message = SignedMessage {
                index: 0,
                sender: SENDER,
                session: SESSION,
                signature: signed.then(|| sig(1)),
                content: content.to_owned(),
                time,
                salt: 0,
                last_seen: Vec::new(),
                unsigned_content: component(unsigned),
                filter: FilterMask::PassThrough,
            };
            let decorated = StyledText::from_nbt_in(&component(decorated).unwrap(), &lang).plain();
            let found = TrustLevel::evaluate(&message, &decorated, time + received, &lang);
            let expected = [
                TrustLevel::Secure,
                TrustLevel::Modified,
                TrustLevel::NotSecure,
            ][level as usize];
            assert_eq!(found, expected, "case {i}: {decorated:?}");
            let made = match found {
                TrustLevel::Secure => None,
                TrustLevel::Modified => Some(crate::hud_text::ChatTag::modified(content)),
                TrustLevel::NotSecure => Some(crate::hud_text::ChatTag::not_secure()),
            }
            .map(|t| crate::hud_text::ChatTag {
                text: t.text.map(|t| Arc::new(sorted(&t))),
                ..t
            });
            let expected = tag.map(|(colour, icon, text)| crate::hud_text::ChatTag {
                colour,
                icon,
                text: component(text).map(Arc::new),
            });
            assert_eq!(made, expected, "case {i}");
        }
        use crate::hud_text::ChatTag;
        let ours = [
            ChatTag::system(),
            ChatTag::system_single_player(),
            ChatTag::not_secure(),
            ChatTag::error(),
        ];
        for (tag, &(colour, text)) in ours.iter().zip(TAGS) {
            assert_eq!((tag.colour, tag.icon), (colour, false));
            assert_eq!(tag.text.as_deref().map(sorted), component(text));
        }
    }

    #[test]
    fn fonts_are_looked_for_where_vanilla_visits() {
        let lang = english();
        let uniform = |text: &str| {
            let mut c = nbt::Compound::new();
            c.put("text", Tag::String(text.into()));
            c.put("font", Tag::String("uniform".into()));
            Tag::Compound(c)
        };
        let translated = |key: &str, with: Vec<Tag>, font: bool| {
            let mut c = nbt::Compound::new();
            c.put("translate", Tag::String(key.into()));
            if font {
                c.put("font", Tag::String("minecraft:uniform".into()));
            }
            c.put("with", Tag::List(with));
            Tag::Compound(c)
        };
        let s = |t: &str| Tag::String(t.into());
        // Empty text is not visited; a list's later parts take its first's style.
        assert!(!other_font(&uniform(""), None, &lang, 0));
        let mut empty = nbt::Compound::new();
        empty.put("text", s(""));
        empty.put("font", s("uniform"));
        empty.put("extra", Tag::List(vec![s("")]));
        assert!(!other_font(&Tag::Compound(empty), None, &lang, 0));
        assert!(other_font(
            &Tag::List(vec![uniform(""), s("x")]),
            None,
            &lang,
            0
        ));
        assert!(!other_font(
            &Tag::List(vec![s("x"), uniform("")]),
            None,
            &lang,
            0
        ));
        // A translation's own words are in its font; arguments it doesn't name are not
        // visited, those it names are (text ones even when empty).
        assert!(other_font(
            &translated("chat.type.emote", vec![s(""), s("")], true),
            None,
            &lang,
            0
        ));
        assert!(!other_font(
            &translated("chat.type.text", vec![s("a"), uniform("")], false),
            None,
            &lang,
            0
        ));
        assert!(other_font(
            &translated("chat.type.text", vec![s("a"), uniform("b")], false),
            None,
            &lang,
            0
        ));
        let mut only = nbt::Compound::new();
        only.put("translate", Tag::String("x".into()));
        only.put("fallback", Tag::String("%2$s".into()));
        only.put("with", Tag::List(vec![uniform("a"), s("b")]));
        assert!(!other_font(&Tag::Compound(only.clone()), None, &lang, 0));
        // An argument not there: the format as it is, in the translation's font.
        only.put("fallback", Tag::String("%3$s".into()));
        only.put("font", Tag::String("alt".into()));
        assert!(other_font(&Tag::Compound(only), None, &lang, 0));
    }

    #[test]
    fn translations_are_laid_out_as_vanillas() {
        let pieces = |format: &str, args: usize| {
            decompose(format, args).map(|p| {
                p.iter()
                    .map(|p| match p {
                        Piece::Text => "t".to_owned(),
                        Piece::Arg(i) => i.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            })
        };
        assert_eq!(pieces("<%s> %s", 2).as_deref(), Some("t,0,t,1"));
        assert_eq!(pieces("%2$s %1$s%%", 2).as_deref(), Some("1,t,0,t"));
        assert_eq!(pieces("%s %s", 1), None);
        assert_eq!(pieces("%d", 1), None);
        assert_eq!(pieces("100%", 0), None);
        assert_eq!(pieces("a % b", 0), None);
        assert_eq!(pieces("%0$s", 1), None);
        assert_eq!(pieces("%12s", 1), None);
        assert_eq!(pieces("%5$%", 9), None);
        assert_eq!(pieces("", 0).as_deref(), Some(""));
        assert_eq!(pieces("%%%s", 1).as_deref(), Some("t,0"));
    }

    #[test]
    fn initialize_chat_is_read_as_vanilla_writes_it() {
        let Clientbound::PlayerInfoUpdate { actions, entries } = Clientbound::decode(
            pl::Clientbound::PlayerInfoUpdate.id(),
            &hex(INITIALIZE_CHAT),
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(actions, play::PLAYER_INFO_ADD | play::PLAYER_INFO_CHAT);
        assert_eq!(
            entries[0].chat_session,
            Some(Some(ChatSessionData {
                id: SESSION,
                expires_at: EXPIRES,
                key: hex(PLAYER_KEY),
                key_signature: hex(KEY_SIGNATURE),
            }))
        );
        assert_eq!(entries[1].chat_session, Some(None));
        assert_eq!(entries[1].name.as_deref(), Some("Kai"));
    }
}
