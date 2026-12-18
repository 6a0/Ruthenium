//! The update list: what the newest version is and where its builds are, signed.
//!
//! One text file: the Ed25519 signature in hex on the first line, then JSON. The
//! signature is over [`CONTEXT`] and every byte after that first line.

use ring::signature::{ED25519, Ed25519KeyPair, UnparsedPublicKey};
use serde_json::{Value, json};

use crate::Error;

/// Signed before the JSON, so a signature made for anything else is never one for a list.
const CONTEXT: &[u8] = b"Ruthenium update list 1\n";
/// The most a list may be.
pub const MAX_BYTES: u64 = 64 << 10;
/// The most a build may be.
const MAX_BUILD_BYTES: u64 = 1 << 30;

/// A build of the version for one platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Build {
    /// As [`crate::platform`] names it.
    pub platform: String,
    pub url: String,
    pub size: u64,
    /// In lower-case hex.
    pub sha256: String,
}

/// A list whose signature held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct List {
    /// Goes up with every list signed: one lower than was seen before is an old list.
    pub serial: u64,
    /// Not to be believed from then on (seconds since 1970).
    pub expires: u64,
    pub version: String,
    pub builds: Vec<Build>,
}

impl List {
    fn json(&self) -> String {
        let builds: serde_json::Map<String, Value> = self
            .builds
            .iter()
            .map(|b| {
                let v = json!({"url": b.url, "size": b.size, "sha256": b.sha256});
                (b.platform.clone(), v)
            })
            .collect();
        format!(
            "{:#}\n",
            json!({
                "serial": self.serial,
                "expires": self.expires,
                "version": self.version,
                "builds": builds,
            })
        )
    }

    /// The list's file, signed with `key` (PKCS#8).
    pub fn sign(&self, key: &[u8]) -> Result<String, String> {
        let pair = Ed25519KeyPair::from_pkcs8_maybe_unchecked(key)
            .map_err(|e| format!("the signing key: {e}"))?;
        let body = self.json();
        // What is signed must be a list the updater takes.
        parse(&body).map_err(|e| format!("this would be no list: {e}"))?;
        let signature = pair.sign(&[CONTEXT, body.as_bytes()].concat());
        Ok(format!("{}\n{body}", hex(signature.as_ref())))
    }

    /// Reads a list's file if one of `keys` signed it. Nothing of it is looked at before.
    pub fn verified(text: &[u8], keys: &[[u8; 32]]) -> Result<List, Error> {
        let end = text
            .iter()
            .position(|&b| b == b'\n')
            .ok_or(Error::Signature)?;
        let (first, body) = (&text[..end], &text[end + 1..]);
        let signature = unhex(first).ok_or(Error::Signature)?;
        let signed = [CONTEXT, body].concat();
        if !keys.iter().any(|k| {
            UnparsedPublicKey::new(&ED25519, k)
                .verify(&signed, &signature)
                .is_ok()
        }) {
            return Err(Error::Signature);
        }
        let body = std::str::from_utf8(body).map_err(|e| Error::List(e.to_string()))?;
        parse(body).map_err(Error::List)
    }

    pub fn build(&self, platform: &str) -> Option<&Build> {
        self.builds.iter().find(|b| b.platform == platform)
    }
}

fn parse(body: &str) -> Result<List, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    let number = |v: &Value, key: &str| v[key].as_u64().ok_or(format!("no {key}"));
    let text = |v: &Value, key: &str| {
        let s = v[key].as_str().ok_or(format!("no {key}"))?;
        Ok::<String, String>(s.to_owned())
    };
    let version = text(&v, "version")?;
    if numbers(&version).is_none() {
        return Err(format!("{version:?} is not a version like 1.2.3"));
    }
    let mut builds = Vec::new();
    for (platform, b) in v["builds"].as_object().ok_or("no builds")? {
        let build = Build {
            platform: platform.clone(),
            url: text(b, "url")?,
            size: number(b, "size")?,
            sha256: text(b, "sha256")?,
        };
        // (The tests' server has no certificate.)
        if !build.url.starts_with("https://") && !cfg!(test) {
            return Err(format!("{platform}: {} is not https", build.url));
        }
        if build.size == 0 || build.size > MAX_BUILD_BYTES {
            return Err(format!("{platform}: {} bytes", build.size));
        }
        let lower = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        if build.sha256.len() != 64 || !build.sha256.bytes().all(lower) {
            return Err(format!("{platform}: no SHA-256"));
        }
        builds.push(build);
    }
    Ok(List {
        serial: number(&v, "serial")?,
        expires: number(&v, "expires")?,
        version,
        builds,
    })
}

/// A new signing key (PKCS#8) and its public half.
pub fn new_key() -> Result<(Vec<u8>, [u8; 32]), String> {
    let random = ring::rand::SystemRandom::new();
    let key = Ed25519KeyPair::generate_pkcs8(&random).map_err(|e| e.to_string())?;
    let public = public_key(key.as_ref())?;
    Ok((key.as_ref().to_vec(), public))
}

/// The public half of a signing key.
pub fn public_key(key: &[u8]) -> Result<[u8; 32], String> {
    use ring::signature::KeyPair;
    let pair = Ed25519KeyPair::from_pkcs8_maybe_unchecked(key)
        .map_err(|e| format!("the signing key: {e}"))?;
    let public = pair.public_key().as_ref();
    public.try_into().map_err(|_| "the public key".to_owned())
}

/// A version's numbers: digits and dots only, so there is one order and no doubt.
fn numbers(v: &str) -> Option<Vec<u64>> {
    v.split('.')
        .map(|p| {
            let digits = !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| p.parse().ok()).flatten()
        })
        .collect()
}

/// Whether version `a` is newer than `b`. Never, if either isn't numbers and dots.
pub fn newer(a: &str, b: &str) -> bool {
    let (Some(mut a), Some(mut b)) = (numbers(a), numbers(b)) else {
        return false;
    };
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a > b
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(text: &[u8]) -> Option<Vec<u8>> {
    let digit = |b: u8| char::from(b).to_digit(16).map(|d| d as u8);
    if !text.len().is_multiple_of(2) {
        return None;
    }
    text.chunks(2)
        .map(|c| Some(digit(c[0])? << 4 | digit(c[1])?))
        .collect()
}
