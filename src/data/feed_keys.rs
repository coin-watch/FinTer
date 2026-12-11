//! Vendor API keys for declared data feeds.
//!
//! A declared feed in `feeds.json` may name a vendor that authenticates its clients
//! (Polygon's `apikey`, Databento's basic auth, a ccxt venue's key). The key itself does
//! **not** live in that file: it is an [`ExchangeCredential`] in the existing encrypted
//! credential store ([`crate::data::api_management`] — AES-256-GCM, the encryption key in
//! the OS keyring, `api_providers.json` at mode 0600), filed under the exchange
//! `feed:<feed id>` with the feed's label and the vendor key as `api_key`.
//!
//! That reuse is the point. Encryption, the plaintext-file migration, the file
//! permissions and the atomic write are all the exchange-credential code path, so a feed
//! key cannot drift into a second, weaker store, and there is no second secret path to
//! audit. [`save`], [`key_for`], [`has`] and [`remove`] are thin wrappers over
//! [`api_management::load`] / [`api_management::save_exchange_credential`]; nothing here
//! opens `api_providers.json` itself.
//!
//! # The wire shape belongs here
//!
//! [`headers_for`] is the only place that knows how a vendor wants its key presented:
//!
//! | format | header |
//! | --- | --- |
//! | [`PayloadFormat::Polygon`] | `apikey: <key>` (the transport also turns that into the in-band auth frame and into `{apikey}` expansion) |
//! | [`PayloadFormat::Databento`] | `Authorization: Basic <base64 of the key>` |
//! | ccxt / mapped / native | `X-API-KEY: <key>` |
//!
//! An empty key produces no header at all, so an unconfigured feed sends exactly what it
//! sent before this module existed.
//!
//! # Secrets
//!
//! A key is never logged, printed, or written to `feeds.json`. The values this module
//! returns are held in `Zeroizing` where it owns them, and [`key_for`] hands the caller an
//! owned `String` to wrap the same way. [`ExchangeCredential`]'s own derived `Debug` is
//! the pre-existing credential-store type and is not something this module extends: no
//! value from here is ever formatted through it.

use anyhow::{Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use zeroize::Zeroizing;

use crate::data::api_management::{self, ExchangeCredential};
use crate::data::normalize::PayloadFormat;

/// Prefix that keeps a feed's key apart from an exchange's in the credential store.
///
/// The store files one record per `exchange`, so `feed:<id>` names a declared feed
/// without adding a field, a file or a migration. Anything that lists exchange
/// credentials can skip these records by this prefix.
pub const EXCHANGE_PREFIX: &str = "feed:";

/// Header name most vendors (and FinTer's own feeds) use for a bare API key.
const APIKEY_HEADER: &str = "apikey";

/// Header name HTTP basic auth travels in.
const AUTHORIZATION_HEADER: &str = "Authorization";

/// Header name ccxt-style endpoints expect a bare key in.
const API_KEY_HEADER: &str = "X-API-KEY";

/// The credential `exchange` a feed's key is filed under (`feed:<feed id>`).
///
/// Feed ids are slugs ([`crate::data::feed_sources`] validates them), so the comparison is
/// case-insensitive the same way the store's other lookups are.
pub fn exchange_id(feed_id: &str) -> String {
    format!("{EXCHANGE_PREFIX}{}", feed_id.trim().to_ascii_lowercase())
}

/// The stored credential for a feed, if the store holds one.
fn stored(feed_id: &str) -> Option<ExchangeCredential> {
    let target = exchange_id(feed_id);
    if target == EXCHANGE_PREFIX {
        // An empty feed id names no feed: never match a record by accident.
        return None;
    }
    api_management::load()
        .into_iter()
        .find(|cred| cred.exchange.trim().eq_ignore_ascii_case(&target))
}

/// Store the vendor key for one feed, replacing whatever was stored before.
///
/// The record is an [`ExchangeCredential`] under `feed:<feed id>` holding the feed's label
/// as its label and nothing but the key: a feed key has no secret, passphrase or testnet,
/// and inventing empty ones keeps the on-disk shape identical to every other credential
/// (which is what lets the store's own encryption and migration apply unchanged).
///
/// `format` names the wire shape the key was saved for: it is the record's label when the
/// caller passes none, and the only thing the debug line says about it. The header itself
/// is derived at [`headers_for`] time, so changing a feed's format cannot leave a stale
/// header behind.
pub fn save(feed_id: &str, label: &str, format: PayloadFormat, key: &str) -> Result<()> {
    if exchange_id(feed_id) == EXCHANGE_PREFIX {
        bail!("a feed API key needs a feed id");
    }
    let key = key.trim();
    if key.is_empty() {
        // An empty save is a mistake, not a deletion: `remove` is the way to forget a key,
        // and it is explicit. Silently dropping a credential would also hide the "this
        // vendor needs a key" state the operator came here to fix.
        bail!("a feed API key cannot be empty; call remove() to forget the stored key");
    }

    let exchange = exchange_id(feed_id);
    let label = match label.trim() {
        "" => format!("{} feed key", format.as_str()),
        label => label.to_string(),
    };
    // Keep the first-saved timestamp across rotations, so the list does not reorder.
    let created_at = stored(feed_id).and_then(|cred| cred.created_at);

    api_management::save_exchange_credential(ExchangeCredential {
        id: exchange.clone(),
        label,
        exchange,
        api_key: key.to_string(),
        api_secret: String::new(),
        passphrase: String::new(),
        is_testnet: false,
        created_at,
    })?;
    tracing::debug!(
        "feed {feed_id}: stored a {} key in the credential store",
        format.as_str()
    );
    Ok(())
}

/// The vendor key stored for a feed.
///
/// `None` when nothing is stored or the stored key is empty. The value is the plaintext
/// key: wrap it in [`Zeroizing`] if it outlives the call.
pub fn key_for(feed_id: &str) -> Option<String> {
    stored(feed_id)
        .map(|cred| cred.api_key)
        .filter(|key| !key.trim().is_empty())
}

/// Whether a usable vendor key is stored for a feed.
pub fn has(feed_id: &str) -> bool {
    stored(feed_id).is_some_and(|cred| !cred.api_key.trim().is_empty())
}

/// Forget a feed's key. Removing a key that is not stored is not an error.
pub fn remove(feed_id: &str) -> Result<()> {
    let target = exchange_id(feed_id);
    if target == EXCHANGE_PREFIX {
        return Ok(());
    }
    let mut list = api_management::load();
    let before = list.len();
    list.retain(|cred| !cred.exchange.trim().eq_ignore_ascii_case(&target));
    if list.len() == before {
        // Nothing stored: do not rewrite (or re-encrypt) the file for a no-op.
        return Ok(());
    }
    api_management::save(&list)
}

/// The handshake/request headers a feed's stored key has to travel in.
///
/// Empty when no key is stored — a feed without a credential sends no header, exactly as
/// it did before — and otherwise exactly one pair, in the shape the format's vendor wants
/// (see the module table). Composing the header here rather than in the transport means a
/// feed file never has to spell a vendor's auth scheme, and a new vendor dialect adds one
/// arm instead of a per-feed convention.
pub fn headers_for(feed_id: &str, format: PayloadFormat) -> Vec<(String, String)> {
    let Some(key) = key_for(feed_id) else {
        return Vec::new();
    };
    let key = Zeroizing::new(key);
    let key = key.trim();
    if key.is_empty() {
        return Vec::new();
    }
    match format {
        // Polygon: the socket authenticates with an `{"action":"auth"}` frame built from
        // this header, and a REST template can interpolate `{apikey}`. One pair serves
        // both, which is why the name matters here.
        PayloadFormat::Polygon => vec![(APIKEY_HEADER.to_string(), key.to_string())],
        // Databento: HTTP basic auth built from the key alone (it issues no separate
        // user secret).
        PayloadFormat::Databento => vec![(
            AUTHORIZATION_HEADER.to_string(),
            format!("Basic {}", B64.encode(key)),
        )],
        // ccxt endpoints, a `mapped` deployment behind its own key check, and FinTer's
        // own contract in front of a reverse proxy: one plain key header.
        PayloadFormat::Ccxt | PayloadFormat::Mapped | PayloadFormat::Native => {
            vec![(API_KEY_HEADER.to_string(), key.to_string())]
        }
    }
}

/// Point the process credential store at a throwaway file for the duration of `body`.
///
/// Test-only, and the only way a test may set
/// [`api_management::CREDENTIALS_FILE_ENV`]: the variable is process-wide, so every caller
/// serialises on the shared market-state lock and the previous value is restored before it
/// is released. A test never touches the real `~/.config/finter/api_providers.json`.
#[cfg(test)]
pub(crate) fn with_test_credentials_file<T>(body: impl FnOnce(&std::path::Path) -> T) -> T {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let guard = crate::data::test_support::market_globals();
    let unique = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "finter-credentials-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("api_providers.json");

    let previous = std::env::var(api_management::CREDENTIALS_FILE_ENV).ok();
    // SAFETY: the lock above keeps every other test that touches this variable out, and
    // the previous value is restored before the guard is released.
    unsafe { std::env::set_var(api_management::CREDENTIALS_FILE_ENV, &path) };
    let result = body(&path);
    match previous {
        Some(value) => unsafe { std::env::set_var(api_management::CREDENTIALS_FILE_ENV, value) },
        None => unsafe { std::env::remove_var(api_management::CREDENTIALS_FILE_ENV) },
    }
    let _ = std::fs::remove_dir_all(&dir);
    drop(guard);
    result
}

/// The message a skipped test prints: the test harness hides stdout, so a skip has to
/// name its reason to be useful.
#[cfg(test)]
pub(crate) fn skip_test(test: &str) {
    eprintln!(
        "skipped `{test}`: no OS keyring in this environment, and the credential store \
         cannot encrypt without one"
    );
}

/// Whether this process can encrypt credentials at all.
///
/// The encryption key lives in the OS keyring, and the existing store already degrades by
/// refusing to write when the keyring is absent — so a test that stores a key can only run
/// where the keyring works. Tests use this to skip loudly instead of failing.
#[cfg(test)]
pub(crate) fn test_keyring_available() -> bool {
    crate::data::credential_crypto::encrypt(b"finter-feed-keys-probe").is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_round_trips_through_the_credential_store() {
        with_test_credentials_file(|path| {
            assert!(!has("desk"), "nothing stored yet");
            assert_eq!(key_for("desk"), None);

            if !test_keyring_available() {
                skip_test("a_key_round_trips_through_the_credential_store");
                assert!(
                    !path.exists(),
                    "a store that cannot encrypt must not leave a plaintext file behind"
                );
                return;
            }

            save(
                "desk",
                "Desk Aggregator",
                PayloadFormat::Polygon,
                " vendor-key ",
            )
            .expect("save");
            assert!(has("desk"));
            assert_eq!(key_for("desk").as_deref(), Some("vendor-key"));
            assert!(!has("another-feed"), "keys are per feed");

            // Reuse, not a second store: one ordinary credential record, under `feed:<id>`,
            // in the file the exchange keys already live in.
            let stored = api_management::load();
            assert_eq!(stored.len(), 1);
            assert_eq!(stored[0].exchange, "feed:desk");
            assert_eq!(stored[0].label, "Desk Aggregator");
            assert_eq!(stored[0].api_key, "vendor-key");
            assert!(path.exists(), "the key went to the store's own file");

            // Rotating replaces the record instead of appending a second one.
            save(
                "desk",
                "Desk Aggregator",
                PayloadFormat::Polygon,
                "rotated-key",
            )
            .expect("save again");
            assert_eq!(key_for("desk").as_deref(), Some("rotated-key"));
            assert_eq!(api_management::load().len(), 1);
            assert_eq!(
                api_management::load()[0].created_at,
                stored[0].created_at,
                "a rotation keeps the first-saved timestamp"
            );

            remove("desk").expect("remove");
            assert!(!has("desk"));
            assert_eq!(key_for("desk"), None);
            // Removing twice is not an error: a pane may clear a key another pane cleared.
            remove("desk").expect("removing a missing key is a no-op");
            assert!(api_management::load().is_empty());

            // An empty key is refused rather than stored, and says how to forget one.
            let err = save("desk", "Desk", PayloadFormat::Polygon, "   ").expect_err("empty key");
            assert!(err.to_string().contains("remove()"), "{err}");
            assert!(!has("desk"));
        });
    }

    #[test]
    fn save_needs_a_feed_id() {
        with_test_credentials_file(|_| {
            let err = save("  ", "Desk", PayloadFormat::Polygon, "key").expect_err("no id");
            assert!(err.to_string().contains("feed id"), "{err}");
            assert_eq!(exchange_id("  "), EXCHANGE_PREFIX);
            assert!(headers_for("  ", PayloadFormat::Polygon).is_empty());
            // Forgetting an unnamed feed is a no-op, never a sweep of the whole store.
            assert!(remove("  ").is_ok());
        });
    }

    #[test]
    fn the_exchange_id_is_the_prefix_plus_the_slug() {
        assert_eq!(exchange_id("desk"), "feed:desk");
        // Trimmed and lowercased, so a lookup cannot miss a stored key over case.
        assert_eq!(exchange_id("  DESK "), "feed:desk");
        assert_eq!(exchange_id("polygon-desk-2"), "feed:polygon-desk-2");
    }

    #[test]
    fn no_stored_key_means_no_header() {
        with_test_credentials_file(|_| {
            for format in PayloadFormat::ALL {
                assert!(
                    headers_for("desk", format).is_empty(),
                    "a feed with no stored key sends no {} header",
                    format.as_str()
                );
            }
        });
    }

    #[test]
    fn headers_for_speaks_each_vendors_wire_shape() {
        with_test_credentials_file(|_| {
            if !test_keyring_available() {
                skip_test("headers_for_speaks_each_vendors_wire_shape");
                return;
            }
            // Polygon authenticates with a header the transport also turns into its
            // in-band auth frame and into `{apikey}` expansion.
            save("poly", "Polygon", PayloadFormat::Polygon, "secret-key").expect("save");
            assert_eq!(
                headers_for("poly", PayloadFormat::Polygon),
                vec![("apikey".to_string(), "secret-key".to_string())]
            );
            // Databento wants basic auth over base64 of the key itself.
            save("dbn", "Databento", PayloadFormat::Databento, "secret-key").expect("save");
            assert_eq!(
                headers_for("dbn", PayloadFormat::Databento),
                vec![(
                    "Authorization".to_string(),
                    "Basic c2VjcmV0LWtleQ==".to_string()
                )]
            );
            // ccxt, a `mapped` deployment and FinTer's own contract all take a plain key.
            for (id, format) in [
                ("ccxt-feed", PayloadFormat::Ccxt),
                ("mapped-feed", PayloadFormat::Mapped),
                ("native-feed", PayloadFormat::Native),
            ] {
                save(id, id, format, "secret-key").expect("save");
                assert_eq!(
                    headers_for(id, format),
                    vec![("X-API-KEY".to_string(), "secret-key".to_string())],
                    "{} takes a bare key header",
                    format.as_str()
                );
            }

            // The shape follows the format asked for, never a value cached at save time.
            assert_eq!(
                headers_for("poly", PayloadFormat::Databento)[0].0,
                "Authorization",
                "a feed that changed its format gets the new shape"
            );
            // And a key that is stored is readable again, unchanged: the header shapes
            // above are compositions, not edits to the stored value.
            assert_eq!(key_for("dbn").as_deref(), Some("secret-key"));
        });
    }
}
