//! Declared custom data feeds — any vendor, any dialect.
//!
//! The market-data bridge has two sources: unauthenticated ccxt polling
//! ([`crate::data::local_market`]) and this one. A declared feed is not a vendor at
//! all: an operator points FinTer at a socket or a REST endpoint in
//! `~/.config/finter/feeds.json` (override with [`FEEDS_FILE_ENV`]) and names the
//! dialect it speaks with [`FeedSpec::format`]. [`crate::data::normalize`] decodes
//! that dialect — FinTer's own frames, ccxt JSON, Polygon, Databento, or a
//! [`PayloadFormat::Mapped`] document written by the operator — into the canonical
//! shapes the panes consume, so every pane renders it exactly like the venue. See
//! [`crate::data::feed_stream`] for the provider and `README.md` for the contracts.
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
//! # A feed may publish its own universe
//!
//! An entry may name the `venue` it serves, the `product` family it carries, the
//! `symbols` it can answer for and the `asset_class` of that family. Absent, every one of
//! them keeps the older behaviour: the pane's `exchange` stays the market's identity and
//! the venue's catalog decides the products and symbols. Declared, they are the feed's
//! own universe — what the pane popup offers and what the runtime spells its requests
//! with ([`FeedSpec::venue_for`]) — so a Polygon-equity or Databento-futures feed is
//! never offered Binance `BTC/USDT`.
//!
//! # Headers are secrets
//!
//! `headers` exists so a feed can carry a bearer token. Values are therefore never
//! logged and never reach a `Debug`/`Display` output: [`FeedSpec`] implements `Debug`
//! by hand and prints every value as [`REDACTED`]. Header *names* are safe to log.
//!
//! # A vendor key does not belong in this file
//!
//! A feed that has to authenticate gets its key from the encrypted credential store
//! instead: [`crate::data::feed_keys`] files it under `feed:<id>` in
//! `api_providers.json` and composes the header the format wants (`apikey` for Polygon,
//! `Authorization: Basic` for Databento, `X-API-KEY` otherwise), so such a feed needs no
//! `headers` entry at all and the key never reaches `feeds.json`. A declared header still
//! wins, which is the migration path: a feed that already carries a plaintext `apikey`
//! keeps working verbatim — every reader here leaves it in the file untouched, and moving
//! it into the store is an explicit user action on the settings page, never a silent
//! rewrite.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use serde::Deserialize;
use tracing::{debug, info, warn};

use crate::data::normalize::{Mapping, PayloadFormat, polygon};
use crate::data::products::{AssetClass, MarketType};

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

/// Cadence the feed transport falls back to, in milliseconds.
///
/// This is *not* the cadence of a `rest` feed that omits `poll_ms`: an absent cadence
/// leaves each channel on [`FeedChannel::default_poll_ms`], the same interval the local
/// ccxt pollers use, which is what [`FeedSpec::interval_for`] does. The constant is
/// reached in exactly two places — the reconnect backoff base for a `ws` feed, and the
/// value a declared `poll_ms: 0` clamps to — so it cannot silently re-time a feed the
/// operator did configure.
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
/// and [`expand_template`] does the substitution with percent-encoding. `{symbol}` is
/// how the feed's vendor spells the pair ([`FeedSpec::vendor_symbol`]), never the
/// pane's spelling, so one `symbol` key describes the endpoint and its payloads alike.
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
    /// The wire format the endpoint speaks. `Native` when the key is absent, which
    /// is what every feed written before formats existed declared implicitly.
    pub format: PayloadFormat,
    /// Vendor-symbol template (`X:{symbol}`, `{exchange}:{symbol}`). `None` means the
    /// format's own default: the pane symbol, or Polygon's `X:` namespace.
    pub symbol: Option<String>,
    /// Pane timeframe → vendor timeframe (`{"1m":"1","1h":"60"}`). Absent passes the
    /// pane's timeframe through unchanged.
    pub timeframe: BTreeMap<String, String>,
    /// Decoder paths the entry declared, on any format.
    ///
    /// Only [`PayloadFormat::Mapped`] consults them at decode time. On every other
    /// format the mapping is carried exactly as the operator wrote it — the load says
    /// once that it is not used for decoding — so an edit through the app round-trips
    /// the key instead of deleting it from the file.
    pub mapping: Option<Mapping>,
    /// Vendor dataset a subscribe frame names (Databento's `GLBX.MDP3`).
    pub dataset: Option<String>,
    /// The venue this feed serves, when it names one.
    ///
    /// Absent keeps the older behaviour: the pane's `exchange` is the market's identity,
    /// and the feed merely carries its transport. Declared, it is what the pane header
    /// says and what `{exchange}` interpolates, so the label cannot claim a venue the
    /// data does not come from.
    pub venue: Option<String>,
    /// The product family this feed carries, when it names one.
    ///
    /// It is the same [`MarketType`] vocabulary the venue matrix uses, so one product
    /// taxonomy covers both sources; the popup's `Type` section shows this alone rather
    /// than the venue's matrix.
    pub product: Option<MarketType>,
    /// Asset class of that family. `None` means the vendor's default (`crypto`), which is
    /// what an entry written before the key existed declares implicitly.
    pub asset_class: Option<AssetClass>,
    /// The instruments this feed can serve, as the operator wrote them.
    ///
    /// The `symbol` template still decides the vendor spelling; this list decides which
    /// pane symbols exist at all, so a pane pointed at an instrument the feed does not
    /// carry says so instead of showing another instrument's data.
    pub symbols: Vec<String>,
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

    /// The vendor's spelling of the pane's symbol.
    ///
    /// A declared `symbol` template wins (`X:{symbol}`, `{exchange}-{symbol}`); with
    /// none, Polygon implies its `X:` crypto namespace and every other format uses
    /// the pane symbol verbatim, which is what ccxt speaks. A feed with no `symbol` key
    /// therefore resolves to the pane symbol exactly as it did before the key existed.
    ///
    /// This is the one spelling the feed uses for the pair: the decoders and the
    /// subscribe frames take it from here, and a REST template's `{symbol}` is
    /// interpolated with it, so `X:BTC-USD` is what a Polygon endpoint is asked for.
    pub fn vendor_symbol(&self, exchange: &str, symbol: &str) -> String {
        match self
            .symbol
            .as_deref()
            .map(str::trim)
            .filter(|template| !template.is_empty())
        {
            Some(template) => template
                .replace("{symbol}", symbol)
                .replace("{exchange}", exchange),
            None => match self.format {
                PayloadFormat::Polygon => polygon::default_vendor_symbol(symbol),
                _ => symbol.to_string(),
            },
        }
    }

    /// The venue this feed serves, defaulting to the pane's own `exchange`.
    ///
    /// This is the single place the declared universe overrides the pane: `{exchange}`
    /// interpolation, product inference and the pane header all read it, so a feed that
    /// names `databento-glbx` is never described as Binance while serving Databento.
    pub fn venue_for<'a>(&'a self, pane_exchange: &'a str) -> &'a str {
        self.venue.as_deref().unwrap_or(pane_exchange)
    }

    /// The asset class of [`FeedSpec::product`], defaulting to the vendor's (`crypto`).
    pub fn asset_class(&self) -> AssetClass {
        self.asset_class.unwrap_or_default()
    }

    /// Whether `symbol` is one of the instruments this feed declares.
    ///
    /// `true` when the entry declares no list: a feed that names no symbols serves
    /// whatever the pane asks for, exactly as it did before the key existed.
    pub fn serves_symbol(&self, symbol: &str) -> bool {
        if self.symbols.is_empty() {
            return true;
        }
        let symbol = symbol.trim();
        self.symbols
            .iter()
            .any(|declared| declared.eq_ignore_ascii_case(symbol))
    }

    /// The vendor's timeframe word for one of the pane's.
    ///
    /// A feed that names its own vocabulary (`{"1m":"1"}`) gets it; otherwise the
    /// pane's timeframe is passed through, which is what the native contract wants.
    pub fn vendor_timeframe<'a>(&'a self, timeframe: &'a str) -> &'a str {
        self.timeframe
            .get(timeframe)
            .map(String::as_str)
            .unwrap_or(timeframe)
    }

    /// The API key header, if the feed declares one.
    ///
    /// The value is a secret: it may be interpolated into a request or an in-band
    /// auth frame, never printed.
    pub(crate) fn apikey(&self) -> Option<&str> {
        self.headers
            .iter()
            .find(|(name, _)| name.trim().eq_ignore_ascii_case("apikey"))
            .map(|(_, value)| value.as_str())
            .filter(|value| !value.trim().is_empty())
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
            .field("format", &self.format)
            .field("symbol", &self.symbol)
            .field("timeframe", &self.timeframe)
            .field("venue", &self.venue)
            .field("product", &self.product)
            .field("asset_class", &self.asset_class)
            .field("symbols", &self.symbols)
            .field("mapping", &self.mapping)
            .field("dataset", &self.dataset)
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
    /// A bare `feed` (no id) means "whatever the file declares as `default`", so an
    /// empty id must not be read as a missing feed. Panes always name a concrete
    /// `feed:<id>`; the fallback is for a hand-written entry and for the `default` key.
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

/// Process-wide registry, read once at startup and swapped on reload.
///
/// A snapshot behind an `Arc` rather than a plain `OnceLock`: the settings page can
/// add or remove a feed while panes are streaming, and a feed list that changed under
/// a running poller may only produce reconnects. A caller takes a snapshot and keeps
/// it for as long as it is using it — a running provider therefore stays on the feed
/// it started with, while the next bridge start sees the new list.
pub fn registry() -> Arc<FeedRegistry> {
    cells()
        .read()
        .unwrap_or_else(|err| err.into_inner())
        .clone()
}

fn cells() -> &'static RwLock<Arc<FeedRegistry>> {
    static REGISTRY: OnceLock<RwLock<Arc<FeedRegistry>>> = OnceLock::new();
    REGISTRY.get_or_init(|| RwLock::new(Arc::new(load_registry(&config_path()))))
}

/// Re-read the feed file, publish the result and return it.
///
/// Called after [`add_feed`] / [`remove_feed`] and by the settings page's refresh, so
/// the in-memory list never disagrees with the file on disk.
pub fn reload() -> Arc<FeedRegistry> {
    let fresh = Arc::new(load_registry(&config_path()));
    *cells().write().unwrap_or_else(|err| err.into_inner()) = Arc::clone(&fresh);
    fresh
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

// ---------------------------------------------------------------------------
// Editing the file
// ---------------------------------------------------------------------------

/// One feed the settings page is asking to add or change.
///
/// Deliberately not `Debug`: [`FeedDraft::headers`] carries the same secrets a
/// [`FeedSpec`] does, and a derived `Debug` would print them the first time somebody
/// logged the form state.
#[derive(Clone, Default)]
pub struct FeedDraft {
    pub label: String,
    pub kind: Option<FeedKind>,
    pub url: String,
    pub channels: Vec<FeedChannel>,
    pub poll_ms: Option<u64>,
    pub headers: Vec<(String, String)>,
    /// Per-channel REST endpoints. An empty slot falls back to [`FeedDraft::url`] for a
    /// `rest` feed and is simply absent for a `ws` feed, which is what the form offered
    /// before a feed could name a different host or path per channel.
    pub rest: RestTemplates,
    /// Wire format the endpoint speaks.
    pub format: PayloadFormat,
    /// Vendor-symbol template, or empty for the format's default.
    pub symbol: String,
    /// Pane timeframe → vendor timeframe, carried through an edit unchanged.
    pub timeframe: BTreeMap<String, String>,
    /// Decoder paths as the entry declares them.
    ///
    /// Only [`PayloadFormat::Mapped`] decodes through them, but a mapping the file
    /// carries on any other format is written back unchanged, so an edit through the
    /// app cannot delete it.
    pub mapping: Option<Mapping>,
    /// Vendor dataset, carried through an edit unchanged.
    pub dataset: String,
    /// The venue this feed serves, or empty to keep the pane's `exchange`.
    pub venue: String,
    /// The product family it carries, or `None` to keep the venue's matrix.
    pub product: Option<MarketType>,
    /// Asset class of that family, or `None` for the vendor's default.
    pub asset_class: Option<AssetClass>,
    /// The instruments it can serve, in order. Empty keeps the venue's catalog.
    pub symbols: Vec<String>,
}

/// Add a feed to the file, validate the result and publish it.
///
/// The write is a read-modify-write of the *whole* document, so anything FinTer does
/// not own — other feeds, a `rest` block somebody hand-edited, keys from a newer
/// version of this file — is preserved byte-for-byte as JSON. Nothing is written
/// unless the resulting document validates and contains the new feed, and a file that
/// does not parse is never overwritten: losing an operator's feeds to a typo in the
/// editor would be worse than refusing to save.
pub fn add_feed(draft: &FeedDraft) -> Result<FeedSpec, String> {
    let path = config_path();
    let mut document = read_document(&path)?;

    let id = unique_id(&document, slugify(&draft.label));
    let entry = feed_entry(draft, &id, serde_json::Map::new());
    // Validate the entry on its own first, so a bad form reports the registry's own
    // reason instead of "the document did not contain your feed".
    let spec = validate_feed(&entry)?;

    let object = document
        .as_object_mut()
        .ok_or_else(|| format!("{} is not a JSON object", path.display()))?;
    let feeds = object
        .entry("feeds".to_string())
        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
    match feeds {
        serde_json::Value::Array(entries) => entries.push(entry),
        other => {
            return Err(format!(
                "`feeds` in {} is not an array (found {})",
                path.display(),
                json_kind(other)
            ));
        }
    }

    write_document(&path, &document)?;
    let registry = reload();
    if registry.get(&spec.id).is_none() {
        return Err(format!(
            "feed `{}` did not survive validation; check `{}`",
            spec.id,
            path.display()
        ));
    }
    info!(
        "feeds: added `{}` ({} {}) to {}",
        spec.id,
        spec.kind.as_str(),
        spec.url,
        path.display()
    );
    Ok(spec)
}

/// The keys FinTer owns in a feed entry.
///
/// Everything else in the object — a field from a newer build, an operator's own
/// annotation — is preserved on every write, so editing a feed through the app never
/// deletes what the file's owner put there. Owned keys are removed before the draft's
/// values go in, so clearing a field (headers, an override, the cadence) really clears
/// it instead of leaving the previous value behind.
const OWNED_KEYS: [&str; 17] = [
    "id",
    "label",
    "kind",
    "url",
    "channels",
    "poll_ms",
    "rest",
    "headers",
    "format",
    "symbol",
    "timeframe",
    "mapping",
    "dataset",
    "venue",
    "product",
    "asset_class",
    "symbols",
];

/// Build the entry FinTer owns for `draft`, keeping every key it does not.
fn feed_entry(
    draft: &FeedDraft,
    id: &str,
    mut base: serde_json::Map<String, serde_json::Value>,
) -> serde_json::Value {
    // A mapping on a format that does not decode one is still the operator's text, and
    // the form only speaks for a `mapped` feed: keep whatever the entry already
    // declared so an edit cannot delete it.
    let carried_mapping = if draft.format.needs_mapping() {
        None
    } else {
        base.get("mapping").cloned()
    };
    for key in OWNED_KEYS {
        base.remove(key);
    }
    let kind = draft.kind.unwrap_or(FeedKind::Ws);
    base.insert("id".into(), serde_json::Value::String(id.to_string()));
    base.insert(
        "label".into(),
        serde_json::Value::String(draft.label.trim().to_string()),
    );
    base.insert(
        "kind".into(),
        serde_json::Value::String(kind.as_str().to_string()),
    );
    base.insert(
        "url".into(),
        serde_json::Value::String(draft.url.trim().to_string()),
    );
    base.insert(
        "channels".into(),
        serde_json::Value::Array(
            draft
                .channels
                .iter()
                .map(|channel| serde_json::Value::String(channel.as_str().to_string()))
                .collect(),
        ),
    );
    if let Some(poll_ms) = draft.poll_ms {
        base.insert("poll_ms".into(), serde_json::Value::from(poll_ms));
    }
    // Only written when it says something: a `native` feed keeps the file it had, and
    // an absent key means the same thing on the way back in.
    if draft.format != PayloadFormat::Native {
        base.insert(
            "format".into(),
            serde_json::Value::String(draft.format.as_str().to_string()),
        );
    }
    let symbol = draft.symbol.trim();
    if !symbol.is_empty() {
        base.insert(
            "symbol".into(),
            serde_json::Value::String(symbol.to_string()),
        );
    }
    if !draft.timeframe.is_empty() {
        base.insert(
            "timeframe".into(),
            serde_json::Value::Object(
                draft
                    .timeframe
                    .iter()
                    .map(|(pane, vendor)| (pane.clone(), serde_json::Value::String(vendor.clone())))
                    .collect(),
            ),
        );
    }
    // Written whenever the entry has one — on any format. A `mapped` feed takes the
    // draft's value (a cleared mapping is a cleared key); on any other format the
    // decoder ignores it, so the value the file declared is written back as it was read.
    let written_mapping = draft
        .mapping
        .as_ref()
        .and_then(|mapping| serde_json::to_value(mapping).ok())
        .or(carried_mapping);
    if let Some(mapping) = written_mapping {
        base.insert("mapping".into(), mapping);
    }
    let dataset = draft.dataset.trim();
    if !dataset.is_empty() {
        base.insert(
            "dataset".into(),
            serde_json::Value::String(dataset.to_string()),
        );
    }
    // The declared universe. Each key is written only when the form says something, so
    // clearing a field really clears it (the key is gone again, and absent means the
    // older behaviour) and a feed written before these keys existed keeps its file.
    let venue = draft.venue.trim();
    if !venue.is_empty() {
        base.insert(
            "venue".into(),
            serde_json::Value::String(venue.to_ascii_lowercase()),
        );
    }
    if let Some(product) = draft.product {
        base.insert(
            "product".into(),
            serde_json::Value::String(product.as_str().to_string()),
        );
    }
    if let Some(class) = draft.asset_class.filter(|class| !class.is_crypto()) {
        base.insert(
            "asset_class".into(),
            serde_json::Value::String(class.as_str().to_string()),
        );
    }
    let symbols: Vec<serde_json::Value> = draft
        .symbols
        .iter()
        .map(|symbol| symbol.trim())
        .filter(|symbol| !symbol.is_empty())
        .map(|symbol| serde_json::Value::String(symbol.to_string()))
        .collect();
    if !symbols.is_empty() {
        base.insert("symbols".into(), serde_json::Value::Array(symbols));
    }
    let templates = rest_block(draft, kind);
    if !templates.is_empty() {
        base.insert("rest".into(), serde_json::Value::Object(templates));
    }
    let headers: serde_json::Map<String, serde_json::Value> = draft
        .headers
        .iter()
        .filter(|(name, _)| !name.trim().is_empty())
        .map(|(name, value)| {
            (
                name.trim().to_string(),
                serde_json::Value::String(value.clone()),
            )
        })
        .collect();
    if !headers.is_empty() {
        base.insert("headers".into(), serde_json::Value::Object(headers));
    }
    serde_json::Value::Object(base)
}

/// The `rest` block for a draft: an override wins, and a `rest` feed falls back to the
/// single URL for every channel it ticked.
///
/// That fallback is what keeps the one-URL form working unchanged, while an operator who
/// needs a different host or path per channel gets exactly the endpoints they typed. A
/// `ws` feed only ever carries the overrides it was given — its socket is the stream, and
/// `rest.ohlcv` is the one template it can still use, for chart history.
fn rest_block(draft: &FeedDraft, kind: FeedKind) -> serde_json::Map<String, serde_json::Value> {
    let mut templates = serde_json::Map::new();
    for channel in &draft.channels {
        let template = draft
            .rest
            .for_channel(*channel)
            .map(str::trim)
            .filter(|template| !template.is_empty())
            .or_else(|| (kind == FeedKind::Rest).then(|| draft.url.trim()))
            .filter(|template| !template.is_empty());
        if let Some(template) = template {
            templates.insert(
                channel.template_key().to_string(),
                serde_json::Value::String(template.to_string()),
            );
        }
    }
    templates
}

/// Change an existing feed in place and publish the result.
///
/// The id is the file's own and never changes: it is what `marketSource`, `default` and
/// every log line already name. Everything else the form holds replaces what was there,
/// keys FinTer does not own are preserved (see [`OWNED_KEYS`]), and the whole document is
/// read-modify-written so other feeds and their unknown keys survive an edit.
pub fn update_feed(id: &str, draft: &FeedDraft) -> Result<FeedSpec, String> {
    let id = id.trim();
    if id.is_empty() {
        return Err("no feed id given".to_string());
    }
    let path = config_path();
    let mut document = read_document(&path)?;

    let entries = document
        .get_mut("feeds")
        .and_then(|feeds| feeds.as_array_mut())
        .ok_or_else(|| format!("{} has no `feeds` array", path.display()))?;
    let position = entries
        .iter()
        .position(|entry| {
            entry
                .get("id")
                .and_then(|value| value.as_str())
                .is_some_and(|candidate| candidate.trim().eq_ignore_ascii_case(id))
        })
        .ok_or_else(|| format!("feed `{id}` is not in {}", path.display()))?;

    // The id as the file spells it stays the entry's id, so a hand-written
    // `"id": "Desk"` is not silently rewritten by an edit of its label.
    let file_id = entries[position]
        .get("id")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(id)
        .to_string();
    let base = match entries[position].clone() {
        serde_json::Value::Object(map) => map,
        _ => serde_json::Map::new(),
    };
    let entry = feed_entry(draft, &file_id, base);
    let spec = validate_feed(&entry)?;
    entries[position] = entry;

    write_document(&path, &document)?;
    let registry = reload();
    if registry.get(&spec.id).is_none() {
        return Err(format!(
            "feed `{}` did not survive validation; check `{}`",
            spec.id,
            path.display()
        ));
    }
    info!(
        "feeds: updated `{}` ({} {}) in {}",
        spec.id,
        spec.kind.as_str(),
        spec.url,
        path.display()
    );
    Ok(spec)
}

/// Remove a feed from the file and publish the result.
///
/// Returns whether anything was removed. A `default` that named the removed feed is
/// dropped with it, otherwise a bare `feed` source would resolve to a feed that no longer
/// exists.
pub fn remove_feed(id: &str) -> Result<bool, String> {
    let id = id.trim();
    if id.is_empty() {
        return Err("no feed id given".to_string());
    }
    let path = config_path();
    let mut document = read_document(&path)?;

    let Some(entries) = document
        .get_mut("feeds")
        .and_then(|feeds| feeds.as_array_mut())
    else {
        return Ok(false);
    };
    let before = entries.len();
    entries.retain(|entry| {
        !entry
            .get("id")
            .and_then(|value| value.as_str())
            .is_some_and(|candidate| candidate.trim().eq_ignore_ascii_case(id))
    });
    let removed = entries.len() != before;
    if !removed {
        return Ok(false);
    }

    let names_removed = document
        .get("default")
        .and_then(|value| value.as_str())
        .is_some_and(|default| default.trim().eq_ignore_ascii_case(id));
    if names_removed && let Some(object) = document.as_object_mut() {
        object.remove("default");
    }

    write_document(&path, &document)?;
    reload();
    info!("feeds: removed `{id}` from {}", path.display());
    Ok(true)
}

/// Read the feed document, treating an absent file as an empty one.
fn read_document(path: &Path) -> Result<serde_json::Value, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(value @ serde_json::Value::Object(_)) => Ok(value),
            Ok(_) => Err(format!(
                "{} is not a JSON object; fix it before adding a feed here",
                path.display()
            )),
            Err(err) => Err(format!(
                "{} is not valid JSON ({err}); fix it before adding a feed here",
                path.display()
            )),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok(serde_json::Value::Object(serde_json::Map::new()))
        }
        Err(err) => Err(format!("could not read {}: {err}", path.display())),
    }
}

/// Write the document through a sibling temp file and a rename.
///
/// A feed file holds header secrets, so the temp file is created with owner-only
/// permissions before anything is written into it, and a crash mid-write leaves the
/// previous file intact rather than a truncated one.
fn write_document(path: &Path, document: &serde_json::Value) -> Result<(), String> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("could not create {}: {err}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(document)
        .map_err(|err| format!("could not serialise the feed file: {err}"))?;
    let temp = path.with_extension("json.tmp");
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temp)
            .map_err(|err| format!("could not write {}: {err}", temp.display()))?;
        use std::io::Write;
        file.write_all(text.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|err| format!("could not write {}: {err}", temp.display()))?;
    }
    std::fs::rename(&temp, path).map_err(|err| {
        let _ = std::fs::remove_file(&temp);
        format!("could not replace {}: {err}", path.display())
    })
}

/// Slug a label into a feed id, the same way the validator will read it back.
fn slugify(label: &str) -> String {
    let mut slug = String::new();
    for ch in label.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
        if slug.len() >= MAX_ID_LEN {
            break;
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "feed".to_string()
    } else {
        slug
    }
}

/// First free id for `base`, so two feeds with the same label can coexist.
fn unique_id(document: &serde_json::Value, base: String) -> String {
    let taken: HashSet<String> = document
        .get("feeds")
        .and_then(|feeds| feeds.as_array())
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry.get("id").and_then(|id| id.as_str()))
                .map(|id| id.trim().to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    if !taken.contains(&base) {
        return base;
    }
    for suffix in 2..1000 {
        let candidate = format!("{base}-{suffix}");
        if !taken.contains(&candidate) {
            return candidate;
        }
    }
    base
}

fn json_kind(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "a boolean",
        serde_json::Value::Number(_) => "a number",
        serde_json::Value::String(_) => "a string",
        serde_json::Value::Array(_) => "an array",
        serde_json::Value::Object(_) => "an object",
    }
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
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    symbol: Option<String>,
    #[serde(default)]
    timeframe: Option<BTreeMap<String, String>>,
    /// Kept as a raw value so an unusable mapping reports *why* instead of a serde
    /// error that repeats the payload.
    #[serde(default)]
    mapping: Option<serde_json::Value>,
    #[serde(default)]
    dataset: Option<String>,
    /// The venue this feed serves. Absent keeps the pane's `exchange`.
    #[serde(default)]
    venue: Option<String>,
    /// The product family it carries, in the catalog's own vocabulary.
    #[serde(default)]
    product: Option<String>,
    /// Asset class of that family (`crypto` when absent).
    #[serde(default)]
    asset_class: Option<String>,
    /// The instruments it can serve, as written.
    #[serde(default)]
    symbols: Option<Vec<String>>,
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

    // An unknown format is a reason to skip *this* entry, never a reason to stop
    // reading the file: the other feeds are somebody else's working configuration.
    let format = match raw
        .format
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        None => PayloadFormat::Native,
        Some(value) => PayloadFormat::parse(value).ok_or_else(|| {
            format!(
                "`format` must be one of {} , got `{}`",
                PayloadFormat::ALL
                    .iter()
                    .map(|format| format.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                truncate_for_log(value)
            )
        })?,
    };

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

    // A `mapping` describes a `mapped` feed. On any other format the decoder never
    // consults it, but the operator's key is kept anyway: the settings form writes the
    // whole entry back, so a mapping dropped here would be deleted from their file by
    // the next edit. One warning on load says it is declared but not in use.
    let mut mapping: Option<Mapping> = None;
    if let Some(raw_mapping) = raw.mapping {
        match serde_json::from_value::<Mapping>(raw_mapping) {
            Ok(parsed) if parsed.is_empty() && format.needs_mapping() => {
                return Err(format!(
                    "feed `{id}` is `mapped` but its `mapping` sets no path"
                ));
            }
            Ok(parsed) => {
                if !format.needs_mapping() {
                    warn!(
                        "feeds: feed `{id}` declares a `mapping` on format `{}`; keeping it \
                         and ignoring it when decoding",
                        format.as_str()
                    );
                }
                mapping = Some(parsed);
            }
            Err(err) if format.needs_mapping() => {
                return Err(format!("feed `{id}` has an unusable `mapping` ({err})"));
            }
            Err(err) => {
                // Nothing typed to keep it in, so only a mapping no decoder would ever
                // have read is lost — and the operator is told which entry it was.
                warn!("feeds: feed `{id}` declares an unusable `mapping` ({err}); ignoring it");
            }
        }
    }
    if format.needs_mapping() && mapping.is_none() {
        return Err(format!(
            "feed `{id}` is `mapped` but has no `mapping` object describing the vendor"
        ));
    }

    let symbol = raw
        .symbol
        .as_deref()
        .map(str::trim)
        .filter(|template| !template.is_empty())
        .map(|template| {
            template
                .chars()
                .filter(|c| !c.is_control())
                .take(120)
                .collect::<String>()
        });
    let timeframe: BTreeMap<String, String> = raw
        .timeframe
        .unwrap_or_default()
        .into_iter()
        .map(|(pane, vendor)| (pane.trim().to_string(), vendor.trim().to_string()))
        .filter(|(pane, vendor)| !pane.is_empty() && !vendor.is_empty())
        .collect();
    let dataset = raw
        .dataset
        .as_deref()
        .map(str::trim)
        .filter(|dataset| !dataset.is_empty())
        .map(str::to_string);

    // The universe, when the entry publishes one. Each key is either a usable value or a
    // reason to skip the entry — a typo in `product` must not silently leave a feed on the
    // venue's matrix, which is the whole point of declaring one.
    let venue = raw
        .venue
        .as_deref()
        .map(str::trim)
        .filter(|venue| !venue.is_empty())
        .map(|venue| {
            if is_venue_id(venue) {
                Ok(venue.to_ascii_lowercase())
            } else {
                Err(format!(
                    "feed `{id}` has an unusable `venue` `{}`: expected a venue id such as \
                     `binance` or `databento-glbx` ([a-z0-9._-])",
                    truncate_for_log(venue)
                ))
            }
        })
        .transpose()?;
    let product = raw
        .product
        .as_deref()
        .map(str::trim)
        .filter(|product| !product.is_empty())
        .map(|product| {
            MarketType::from_str(product).ok_or_else(|| {
                format!(
                    "feed `{id}` declares `product` `{}`, which is not one of {}",
                    truncate_for_log(product),
                    MarketType::ALL
                        .iter()
                        .map(|product| product.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
        })
        .transpose()?;
    let asset_class = raw
        .asset_class
        .as_deref()
        .map(str::trim)
        .filter(|class| !class.is_empty())
        .map(|class| {
            AssetClass::from_str(class).ok_or_else(|| {
                format!(
                    "feed `{id}` declares `asset_class` `{}`, which is not one of {}",
                    truncate_for_log(class),
                    AssetClass::ALL
                        .iter()
                        .map(|class| class.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
        })
        .transpose()?;
    let mut symbols: Vec<String> = Vec::new();
    for symbol in raw.symbols.into_iter().flatten() {
        let symbol = symbol.trim();
        if symbol.is_empty() {
            return Err(format!(
                "feed `{id}` declares an empty entry in `symbols`; remove it or name the \
                 instrument"
            ));
        }
        if let Some(duplicate) = symbols
            .iter()
            .find(|known| known.eq_ignore_ascii_case(symbol))
        {
            return Err(format!(
                "feed `{id}` declares `{symbol}` twice in `symbols` (also as `{duplicate}`)"
            ));
        }
        symbols.push(symbol.to_string());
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
        format,
        symbol,
        timeframe,
        mapping,
        dataset,
        venue,
        product,
        asset_class,
        symbols,
        headers,
    })
}

// ---------------------------------------------------------------------------
// Template expansion
// ---------------------------------------------------------------------------

/// Values a REST template may interpolate.
///
/// `symbol` is the *vendor's* spelling of the pair ([`FeedSpec::vendor_symbol`]), the
/// same string the decoders and the subscribe frames use, so `{symbol}` cannot mean one
/// market in a URL and another in the payload it returns.
///
/// `apikey` is a credential: it may be interpolated into a URL because that is how
/// several vendors authenticate a REST call, and it is `Debug`-redacted here so a
/// template-expansion bug cannot print it.
#[derive(Clone, Copy)]
pub struct TemplateVars<'a> {
    pub exchange: &'a str,
    pub symbol: &'a str,
    pub timeframe: &'a str,
    pub limit: u32,
    pub apikey: Option<&'a str>,
}

impl std::fmt::Debug for TemplateVars<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TemplateVars")
            .field("exchange", &self.exchange)
            .field("symbol", &self.symbol)
            .field("timeframe", &self.timeframe)
            .field("limit", &self.limit)
            .field("apikey", &self.apikey.map(|_| REDACTED))
            .finish()
    }
}

/// Expand a REST template, percent-encoding every interpolated value.
///
/// Unknown placeholders are left untouched so a typo in the feed file shows up in the
/// request URL (and therefore in the venue's error) instead of silently becoming an
/// empty string. Values are encoded because a vendor symbol contains `/` and `:`
/// (`X:BTC-USD` becomes `X%3ABTC-USD`).
pub fn expand_template(template: &str, vars: &TemplateVars<'_>) -> String {
    // `{apikey}` becomes an empty string when the feed declares no key: a URL ending in
    // `?apikey=` makes the vendor's own error name the missing credential, while a
    // literal `{apikey}` would be a malformed request nobody can diagnose.
    template
        .replace("{exchange}", &urlencoding::encode(vars.exchange))
        .replace("{symbol}", &urlencoding::encode(vars.symbol))
        .replace("{timeframe}", &urlencoding::encode(vars.timeframe))
        .replace("{limit}", &vars.limit.to_string())
        .replace(
            "{apikey}",
            &urlencoding::encode(vars.apikey.unwrap_or_default()),
        )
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

/// A venue id: lowercase alphanumerics plus `.`, `_` and `-`.
///
/// Deliberately looser than [`is_slug`]: a feed may name a vendor venue (`databento-glbx`)
/// that no adapter in this build declares, and it may carry the adapter's own dotted
/// suffix. It is still an id, not a sentence: no spaces, no path, no `{placeholder}`.
fn is_venue_id(venue: &str) -> bool {
    if venue.is_empty() || venue.len() > MAX_ID_LEN {
        return false;
    }
    let first = venue.chars().next().unwrap_or(' ');
    let last = venue.chars().next_back().unwrap_or(first);
    first.is_ascii_alphanumeric()
        && last.is_ascii_alphanumeric()
        && venue
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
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

/// Point the process feed registry at a throwaway file for the duration of `body`.
///
/// Test-only, and the only way a test may set [`FEEDS_FILE_ENV`]: the variable and the
/// in-memory registry are process-wide, so every caller serialises on one lock and both
/// are restored before returning. Lives here rather than in the test module because the
/// settings tests also need a declared feed to resolve a `feed:<id>` preference.
#[cfg(test)]
pub(crate) fn with_test_feeds_file<T>(body: impl FnOnce(&Path) -> T) -> T {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    // The shared guard, not a lock of this module's own: the registry is read by the
    // `local_market` preference tests and written by the settings tests, and a private
    // lock here would not exclude either of them.
    let guard = crate::data::test_support::market_globals();
    let unique = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("finter-feeds-{}-{unique}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("feeds.json");

    let previous = std::env::var(FEEDS_FILE_ENV).ok();
    // SAFETY: the lock above keeps every other test that touches this variable out,
    // and the guard restores it before the lock is released.
    unsafe { std::env::set_var(FEEDS_FILE_ENV, &path) };
    let result = body(&path);
    match previous {
        Some(value) => unsafe { std::env::set_var(FEEDS_FILE_ENV, value) },
        None => unsafe { std::env::remove_var(FEEDS_FILE_ENV) },
    }
    // Leave the process registry pointed at the real (usually absent) file again.
    reload();
    let _ = std::fs::remove_dir_all(&dir);
    drop(guard);
    result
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
            apikey: None,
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
        // A bare `feed` carries no id; it means the file's default.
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

    // -- editing the file ---------------------------------------------------
    //
    // These tests write a real file, but only through `FINTER_FEEDS_FILE`, and they
    // serialise on a mutex because the variable and the registry are process-wide.

    /// Shorthand for the shared helper: one lock, one restored environment.
    fn with_feeds_file<T>(body: impl FnOnce(&Path) -> T) -> T {
        with_test_feeds_file(body)
    }

    fn draft(label: &str, url: &str) -> FeedDraft {
        FeedDraft {
            label: label.to_string(),
            kind: Some(FeedKind::Ws),
            url: url.to_string(),
            channels: FeedChannel::ALL.to_vec(),
            poll_ms: None,
            headers: Vec::new(),
            rest: RestTemplates::default(),
            format: PayloadFormat::Native,
            symbol: String::new(),
            timeframe: BTreeMap::new(),
            mapping: None,
            dataset: String::new(),
            venue: String::new(),
            product: None,
            asset_class: None,
            symbols: Vec::new(),
        }
    }

    #[test]
    fn adding_a_feed_writes_it_and_reloads_the_registry() {
        with_feeds_file(|path| {
            let spec =
                add_feed(&draft("My Aggregator", "wss://feed.example/stream")).expect("feed saved");
            assert_eq!(spec.id, "my-aggregator");
            assert!(path.exists(), "the file must exist after a save");
            // In memory without a manual reload, and from disk.
            assert_eq!(
                registry()
                    .resolve("my-aggregator")
                    .map(|feed| feed.label.clone()),
                Some("My Aggregator".to_string())
            );
            let on_disk = std::fs::read_to_string(path).expect("file");
            assert!(on_disk.contains("my-aggregator"));

            assert!(remove_feed("my-aggregator").expect("removed"));
            assert!(reload().resolve("my-aggregator").is_none());
            // Removing a feed that is not there is a no-op, not an error.
            assert!(!remove_feed("my-aggregator").expect("no-op"));
        });
    }

    /// Requirement: a feed may publish its own universe, and an entry that does not is
    /// read exactly as it was before the keys existed.
    #[test]
    fn a_declared_universe_round_trips_through_the_file() {
        with_feeds_file(|path| {
            let mut universe = draft("Vendor", "wss://feed.example/stream");
            universe.venue = "databento-glbx".to_string();
            universe.product = Some(MarketType::Future);
            universe.asset_class = Some(AssetClass::Commodity);
            universe.symbols = vec!["ES/USD".to_string(), "NQ/USD".to_string()];
            universe.timeframe = BTreeMap::from([
                ("1m".to_string(), "1".to_string()),
                ("1h".to_string(), "60".to_string()),
            ]);
            let saved = add_feed(&universe).expect("feed saved");

            let on_disk = std::fs::read_to_string(path).expect("file");
            assert!(
                on_disk.contains(r#""venue": "databento-glbx""#),
                "{on_disk}"
            );
            assert!(on_disk.contains(r#""product": "future""#), "{on_disk}");
            assert!(
                on_disk.contains(r#""asset_class": "commodity""#),
                "{on_disk}"
            );
            assert!(on_disk.contains(r#""symbols""#), "{on_disk}");
            assert!(
                on_disk.contains(r#""ES/USD""#) && on_disk.contains(r#""NQ/USD""#),
                "{on_disk}"
            );

            // Read back through the registry, and through the accessors the panes use.
            assert_eq!(saved.venue.as_deref(), Some("databento-glbx"));
            assert_eq!(saved.product, Some(MarketType::Future));
            assert_eq!(saved.asset_class(), AssetClass::Commodity);
            assert_eq!(saved.symbols, vec!["ES/USD", "NQ/USD"]);
            assert!(saved.serves_symbol("nq/usd"), "case-insensitive");
            assert!(!saved.serves_symbol("BTC/USDT"));
            // The single accessor the runtime reads: the declared venue, else the pane's.
            assert_eq!(saved.venue_for("binance"), "databento-glbx");

            // An edit through the app carries them unchanged.
            let mut edited = universe.clone();
            edited.label = "Vendor renamed".to_string();
            let updated = update_feed(&saved.id, &edited).expect("feed updated");
            assert_eq!(updated.venue.as_deref(), Some("databento-glbx"));
            assert_eq!(updated.product, Some(MarketType::Future));
            assert_eq!(updated.symbols, vec!["ES/USD", "NQ/USD"]);
        });
    }

    #[test]
    fn a_feed_without_a_universe_writes_no_universe_key() {
        with_feeds_file(|path| {
            let saved = add_feed(&draft("Plain", "wss://feed.example/stream")).expect("feed saved");
            assert_eq!(saved.venue, None);
            assert_eq!(saved.product, None);
            assert_eq!(saved.asset_class(), AssetClass::Crypto);
            assert!(saved.symbols.is_empty());
            // Absent means "the pane and the venue decide", so nothing is invented for a
            // feed that never declared a universe.
            assert!(saved.serves_symbol("ANY/USDT"));
            assert_eq!(saved.venue_for("binance"), "binance");
            let on_disk = std::fs::read_to_string(path).expect("file");
            for key in ["venue", "product", "asset_class", "symbols"] {
                assert!(
                    !on_disk.contains(key),
                    "`{key}` must not be written: {on_disk}"
                );
            }
        });
    }

    #[test]
    fn an_unusable_universe_is_refused_with_a_reason() {
        with_feeds_file(|_| {
            let rejected = |mut draft: FeedDraft| -> String {
                draft.label = "Bad".to_string();
                match add_feed(&draft) {
                    Ok(spec) => panic!("`{}` should have been refused", spec.id),
                    Err(reason) => reason,
                }
            };

            // An unknown product is a reason to skip *this* entry, naming the vocabulary.
            let mut unknown = draft("Bad", "wss://feed.example/stream");
            unknown.product = None;
            let mut entry = feed_entry(&unknown, "bad", serde_json::Map::new());
            entry["product"] = serde_json::json!("perpetual-swap");
            let reason = validate_feed(&entry).expect_err("an unknown product is refused");
            assert!(reason.contains("perpetual-swap"), "{reason}");
            assert!(reason.contains("spot, swap, future"), "{reason}");

            // An empty or unusable venue id is refused rather than silently ignored.
            for venue in ["", "not a venue", "databento glbx", ".hidden"] {
                let mut bad = draft("Bad", "wss://feed.example/stream");
                bad.venue = venue.to_string();
                if venue.is_empty() {
                    // An empty field means "no declared venue", which is the older
                    // behaviour rather than an error.
                    add_feed(&bad).expect("empty venue is simply absent");
                    continue;
                }
                let reason = rejected(bad);
                assert!(reason.contains("venue"), "`{venue}`: {reason}");
            }

            // A symbol written twice is refused: the list is a universe, not a bag.
            let mut duplicate = draft("Bad", "wss://feed.example/stream");
            duplicate.symbols = vec!["BTC/USDT".to_string(), "btc/usdt".to_string()];
            let reason = rejected(duplicate);
            assert!(reason.contains("twice"), "{reason}");

            // An unknown asset class names the class vocabulary.
            let mut bad_class = draft("Bad", "wss://feed.example/stream");
            bad_class.product = Some(MarketType::Spot);
            let mut entry = feed_entry(&bad_class, "bad", serde_json::Map::new());
            entry["asset_class"] = serde_json::json!("weather");
            let reason = validate_feed(&entry).expect_err("an unknown asset class is refused");
            assert!(reason.contains("weather"), "{reason}");
            assert!(reason.contains("equity"), "{reason}");
        });
    }

    #[test]
    fn a_second_feed_with_the_same_label_gets_its_own_id() {
        with_feeds_file(|_| {
            let first = add_feed(&draft("Desk feed", "wss://a.example/stream")).expect("first");
            let second = add_feed(&draft("Desk feed", "wss://b.example/stream")).expect("second");
            assert_eq!(first.id, "desk-feed");
            assert_eq!(second.id, "desk-feed-2");
            assert_eq!(registry().feeds().len(), 2);
        });
    }

    #[test]
    fn a_write_preserves_what_finter_does_not_own() {
        with_feeds_file(|path| {
            // A hand-written entry that does not validate, an unknown top-level key
            // and a `rest` block on somebody else's feed: all of it must survive.
            let original = r#"{
                "default": "legacy",
                "comment": "hand-written",
                "feeds": [
                    {"id": "legacy", "kind": "carrier-pigeon", "url": "pigeon://coop"},
                    {"id": "desk", "kind": "rest", "url": "https://desk.example",
                     "rest": {"ticker": "https://desk.example/t?ex={exchange}&sym={symbol}"},
                     "channels": ["ticker"], "poll_ms": 1500}
                ]
            }"#;
            std::fs::write(path, original).expect("seed file");

            add_feed(&draft("Added", "wss://added.example/stream")).expect("added");

            let written: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(path).expect("file")).expect("json");
            assert_eq!(written["comment"], "hand-written");
            assert_eq!(written["default"], "legacy");
            let feeds = written["feeds"].as_array().expect("array");
            assert_eq!(feeds.len(), 3, "nothing was dropped");
            assert_eq!(feeds[0]["id"], "legacy");
            assert_eq!(
                feeds[1]["rest"]["ticker"],
                "https://desk.example/t?ex={exchange}&sym={symbol}"
            );
            assert_eq!(feeds[2]["id"], "added");
            // The registry still skips the invalid entry rather than failing the file.
            assert_eq!(registry().feeds().len(), 2);
        });
    }

    #[test]
    fn a_bad_form_is_rejected_with_the_registrys_own_reason_and_nothing_is_written() {
        with_feeds_file(|path| {
            // A `ws` feed with an http URL is the registry's own complaint.
            let err = add_feed(&draft("Wrong scheme", "https://feed.example/stream"))
                .expect_err("rejected");
            assert!(err.contains("scheme"), "unexpected message: {err}");
            assert!(!path.exists(), "a rejected form must not create the file");

            let mut empty = draft("No channels", "wss://feed.example/stream");
            empty.channels.clear();
            let err = add_feed(&empty).expect_err("rejected");
            assert!(
                err.contains("no usable channel"),
                "unexpected message: {err}"
            );

            // An empty draft has no URL: the registry says so, and still writes
            // nothing.
            let blank = FeedDraft::default();
            let err = add_feed(&blank).expect_err("rejected");
            assert!(err.contains("no `url`"), "unexpected message: {err}");
        });
    }

    #[test]
    fn per_channel_endpoints_round_trip_and_expand_one_per_channel() {
        with_feeds_file(|path| {
            // Three different hosts and paths: the "any source" case the one-URL form
            // could not express.
            let mut rest = draft("Mixed hosts", "https://feed.example/ticker");
            rest.kind = Some(FeedKind::Rest);
            rest.channels = FeedChannel::ALL.to_vec();
            rest.rest = RestTemplates {
                ticker: Some("https://one.example/t?ex={exchange}&sym={symbol}".to_string()),
                trades: None,
                orderbook: Some("https://two.example:8443/depth?sym={symbol}".to_string()),
                ohlcv: Some("https://three.example/h?tf={timeframe}&n={limit}".to_string()),
            };
            let spec = add_feed(&rest).expect("saved");
            assert_eq!(
                spec.rest.for_channel(FeedChannel::Orderbook),
                Some("https://two.example:8443/depth?sym={symbol}")
            );
            // A channel without an override keeps the single URL, so the form still means
            // "this endpoint for everything I ticked unless I said otherwise".
            assert_eq!(
                spec.rest.for_channel(FeedChannel::Trades),
                Some("https://feed.example/ticker")
            );

            // Back from disk, expanded the way the transport expands it.
            let loaded = registry();
            let reloaded = loaded.resolve("mixed-hosts").expect("from disk");
            assert_eq!(
                reloaded.rest.for_channel(FeedChannel::Ticker),
                Some("https://one.example/t?ex={exchange}&sym={symbol}")
            );
            let vars = TemplateVars {
                exchange: "binance",
                symbol: "BTC/USDT",
                timeframe: "1m",
                limit: 500,
                apikey: None,
            };
            assert_eq!(
                expand_template(
                    reloaded
                        .rest
                        .for_channel(FeedChannel::Ohlcv)
                        .expect("ohlcv"),
                    &vars
                ),
                "https://three.example/h?tf=1m&n=500"
            );
            assert_eq!(
                expand_template(
                    reloaded
                        .rest
                        .for_channel(FeedChannel::Orderbook)
                        .expect("book"),
                    &vars
                ),
                "https://two.example:8443/depth?sym=BTC%2FUSDT"
            );

            // The written document holds the fallback for the ticked channel that had no
            // override, so a `rest` feed is never short a template.
            let written: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(path).expect("file")).expect("json");
            assert_eq!(
                written["feeds"][0]["rest"]["trades"],
                "https://feed.example/ticker"
            );
        });
    }

    #[test]
    fn an_edit_rewrites_the_feed_in_place_and_keeps_what_it_does_not_own() {
        with_feeds_file(|path| {
            let original = r#"{
                "comment": "hand-written",
                "feeds": [
                    {"id": "desk", "label": "Desk", "kind": "rest", "url": "https://old.example",
                     "channels": ["ticker"], "rest": {"ticker": "https://old.example/t"},
                     "poll_ms": 1500, "note": "keep me"},
                    {"id": "other", "kind": "ws", "url": "wss://other.example/s",
                     "channels": ["trades"]}
                ]
            }"#;
            std::fs::write(path, original).expect("seed file");

            let mut edit = draft("Trading desk", "https://new.example/ticker");
            edit.kind = Some(FeedKind::Rest);
            edit.channels = vec![FeedChannel::Ticker, FeedChannel::Ohlcv];
            edit.poll_ms = None;
            edit.rest = RestTemplates {
                ticker: Some("https://new.example/t".to_string()),
                ohlcv: Some("https://new.example/h".to_string()),
                ..RestTemplates::default()
            };
            let spec = update_feed("desk", &edit).expect("updated");
            assert_eq!(spec.id, "desk", "the id is the file's and never changes");
            assert_eq!(spec.label, "Trading desk");
            assert_eq!(
                spec.rest.for_channel(FeedChannel::Ohlcv),
                Some("https://new.example/h")
            );

            let written: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(path).expect("file")).expect("json");
            assert_eq!(written["comment"], "hand-written");
            let feeds = written["feeds"].as_array().expect("array");
            assert_eq!(feeds.len(), 2, "the other feed is untouched");
            assert_eq!(feeds[0]["id"], "desk");
            assert_eq!(feeds[0]["label"], "Trading desk");
            assert_eq!(feeds[0]["url"], "https://new.example/ticker");
            // A key FinTer does not own survives an edit, exactly like an add.
            assert_eq!(feeds[0]["note"], "keep me");
            // A cleared cadence is cleared, not left behind from the previous entry.
            assert!(feeds[0].get("poll_ms").is_none() || feeds[0]["poll_ms"].is_null());
            assert_eq!(feeds[1]["id"], "other");
            assert_eq!(feeds[1]["url"], "wss://other.example/s");
        });
    }

    #[test]
    fn a_mapping_on_a_non_mapped_format_survives_an_edit() {
        with_feeds_file(|path| {
            // The regression: a `mapping` on a `native` feed was dropped on load and
            // then deleted from the operator's file by the next in-app save.
            let original = r#"{
                "feeds": [
                    {"id": "native", "label": "Native desk feed", "kind": "ws",
                     "url": "wss://feed.example/stream", "channels": ["ticker", "trades"],
                     "mapping": {"rows": "data", "price": "last", "note": "kept by hand"}}
                ]
            }"#;
            std::fs::write(path, original).expect("seed file");

            // Loading keeps it, so the registry can report what the file declares.
            let loaded = reload();
            let declared = loaded.get("native").expect("feed");
            assert_eq!(declared.format, PayloadFormat::Native);
            let mapping = declared.mapping.as_ref().expect("mapping kept on load");
            assert_eq!(mapping.rows.as_deref(), Some("data"));
            assert_eq!(mapping.price.as_deref(), Some("last"));

            // An edit keeps it in the file, even though the form has no mapping field
            // for a `native` feed: the entry is written back as it was read.
            let mut edit = draft("Native desk feed", "wss://feed.example/stream");
            edit.channels = vec![FeedChannel::Ticker, FeedChannel::Trades];
            let updated = update_feed("native", &edit).expect("updated");
            assert_eq!(
                updated
                    .mapping
                    .as_ref()
                    .and_then(|mapping| mapping.rows.as_deref()),
                Some("data")
            );

            let written: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(path).expect("file")).expect("json");
            let mapping = &written["feeds"][0]["mapping"];
            assert_eq!(mapping["rows"], "data");
            assert_eq!(mapping["price"], "last");
            // Including a key this build does not know: the raw object round-trips.
            assert_eq!(mapping["note"], "kept by hand");
            assert_eq!(written["feeds"][0]["label"], "Native desk feed");
            assert_eq!(
                written["feeds"][0]["channels"],
                serde_json::json!(["ticker", "trades"])
            );
        });
    }

    #[test]
    fn any_host_is_accepted_and_the_wrong_scheme_is_not() {
        with_feeds_file(|_| {
            // Two feeds on one host, and a plain-http endpoint: nothing may assume a
            // vendor, a subdomain or TLS.
            let first = add_feed(&draft("Alpha", "wss://same.example/one")).expect("saved");
            assert_eq!(first.id, "alpha");
            let second = add_feed(&{
                let mut feed = draft("Beta", "ws://same.example/two");
                feed.channels = vec![FeedChannel::Trades];
                feed
            })
            .expect("ws feed on the same host");
            assert_eq!(second.id, "beta");
            let third = add_feed(&{
                let mut feed = draft("Gamma", "http://127.0.0.1:9000/ticker");
                feed.kind = Some(FeedKind::Rest);
                feed.channels = vec![FeedChannel::Ticker];
                feed
            })
            .expect("plain-http REST feed");
            assert_eq!(third.id, "gamma");

            // A socket URL is not a REST endpoint.
            let wrong = add_feed(&{
                let mut feed = draft("Wrong", "wss://same.example/socket");
                feed.kind = Some(FeedKind::Rest);
                feed.channels = vec![FeedChannel::Ticker];
                feed
            });
            assert!(
                wrong.is_err(),
                "rest feed with a ws scheme must be rejected"
            );

            // A duplicate label is not a duplicate id: the second gets its own.
            let again = add_feed(&draft("Alpha", "wss://same.example/three")).expect("saved");
            assert_ne!(again.id, "alpha");
            // Nothing was partially written by the rejections.
            assert_eq!(registry().feeds().len(), 4);
        });
    }

    #[test]
    fn a_rest_feed_saved_from_one_url_is_polled_per_channel() {
        with_feeds_file(|_| {
            let mut rest = draft("Polled feed", "https://feed.example/envelope");
            rest.kind = Some(FeedKind::Rest);
            rest.channels = vec![FeedChannel::Ticker, FeedChannel::Ohlcv];
            rest.poll_ms = Some(1_500);
            let spec = add_feed(&rest).expect("rest feed saved");
            assert_eq!(spec.kind, FeedKind::Rest);
            assert_eq!(spec.poll_ms, Some(1_500));
            // Only the ticked channels got a template.
            assert!(spec.rest.ticker.is_some());
            assert!(spec.rest.ohlcv.is_some());
            assert!(spec.rest.trades.is_none());
        });
    }

    #[test]
    fn header_values_are_written_but_never_printed() {
        with_feeds_file(|path| {
            let mut secret = draft("Secret feed", "wss://feed.example/stream");
            secret.headers = vec![("Authorization".to_string(), "Bearer s3cret".to_string())];
            let spec = add_feed(&secret).expect("saved");
            assert_eq!(spec.header_pairs().len(), 1);
            let printed = format!("{spec:?}");
            assert!(printed.contains("Authorization"));
            assert!(!printed.contains("s3cret"), "a header value reached Debug");
            let on_disk = std::fs::read_to_string(path).expect("file");
            assert!(
                on_disk.contains("Bearer s3cret"),
                "the value must be stored"
            );
        });
    }

    #[test]
    fn a_slug_is_short_lowercase_and_never_empty() {
        assert_eq!(slugify("My Aggregator"), "my-aggregator");
        assert_eq!(slugify("  --Desk__Feed--  "), "desk-feed");
        assert_eq!(slugify("!!!"), "feed");
        assert_eq!(slugify(&"x".repeat(200)).len(), MAX_ID_LEN);
    }
}
