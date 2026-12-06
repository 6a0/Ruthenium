//! The services' public keys (authlib's `MinecraftServicesKeyInfo` and its
//! `ServicesKeySet`): the keys Mojang signs profiles' properties with, and those it signs
//! players' chat keys with (`playerCertificateKeys`, the `PROFILE_KEY` type). The client
//! checks other players' chat keys against the latter (`ProfilePublicKey.createValidated`).
//!
//! They are fetched from the discovery document's `authentication.getPublicKeys` address
//! on a thread of their own as the client starts, and kept in memory only, as authlib's
//! `RetryableFetch` keeps them: fetched again every 24 hours, and after a failure (with
//! none had yet) again in 5 minutes, doubling up to 320. A key that can't be read throws
//! the whole answer away. Asking for them waits for the first fetch to be done.

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rsa::pkcs8::DecodePublicKey;
use serde_json::Value;
use sha1::{Digest, Sha1};

use crate::http::Http;
use crate::minecraft::Endpoints;

/// `RetryableFetch.REFRESH_INTERVAL_HOURS`.
const REFRESH: Duration = Duration::from_secs(24 * 60 * 60);
/// `MinecraftServicesKeyInfo.get`'s retry interval, and `RetryableFetch`'s largest
/// doubling of it.
const RETRY: Duration = Duration::from_secs(5 * 60);
const MAX_BACKOFF: u32 = 6;

/// The services' keys of each kind (`ServicesKeySet`).
#[derive(Debug, Clone, Default)]
pub struct ServicesKeySet {
    property: Vec<rsa::PublicKey>,
    certificate: Vec<rsa::PublicKey>,
}

impl ServicesKeySet {
    /// From the services' answer (`MinecraftServicesKeyInfo.fetch`): `None` if any key in it
    /// can't be read as an RSA key (X.509, Base64); a list that isn't there is empty.
    pub fn read(v: &Value) -> Option<ServicesKeySet> {
        let list = |name: &str| -> Option<Vec<rsa::PublicKey>> {
            let Some(keys) = v.get(name).filter(|k| !k.is_null()) else {
                return Some(Vec::new());
            };
            keys.as_array()?
                .iter()
                .map(|k| {
                    let der = STANDARD.decode(k.get("publicKey")?.as_str()?).ok()?;
                    rsa::PublicKey::from_public_key_der(&der).ok()
                })
                .collect()
        };
        Some(ServicesKeySet {
            property: list("profilePropertyKeys")?,
            certificate: list("playerCertificateKeys")?,
        })
    }

    /// A set of chat-key keys alone (tests, and keys had otherwise).
    pub fn with_certificate_keys(keys: Vec<rsa::PublicKey>) -> ServicesKeySet {
        ServicesKeySet {
            property: Vec::new(),
            certificate: keys,
        }
    }

    /// Fetches them from `url`; `None` if they can't be had.
    pub fn fetch(http: &dyn Http, url: &str) -> Option<ServicesKeySet> {
        let reply = http.get(url, None).ok().filter(|r| r.ok())?;
        let keys = ServicesKeySet::read(&reply.json());
        if keys.is_none() {
            eprintln!("[ruthenium] the services' public keys can't be read");
        }
        keys
    }

    /// The keys profiles' properties (skins) are signed with.
    pub fn property_keys(&self) -> &[rsa::PublicKey] {
        &self.property
    }

    /// Whether there are keys to check chat keys with (`Services.canValidateProfileKeys`).
    pub fn has_certificate_keys(&self) -> bool {
        !self.certificate.is_empty()
    }

    /// Whether one of the chat-key keys signed `payload` (SHA-1 with RSA, as
    /// `SignatureValidator.from(keySet, PROFILE_KEY)`); `None` without any such key (no
    /// validator at all).
    pub fn verify_certificate(&self, payload: &[u8], signature: &[u8]) -> Option<bool> {
        if self.certificate.is_empty() {
            return None;
        }
        let digest = Sha1::digest(payload);
        Some(self.certificate.iter().any(|k| {
            k.verify(rsa::Pkcs1v15Sign::new::<Sha1>(), &digest, signature)
                .is_ok()
        }))
    }
}

/// When to fetch again (`RetryableFetch`'s `reschedule`): in a day once keys have been
/// had; else after the retry interval, doubled for each failure counted before (at most
/// six times), counting this one.
pub fn next_fetch(had: bool, failures: &mut u32) -> Duration {
    if had {
        return REFRESH;
    }
    let backoff = (*failures).min(MAX_BACKOFF);
    *failures = failures.saturating_add(1);
    RETRY * (1 << backoff)
}

#[derive(Debug, Default)]
struct State {
    keys: Option<Arc<ServicesKeySet>>,
    /// The first fetch is done.
    tried: bool,
}

#[derive(Debug, Default)]
struct Shared {
    state: Mutex<State>,
    tried: Condvar,
}

/// The services' keys as fetched on a thread of their own (see the module docs).
#[derive(Debug, Clone)]
pub struct ServicesKeys {
    shared: Arc<Shared>,
}

impl ServicesKeys {
    /// Starts fetching them with `http`, the discovery document kept in `discovery`.
    pub fn start(http: Box<dyn Http>, discovery: Option<PathBuf>) -> ServicesKeys {
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();
        let started = std::thread::Builder::new()
            .name("services-keys".into())
            .spawn(move || {
                let mut failures = 0;
                loop {
                    let endpoints = match &discovery {
                        Some(path) => Endpoints::discover_cached(&*http, path),
                        None => Endpoints::discover(&*http),
                    };
                    let found = ServicesKeySet::fetch(&*http, &endpoints.public_keys);
                    let had = {
                        let mut state = worker.state.lock().unwrap_or_else(PoisonError::into_inner);
                        if let Some(keys) = found {
                            state.keys = Some(Arc::new(keys));
                            failures = 0;
                        }
                        state.tried = true;
                        state.keys.is_some()
                    };
                    worker.tried.notify_all();
                    std::thread::sleep(next_fetch(had, &mut failures));
                }
            });
        if let Err(e) = started {
            eprintln!("[ruthenium] the services' public keys can't be fetched: {e}");
            ServicesKeys::with(None)
        } else {
            ServicesKeys { shared }
        }
    }

    /// Keys already had (or none), for tests and for a client that fetches none
    /// (`ServicesKeySet.EMPTY`).
    pub fn with(keys: Option<ServicesKeySet>) -> ServicesKeys {
        ServicesKeys {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    keys: keys.map(Arc::new),
                    tried: true,
                }),
                tried: Condvar::new(),
            }),
        }
    }

    /// The keys, waiting for the first fetch to be done; empty if none could be had.
    pub fn get(&self) -> Arc<ServicesKeySet> {
        let state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let state = self
            .shared
            .tried
            .wait_while(state, |s| !s.tried)
            .unwrap_or_else(PoisonError::into_inner);
        state.keys.clone().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::pkcs8::EncodePublicKey;
    use serde_json::json;

    fn key_b64() -> String {
        // The services' key of the secure chat goldens (crates/ruthenium-sim).
        let der = (0..SERVICES_KEY.len() / 2)
            .map(|i| u8::from_str_radix(&SERVICES_KEY[i * 2..i * 2 + 2], 16).unwrap())
            .collect::<Vec<u8>>();
        let key = rsa::PublicKey::from_public_key_der(&der).unwrap();
        STANDARD.encode(key.to_public_key_der().unwrap().as_bytes())
    }

    /// A 4096-bit key made for the tests (X.509 DER).
    const SERVICES_KEY: &str = include_str!("../tests/services_key.hex");

    #[test]
    fn the_answer_is_read_whole_or_not_at_all() {
        let k = key_b64();
        let keys = ServicesKeySet::read(&json!({
            "profilePropertyKeys": [{"publicKey": k}],
            "playerCertificateKeys": [{"publicKey": k}, {"publicKey": k}],
        }))
        .unwrap();
        assert_eq!((keys.property.len(), keys.certificate.len()), (1, 2));
        assert!(keys.has_certificate_keys());
        // Lists that aren't there, or null, are empty.
        let none = ServicesKeySet::read(&json!({"playerCertificateKeys": null})).unwrap();
        assert!(!none.has_certificate_keys());
        assert_eq!(none.verify_certificate(b"x", &[0; 512]), None);
        // One key that can't be read throws the answer away.
        for bad in [json!("AAAA"), json!(null), json!(7), json!("not base64!")] {
            let v = json!({"playerCertificateKeys": [{"publicKey": k}, {"publicKey": bad}]});
            assert!(ServicesKeySet::read(&v).is_none(), "{v}");
        }
        assert!(ServicesKeySet::read(&json!({"profilePropertyKeys": {}})).is_none());
    }

    #[test]
    fn fetches_are_spaced_as_authlibs() {
        let mut failures = 0;
        let minutes: Vec<u64> = (0..9)
            .map(|_| next_fetch(false, &mut failures).as_secs() / 60)
            .collect();
        assert_eq!(minutes, [5, 10, 20, 40, 80, 160, 320, 320, 320]);
        assert_eq!(next_fetch(true, &mut failures), Duration::from_secs(86_400));
        assert_eq!(failures, 9);
    }

    #[test]
    fn keys_had_wait_for_nothing() {
        assert!(!ServicesKeys::with(None).get().has_certificate_keys());
        let set =
            ServicesKeySet::read(&json!({"playerCertificateKeys": [{"publicKey": key_b64()}]}));
        assert!(ServicesKeys::with(set).get().has_certificate_keys());
    }
}
