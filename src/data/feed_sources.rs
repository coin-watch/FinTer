//! Declared custom data feeds — any datafeed that speaks FinTer's feed shape.
//!
//! The market-data bridge already had two sources: the CoinWatch gateway and
//! unauthenticated ccxt polling ([`crate::data::local_market`]). This module adds a
//! third that is not a vendor at all: a *declared* feed. An operator points FinTer at
//! a socket or a REST endpoint in `~/.config/finter/feeds.json` (override with
//! [`FEEDS_FILE_ENV`]), the feed emits FinTer's own frame shapes, and every pane
//! renders it exactly like the other two — see [`crate::data::feed_stream`] for the
//! provider and `README.md` for the frame contract.
//!
//! # Why a declared file rather than a plugin ABI
//!
//! The contract is a wire format, not code: the shapes are the serde shapes the
//! panes already consume (`UnifiedTick`, `OrderBook`, `OhlcvCandle`), so nothing has
//! to be compiled, loaded or trusted as a library. A file the user owns keeps the
//! same local-first rule the layouts follow: FinTer reads it, never uploads it.
//!
//! # Validation is thorough and never fatal
//!
//! A feed file is operator input, so every entry is validated on its own and a bad
//! entry is logged and skipped — one typo must not cost the operator their other
//! feeds. Nothing here panics: the file may be absent, empty, unparseable, or full of
//! unknown channels.
//!
//! # Headers are secrets
//!
//! `headers` exists so a feed can carry a bearer token. Values are therefore never
//! logged and never reach a `Debug`/`Display` output: [`FeedSpec`] implements `Debug`
//! by hand and prints every value as [`REDACTED`]. Header *names* are safe to log.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use serde::Deserialize;
use tracing::{debug, info, warn};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Environment variable that points at a feed file instead of the config dir.
///
/// Tests and operators both use it; nothing may write to or read from the real
/// `~/.config/finter` in a test.
pub const FEEDS_FILE_ENV: &str = "FINTER_FEEDS_FILE";

/// What a redacted header value looks like in any output.
pub const REDACTED: &str = "<redacted>";

/// Longest accepted feed id.
const MAX_ID_LEN: usize = 64;

/// Longest accepted label, so a config file cannot flood the UI.
const MAX_LABEL_LEN: usize = 64;

/// Fallback poll cadence for a `rest` feed that does not set `poll_ms`.
///
/// Matches the local ccxt cadence for the busiest channel so a feed is never polled
/// harder than a venue is.
pub const DEFAULT_FEED_POLL_MS: u64 = 2_000;

// ---------------------------------------------------------------------------
// Channels
// ---------------------------------------------------------------------------

/// The four channels a feed can speak, in FinTer's own vocabulary.
///
/// Deliberately the same names the bridge's broadcast channels use (`ticker`,
/// `trades`, `orderbook`, `ohlcv`), with `kline` accepted as an alias for `ohlcv`
/// because that is what the frame envelope calls it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FeedChannel {
    Ticker,
    Trades,
    Orderbook,
    Ohlcv,
}

impl FeedChannel {
    /// Every channel a feed may declare.
    pub const ALL: [FeedChannel; 4] = [
        FeedChannel::Ticker,
        FeedChannel::Trades,
        FeedChannel::Orderbook,
        FeedChannel::Ohlcv,
    ];

    /// Name used in the feed file, in the frame envelope and in logs.
    pub const fn as_str(self) -> &'static str {
        match self {
            FeedChannel::Ticker => "ticker",
            FeedChannel::Trades => "trades",
            FeedChannel::Orderbook => "orderbook",
            FeedChannel::Ohlcv => "ohlcv",
        }
    }

    /// Parse a channel name, accepting the envelope aliases.
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        if value.eq_ignore_ascii_case("ticker") {
            Some(FeedChannel::Ticker)
        } else if value.eq_ignore_ascii_case("trades") || value.eq_ignore_ascii_case("tape") {
            Some(FeedChannel::Trades)
        } else if value.eq_ignore_ascii_case("orderbook") || value.eq_ignore_ascii_case("book") {
            Some(FeedChannel::Orderbook)
        } else if value.eq_ignore_ascii_case("ohlcv")
            || value.eq_ignore_ascii_case("kline")
            || value.eq_ignore_ascii_case("candles")
        {
            Some(FeedChannel::Ohlcv)
        } else {
            None
        }
    }

    /// REST template key for this channel (`rest.<channel>` in the file).
    pub const fn template_key(self) -> &'static str {
        match self {
            FeedChannel::Ticker => "ticker",
            FeedChannel::Trades => "trades",
            FeedChannel::Orderbook => "orderbook",
            FeedChannel::Ohlcv => "ohlcv",
        }
    }

    /// Default poll cadence, matching [`crate::data::local_feed`]'s constants.
    pub const fn default_poll_ms(self) -> u64 {
        use crate::data::local_feed;
        match self {
            FeedChannel::Ticker => local_feed::DEFAULT_TICKER_POLL_MS,
            FeedChannel::Trades => local_feed::DEFAULT_TRADES_POLL_MS,
            FeedChannel::Orderbook => local_feed::DEFAULT_ORDERBOOK_POLL_MS,
            FeedChannel::Ohlcv => local_feed::DEFAULT_KLINE_POLL_MS,
        }
    }
}

// ---------------------------------------------------------------------------
// Spec
// ---------------------------------------------------------------------------

/// How a feed delivers data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedKind {
    /// One WebSocket carrying every channel it declared.
    Ws,
    /// REST templates polled per channel.
    Rest,
}

impl FeedKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            FeedKind::Ws => "ws",
            FeedKind::Rest => "rest",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        if value.trim().eq_ignore_ascii_case("ws") {
            Some(FeedKind::Ws)
        } else if value.trim().eq_ignore_ascii_case("rest") {
            Some(FeedKind::Rest)
        } else {
            None
        }
    }
}

/// REST URL templates, one per channel that has an endpoint.
///
/// Templates are not URLs until they are expanded — they contain `{exchange}`,
/// `{symbol}`, `{timeframe}` and `{limit}` — so validation checks the scheme prefix
/// and [`expand_template`] does the substitution with percent-encoding.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RestTemplates {
    pub ticker: Option<String>,
    pub trades: Option<String>,
    pub orderbook: Option<String>,
    pub ohlcv: Option<String>,
}

impl RestTemplates {
    pub fn for_channel(&self, channel: FeedChannel) -> Option<&str> {
        match channel {
            FeedChannel::Ticker => self.ticker.as_deref(),
            FeedChannel::Trades => self.trades.as_deref(),
            FeedChannel::Orderbook => self.orderbook.as_deref(),
            FeedChannel::Ohlcv => self.ohlcv.as_deref(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.ticker.is_none()
            && self.trades.is_none()
            && self.orderbook.is_none()
            && self.ohlcv.is_none()
    }
}

/// One declared feed, validated.
///
/// `Debug` is written by hand because [`FeedSpec::headers`] carries secrets: see the
/// module note. Consumers outside this crate can see the id, label, kind, URL,
/// channels and cadence, but never a header value.
#[derive(Clone)]
pub struct FeedSpec {
    pub id: String,
    pub label: String,
    pub kind: FeedKind,
    pub url: String,
    pub channels: Vec<FeedChannel>,
    /// Declared cadence for every channel; `None` keeps the local per-channel one.
    pub poll_ms: Option<u64>,
    pub rest: RestTemplates,
    /// Header pairs in file order. Crate-visible only: values are secrets.
    pub(crate) headers: Vec<(String, String)>,
}

impl FeedSpec {
    /// Header pairs to send with every request or handshake.
    pub(crate) fn header_pairs(&self) -> &[(String, String)] {
        &self.headers
    }

    /// True when the feed declared `channel`.
    pub fn speaks(&self, channel: FeedChannel) -> bool {
        self.channels.contains(&channel)
    }

    /// Poll cadence for one channel.
    ///
    /// A declared `poll_ms` applies to every channel — an operator who set it means
    /// it — and otherwise each channel keeps the cadence the local ccxt pollers use,
    /// so a feed is never polled harder than a venue is.
    pub fn interval_for(&self, channel: FeedChannel) -> Duration {
        Duration::from_millis(self.poll_ms.unwrap_or_else(|| channel.default_poll_ms()))
    }
}

impl std::fmt::Debug for FeedSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let headers: Vec<(&str, &str)> = self
            .headers
            .iter()
            .map(|(name, _)| (name.as_str(), REDACTED))
            .collect();
        f.debug_struct("FeedSpec")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("kind", &self.kind)
            .field("url", &self.url)
            .field("channels", &self.channels)
            .field("poll_ms", &self.poll_ms)
            .field("rest", &self.rest)
            .field("headers", &headers)
            .finish()
    }
}

// ---------------------------------------------------------------------------
// Registry
// ---------------------------------------------------------------------------

/// The validated feed file.
#[derive(Debug, Default, Clone)]
pub struct FeedRegistry {
    default: Option<String>,
    feeds: Vec<FeedSpec>,
}

impl FeedRegistry {
    /// Feed with this id, if it declared and validated.
    pub fn get(&self, id: &str) -> Option<&FeedSpec> {
        let id = id.trim();
        self.feeds.iter().find(|feed| feed.id == id)
    }

    /// Feed named by a market source, resolving an empty id to the file's default.
    ///
    /// `FINTER_MARKET_SOURCE=feed` means "whatever the file declares as `default`", so
    /// an empty id must not be read as a missing feed.
    pub fn resolve(&self, id: &str) -> Option<&FeedSpec> {
        let id = id.trim();
        if id.is_empty() {
            return self.default_id().and_then(|default| self.get(default));
        }
        self.get(id)
    }

    /// The id named by the file's `default` field, if it resolved to a real feed.
    pub fn default_id(&self) -> Option<&str> {
        let default = self.default.as_deref()?;
        self.get(default).map(|feed| feed.id.as_str())
    }

    /// Every validated feed, in file order.
    pub fn feeds(&self) -> &[FeedSpec] {
        &self.feeds
    }

    pub fn is_empty(&self) -> bool {
        self.feeds.is_empty()
    }
}

/// Process-wide registry, read once at startup.
///
/// Read once rather than per request because it is consulted on the market-data
/// decision path, and because a feed list that changes under a running poller would
/// only produce reconnects.
pub fn registry() -> &'static FeedRegistry {
    static REGISTRY: OnceLock<FeedRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| load_registry(&config_path()))
}

/// Where the feed file lives: [`FEEDS_FILE_ENV`] when set, else the config dir.
pub fn config_path() -> PathBuf {
    if let Ok(raw) = std::env::var(FEEDS_FILE_ENV) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    dirs::config_dir()
        .unwrap_or_default()
        .join("finter")
        .join("feeds.json")
}

fn load_registry(path: &Path) -> FeedRegistry {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let registry = parse_registry(&text);
            if registry.is_empty() {
                info!("feeds: {} declares no usable feed", path.display());
            } else {
                info!(
                    "feeds: {} usable feed(s) from {}",
                    registry.feeds().len(),
                    path.display()
                );
            }
            registry
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // Not an error: most installs have no custom feed at all.
            debug!("feeds: no feed file at {}", path.display());
            FeedRegistry::default()
        }
        Err(err) => {
            warn!("feeds: could not read {}: {err}", path.display());
            FeedRegistry::default()
        }
    }
}

/// Parse and validate a feed file body.
///
/// Never fails: the registry reports what survived validation. Every rejection is
/// logged with the reason and the feed id (when it has one), so an operator can fix
/// the file without reading the source.
pub fn parse_registry(text: &str) -> FeedRegistry {
    let value: serde_json::Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(err) => {
            warn!("feeds: feed file is not valid JSON: {err}");
            return FeedRegistry::default();
        }
    };
    if !value.is_object() {
        warn!("feeds: feed file must be a JSON object with a `feeds` array");
        return FeedRegistry::default();
    }

    let declared_default = value
        .get("default")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);

    let mut feeds: Vec<FeedSpec> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let entries = value
        .get("feeds")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    for (index, entry) in entries.iter().enumerate() {
        match validate_feed(entry) {
            Ok(spec) => {
                if !seen_ids.insert(spec.id.clone()) {
                    warn!(
                        "feeds: entry {index} repeats the id `{}`; skipping it",
                        spec.id
                    );
                    continue;
                }
                debug!("feeds: `{}` ({}) accepted", spec.id, spec.kind.as_str());
                feeds.push(spec);
            }
            Err(reason) => warn!("feeds: entry {index} skipped: {reason}"),
        }
    }

    let default = match declared_default {
        Some(default) => {
            if seen_ids.contains(&default) {
                Some(default)
            } else {
                warn!("feeds: `default` names `{default}`, which is not a usable feed");
                None
            }
        }
        None => None,
    };

    FeedRegistry { default, feeds }
}

/// Raw feed entry. Field values are only touched by [`validate_feed`].
#[derive(Deserialize)]
struct RawFeed {
    #[serde(default)]
    id: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    channels: Vec<String>,
    #[serde(default)]
    headers: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default)]
    poll_ms: Option<u64>,
    #[serde(default)]
    rest: Option<RawTemplates>,
}

#[derive(Deserialize)]
struct RawTemplates {
    #[serde(default)]
    ticker: Option<String>,
    #[serde(default)]
    trades: Option<String>,
    #[serde(default)]
    orderbook: Option<String>,
    #[serde(default)]
    ohlcv: Option<String>,
}

/// Validate one feed entry, returning the reason it was rejected.
fn validate_feed(entry: &serde_json::Value) -> Result<FeedSpec, String> {
    let raw: RawFeed = serde_json::from_value(entry.clone())
        .map_err(|err| format!("invalid entry shape ({err})"))?;

    let id = raw.id.trim().to_ascii_lowercase();
    if id.is_empty() {
        return Err("`id` is required".to_string());
    }
    if !is_slug(&id) {
        return Err(format!(
            "`id` must be a slug ([a-z0-9-], starting and ending alphanumeric, at most \
             {MAX_ID_LEN} characters), got `{}`",
            truncate_for_log(&id)
        ));
    }

    let kind = FeedKind::parse(&raw.kind).ok_or_else(|| {
        format!(
            "`kind` must be `ws` or `rest`, got `{}`",
            truncate_for_log(&raw.kind)
        )
    })?;

    let url = raw.url.trim().to_string();
    if url.is_empty() {
        return Err(format!("feed `{id}` has no `url`"));
    }
    let scheme = url_scheme(&url).ok_or_else(|| format!("feed `{id}` has an unparseable `url`"))?;
    let scheme_ok = match kind {
        FeedKind::Ws => matches!(scheme, "ws" | "wss"),
        FeedKind::Rest => matches!(scheme, "http" | "https"),
    };
    if !scheme_ok {
        return Err(format!(
            "feed `{id}` has scheme `{scheme}`, which a `{}` feed cannot use \
             (ws/wss for `ws`, http/https for `rest`)",
            kind.as_str()
        ));
    }

    let mut channels: Vec<FeedChannel> = Vec::new();
    for name in &raw.channels {
        match FeedChannel::parse(name) {
            Some(channel) => {
                if !channels.contains(&channel) {
                    channels.push(channel);
                }
            }
            None => warn!(
                "feeds: feed `{id}` declares unknown channel `{}`; dropping it",
                truncate_for_log(name)
            ),
        }
    }
    if channels.is_empty() {
        return Err(format!(
            "feed `{id}` declares no usable channel (expected some of ticker, trades, \
             orderbook, ohlcv)"
        ));
    }

    let mut rest = RestTemplates::default();
    if let Some(raw_rest) = raw.rest {
        let take = |template: Option<String>, channel: FeedChannel| -> Option<String> {
            let template = template?.trim().to_string();
            if template.is_empty() {
                return None;
            }
            match url_scheme(&template) {
                Some("http") | Some("https") => Some(template),
                _ => {
                    warn!(
                        "feeds: feed `{id}` rest.{} is not an http(s) URL template; ignoring it",
                        channel.template_key()
                    );
                    None
                }
            }
        };
        rest = RestTemplates {
            ticker: take(raw_rest.ticker, FeedChannel::Ticker),
            trades: take(raw_rest.trades, FeedChannel::Trades),
            orderbook: take(raw_rest.orderbook, FeedChannel::Orderbook),
            ohlcv: take(raw_rest.ohlcv, FeedChannel::Ohlcv),
        };
        if rest.is_empty() {
            return Err(format!(
                "feed `{id}` is a `rest` feed with no usable `rest.*` template"
            ));
        }
    } else if kind == FeedKind::Rest {
        return Err(format!(
            "feed `{id}` is a `rest` feed with no `rest` templates"
        ));
    }

    let mut headers: Vec<(String, String)> = Vec::new();
    for (name, value) in raw.headers.into_iter().flatten() {
        let name = name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        if !is_header_name(&name) {
            // The name is safe to log; the value never is.
            return Err(format!("feed `{id}` has an invalid header name `{name}`"));
        }
        if !is_header_value(&value) {
            return Err(format!("feed `{id}` header `{name}` has an invalid value"));
        }
        headers.push((name, value));
    }

    // `None` stays `None`: absent means "use each channel's local cadence".
    let poll_ms = raw.poll_ms.map(|requested| {
        crate::data::local_feed::clamp_poll_ms(Some(requested), DEFAULT_FEED_POLL_MS)
    });
    let label = raw
        .label
        .map(|label| label.trim().chars().take(MAX_LABEL_LEN).collect::<String>())
        .filter(|label| !label.is_empty())
        .unwrap_or_else(|| id.clone());

    Ok(FeedSpec {
        id,
        label,
        kind,
        url,
        channels,
        poll_ms,
        rest,
        headers,
    })
}

// ---------------------------------------------------------------------------
// Template expansion
// ---------------------------------------------------------------------------

/// Values a REST template may interpolate.
#[derive(Clone, Copy, Debug)]
pub struct TemplateVars<'a> {
    pub exchange: &'a str,
    pub symbol: &'a str,
    pub timeframe: &'a str,
    pub limit: u32,
}

/// Expand a REST template, percent-encoding every interpolated value.
///
/// Unknown placeholders are left untouched so a typo in the feed file shows up in the
/// request URL (and therefore in the venue's error) instead of silently becoming an
/// empty string. Values are encoded because a FinTer symbol contains `/` and `:`.
pub fn expand_template(template: &str, vars: &TemplateVars<'_>) -> String {
    template
        .replace("{exchange}", &urlencoding::encode(vars.exchange))
        .replace("{symbol}", &urlencoding::encode(vars.symbol))
        .replace("{timeframe}", &urlencoding::encode(vars.timeframe))
        .replace("{limit}", &vars.limit.to_string())
}

// ---------------------------------------------------------------------------
// Small validators
// ---------------------------------------------------------------------------

fn is_slug(id: &str) -> bool {
    if id.is_empty() || id.len() > MAX_ID_LEN {
        return false;
    }
    let mut chars = id.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let last = id.chars().next_back().unwrap_or(first);
    if !first.is_ascii_alphanumeric() || !last.is_ascii_alphanumeric() {
        return false;
    }
    id.chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn url_scheme(url: &str) -> Option<&str> {
    let (scheme, _) = url.split_once("://")?;
    let scheme = scheme.trim();
    if scheme.is_empty() {
        return None;
    }
    Some(scheme)
}

fn is_header_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn is_header_value(value: &str) -> bool {
    // Mirrors what HTTP allows in a field value: printable ASCII plus tab, and no CR
    // or LF (a value with a newline is a request-splitting attempt).
    value.chars().all(|c| c == '\t' || (' '..='~').contains(&c))
}

/// Keep a logged value short and free of control characters.
fn truncate_for_log(value: &str) -> String {
    value.chars().filter(|c| !c.is_control()).take(40).collect()
}

// ---------------------------------------------------------------------------
// Unit tests — pure: no filesystem, no network, no real config dir
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_json(extra: &str) -> String {
        format!(
            r#"{{"feeds":[{{"id":"my-feed","label":"My Aggregator","kind":"ws","url":"wss://feed.example/stream","channels":["ticker","trades","orderbook","ohlcv"]{extra}}}]}}"#
        )
    }

    #[test]
    fn a_valid_ws_feed_is_accepted() {
        let registry = parse_registry(&feed_json(""));
        assert_eq!(registry.feeds().len(), 1);
        let feed = registry.get("my-feed").expect("feed");
        assert_eq!(feed.label, "My Aggregator");
        assert_eq!(feed.kind, FeedKind::Ws);
        assert_eq!(feed.url, "wss://feed.example/stream");
        assert_eq!(feed.channels, FeedChannel::ALL.to_vec());
        assert!(feed.speaks(FeedChannel::Orderbook));
        assert!(feed.speaks(FeedChannel::Trades));
        // Nothing declared a cadence: each channel keeps the local one.
        assert_eq!(feed.poll_ms, None);
        assert_eq!(
            feed.interval_for(FeedChannel::Ticker),
            Duration::from_millis(crate::data::local_feed::DEFAULT_TICKER_POLL_MS)
        );
        assert_eq!(
            feed.interval_for(FeedChannel::Ohlcv),
            Duration::from_millis(crate::data::local_feed::DEFAULT_KLINE_POLL_MS)
        );
        assert!(feed.header_pairs().is_empty());
    }

    #[test]
    fn ids_must_be_unique_slugs() {
        let registry = parse_registry(
            r#"{"feeds":[
                {"id":"My Feed","kind":"ws","url":"wss://a.example/x","channels":["ticker"]},
                {"id":"","kind":"ws","url":"wss://b.example/x","channels":["ticker"]},
                {"id":"-leading","kind":"ws","url":"wss://c.example/x","channels":["ticker"]},
                {"id":"ok-feed","kind":"ws","url":"wss://d.example/x","channels":["ticker"]},
                {"id":"ok-feed","kind":"ws","url":"wss://e.example/x","channels":["ticker"]}
            ]}"#,
        );
        let ids: Vec<&str> = registry
            .feeds()
            .iter()
            .map(|feed| feed.id.as_str())
            .collect();
        assert_eq!(ids, vec!["ok-feed"], "only the single valid slug survives");
    }

    #[test]
    fn kind_scheme_and_templates_are_validated() {
        let registry = parse_registry(
            r#"{"feeds":[
                {"id":"bad-kind","kind":"udp","url":"wss://a.example/x","channels":["ticker"]},
                {"id":"ws-http","kind":"ws","url":"https://a.example/x","channels":["ticker"]},
                {"id":"rest-ws","kind":"rest","url":"wss://a.example/x","channels":["ticker"],
                 "rest":{"ticker":"https://a.example/t"}},
                {"id":"rest-no-templates","kind":"rest","url":"http://a.example/x","channels":["ticker"]},
                {"id":"rest-bad-template","kind":"rest","url":"http://a.example/x","channels":["ticker"],
                 "rest":{"ticker":"ftp://a.example/t"}},
                {"id":"no-url","kind":"ws","url":"","channels":["ticker"]},
                {"id":"good-rest","kind":"rest","url":"https://a.example/base","channels":["ticker","ohlcv"],
                 "rest":{"ticker":"https://a.example/t?ex={exchange}","ohlcv":"https://a.example/c"}}
            ]}"#,
        );
        let ids: Vec<&str> = registry
            .feeds()
            .iter()
            .map(|feed| feed.id.as_str())
            .collect();
        assert_eq!(ids, vec!["good-rest"]);
        let feed = registry.get("good-rest").expect("feed");
        assert_eq!(feed.kind, FeedKind::Rest);
        assert_eq!(
            feed.rest.ticker.as_deref(),
            Some("https://a.example/t?ex={exchange}")
        );
        assert!(feed.rest.trades.is_none());
    }

    #[test]
    fn channels_must_be_a_non_empty_known_subset() {
        let registry = parse_registry(
            r#"{"feeds":[
                {"id":"no-channels","kind":"ws","url":"wss://a.example/x","channels":[]},
                {"id":"unknown-only","kind":"ws","url":"wss://b.example/x","channels":["news","funding"]},
                {"id":"mixed","kind":"ws","url":"wss://c.example/x","channels":["ticker","news","kline","ticker"]}
            ]}"#,
        );
        assert_eq!(registry.feeds().len(), 1);
        let feed = registry.get("mixed").expect("feed");
        // `kline` is an alias of ohlcv, duplicates collapse, `news` is dropped.
        assert_eq!(feed.channels, vec![FeedChannel::Ticker, FeedChannel::Ohlcv]);
    }

    #[test]
    fn poll_cadence_is_clamped() {
        let slow = parse_registry(&feed_json(r#","poll_ms":10"#));
        assert_eq!(slow.get("my-feed").unwrap().poll_ms, Some(250));
        let huge = parse_registry(&feed_json(r#","poll_ms":99999999"#));
        assert_eq!(huge.get("my-feed").unwrap().poll_ms, Some(300_000));
        let fine = parse_registry(&feed_json(r#","poll_ms":5000"#));
        let feed = fine.get("my-feed").expect("feed");
        assert_eq!(feed.poll_ms, Some(5_000));
        // A declared cadence applies to every channel of the feed.
        assert_eq!(
            feed.interval_for(FeedChannel::Orderbook),
            Duration::from_millis(5_000)
        );
    }

    #[test]
    fn header_values_never_reach_debug_output() {
        let registry = parse_registry(&feed_json(
            r#","headers":{"Authorization":"Bearer super-secret-token","X-Api-Key":"another-secret"}"#,
        ));
        let feed = registry.get("my-feed").expect("feed");
        assert_eq!(feed.header_pairs().len(), 2);

        let debugged = format!("{feed:?}");
        assert!(
            !debugged.contains("super-secret-token") && !debugged.contains("another-secret"),
            "a header value must never be printed: {debugged}"
        );
        assert!(debugged.contains(REDACTED));
        // The name stays visible: operators need to know which header is set.
        assert!(debugged.contains("Authorization"));

        // The registry itself must not leak through its own Debug either.
        let registry_debug = format!("{registry:?}");
        assert!(!registry_debug.contains("super-secret-token"));
    }

    #[test]
    fn a_header_with_a_newline_is_rejected() {
        let registry = parse_registry(&feed_json(
            r#","headers":{"Authorization":"Bearer injected\r\nX-Evil: 1"}"#,
        ));
        assert!(registry.is_empty(), "request-splitting values are refused");
    }

    #[test]
    fn the_absent_or_unparseable_file_yields_an_empty_registry() {
        assert!(parse_registry("").is_empty());
        assert!(parse_registry("not json").is_empty());
        assert!(parse_registry("[]").is_empty());
        assert!(parse_registry("{}").is_empty());
        assert!(parse_registry(r#"{"feeds":[]}"#).is_empty());
    }

    #[test]
    fn the_default_must_name_a_usable_feed() {
        let registry = parse_registry(
            r#"{"default":"my-feed","feeds":[
                {"id":"my-feed","kind":"ws","url":"wss://feed.example/stream","channels":["ticker"]}
            ]}"#,
        );
        assert_eq!(registry.default_id(), Some("my-feed"));

        // A default that names a skipped entry resolves to nothing rather than to a
        // broken source.
        let broken = parse_registry(
            r#"{"default":"nope","feeds":[
                {"id":"real","kind":"ws","url":"wss://feed.example/stream","channels":["ticker"]}
            ]}"#,
        );
        assert_eq!(broken.default_id(), None);
    }

    #[test]
    fn an_entry_that_is_not_an_object_is_skipped() {
        let registry = parse_registry(
            r#"{"feeds":["nope",42,{"id":"real","kind":"ws","url":"wss://a.example/x","channels":["ticker"]}]}"#,
        );
        assert_eq!(registry.feeds().len(), 1);
        assert_eq!(registry.feeds()[0].id, "real");
    }

    #[test]
    fn templates_expand_and_encode_their_values() {
        let vars = TemplateVars {
            exchange: "binance",
            symbol: "BTC/USDT:USDT",
            timeframe: "1m",
            limit: 500,
        };
        let url = expand_template(
            "https://feed.example/c?ex={exchange}&sym={symbol}&tf={timeframe}&n={limit}",
            &vars,
        );
        assert_eq!(
            url,
            "https://feed.example/c?ex=binance&sym=BTC%2FUSDT%3AUSDT&tf=1m&n=500"
        );
        // Unknown placeholders stay visible so a typo fails loudly on the venue side.
        assert_eq!(
            expand_template("https://feed.example/{nope}", &vars),
            "https://feed.example/{nope}"
        );
    }

    #[test]
    fn feed_ids_carry_the_default_and_the_registry_lookup() {
        // The id is a slug, so lookups are exact and whitespace-tolerant.
        let registry = parse_registry(&feed_json(""));
        assert!(registry.get(" my-feed ").is_some());
        assert!(registry.get("other").is_none());
        assert_eq!(registry.default_id(), None);
    }

    #[test]
    fn a_market_source_id_resolves_through_the_default() {
        let registry = parse_registry(
            r#"{"default":"my-feed","feeds":[
                {"id":"my-feed","kind":"ws","url":"wss://feed.example/stream","channels":["ticker"]},
                {"id":"second","kind":"rest","url":"https://feed.example/t","channels":["trades"],
                 "rest":{"trades":"https://feed.example/trades?ex={exchange}&sym={symbol}"}}
            ]}"#,
        );
        // `FINTER_MARKET_SOURCE=feed` carries no id; it means the file's default.
        assert_eq!(
            registry.resolve("").map(|feed| feed.id.as_str()),
            Some("my-feed")
        );
        assert_eq!(
            registry.resolve("  ").map(|feed| feed.id.as_str()),
            Some("my-feed")
        );
        assert_eq!(
            registry.resolve("second").map(|feed| feed.id.as_str()),
            Some("second")
        );
        // An unknown id stays unknown: the bridge reports it instead of guessing.
        assert!(registry.resolve("missing").is_none());
    }
}
