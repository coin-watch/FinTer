//! Runtime registry of every market-data source a pane can be pointed at.
//!
//! A pane's market data comes from exactly one of two things, and both are sources:
//!
//! - a **venue**, reached through ccxt (socket where this build has an adapter, REST
//!   polling otherwise) — [`crate::data::local_market`];
//! - a **declared feed**, an endpoint the operator named in `feeds.json` —
//!   [`crate::data::feed_sources`].
//!
//! Before this module the pane settings popup knew one of those: a hardcoded list of
//! venue ids, with a nine-entry literal as its "fallback". A declared feed could not be
//! selected at all, so `BridgeConfig::source` — which has always understood
//! `MarketSource::Feed` — was unreachable from the UI.
//!
//! # One persisted spelling
//!
//! A pane's choice is stored under the `source` key as
//! `"venue:<adapter_id>"` / `"feed:<feed_id>"` ([`MarketSourceId::as_str`]). Layouts
//! written before the key existed carry only `exchange`, so
//! [`MarketSourceId::from_pane_config`] reads that as `Venue(..)` when `source` is
//! absent: every existing layout keeps loading and behaving exactly as it did.
//!
//! # A feed is a transport, not a venue
//!
//! Selecting a feed does not clear `exchange`, `symbol` or `market_type`: the feed still
//! needs the exchange to spell the pair (`FeedSpec::vendor_symbol(exchange, symbol)`),
//! and the product family still classifies the pane. That is why the popup keeps the
//! Exchange section visible under a feed.
//!
//! # Capabilities are declared, never inferred from a name
//!
//! [`SourceCapabilities`] is what a source actually serves: its channels, whether it has
//! a history path, its products, its interval vocabulary, its cadence and its payload
//! dialect. A venue advertises the product matrix in [`crate::data::products`] and its
//! channels are the four the shared bridge serves; a feed advertises exactly the
//! channels, timeframe map and cadence its `feeds.json` entry declares. Nothing here
//! guesses from an id, so a pane pointed at a feed that does not speak `ohlcv` can say
//! so instead of spinning forever.
//!
//! [`sources`] reads [`crate::data::feed_sources::registry`] on every call, so a feed
//! added, edited or removed on the settings page shows up in the popup immediately
//! ([`crate::data::feed_sources::reload`] is what publishes it).

use serde_json::{Map, Value};

use crate::data::feed_sources::{self, FeedChannel, FeedSpec};
use crate::data::local_market::MarketSource;
use crate::data::normalize::PayloadFormat;
use crate::data::products::{self, MarketType};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Config key a pane persists its source under.
pub const SOURCE_KEY: &str = "source";

/// Legacy config key: the venue a pane reads, and still the key a feed needs to spell
/// its symbol. Never dropped when `source` is written.
pub const LEGACY_EXCHANGE_KEY: &str = "exchange";

/// Prefix of a persisted venue source.
pub const VENUE_PREFIX: &str = "venue:";

/// Prefix of a persisted feed source.
pub const FEED_PREFIX: &str = "feed:";

/// The interval vocabulary a venue serves, shared by the chart toolbar and the pane
/// Timeframe section so the two can never offer different lists.
pub const TIMEFRAMES: &[&str] = &[
    "1s", "1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "6h", "8h", "12h", "1d", "1w", "1M",
];

// ---------------------------------------------------------------------------
// Source id
// ---------------------------------------------------------------------------

/// A market-data source, as a pane persists it.
///
/// `Venue` is an adapter id of a venue this build can open (`binanceusdm`, `okx`);
/// `Feed` is the id of an entry [`crate::data::feed_sources`] validated.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MarketSourceId {
    /// A venue, read through ccxt.
    Venue(String),
    /// A declared feed, by id.
    Feed(String),
}

impl MarketSourceId {
    /// A venue source.
    ///
    /// Trimmed and case-folded, the same spelling [`MarketSourceId::parse`] accepts, so a
    /// menu selection and a saved layout always agree.
    pub fn venue(id: impl Into<String>) -> Self {
        MarketSourceId::Venue(id.into().trim().to_ascii_lowercase())
    }

    /// A feed source, trimmed and case-folded like [`MarketSourceId::venue`].
    pub fn feed(id: impl Into<String>) -> Self {
        MarketSourceId::Feed(id.into().trim().to_ascii_lowercase())
    }

    /// Parse a persisted spelling (`venue:<id>` / `feed:<id>`).
    ///
    /// Returns `None` for anything else — a bare `binance`, an unknown prefix, or an
    /// empty id — because a source that does not name a venue or a feed cannot be
    /// honoured. The caller decides what an unreadable value means; it is never
    /// silently rewritten here.
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if let Some(venue) = raw.strip_prefix(VENUE_PREFIX) {
            let venue = venue.trim();
            if venue.is_empty() {
                return None;
            }
            return Some(MarketSourceId::Venue(venue.to_ascii_lowercase()));
        }
        if let Some(feed) = raw.strip_prefix(FEED_PREFIX) {
            let feed = feed.trim();
            if feed.is_empty() {
                return None;
            }
            // Feed ids are slugs, so the case fold cannot lose information the
            // validator accepted.
            return Some(MarketSourceId::Feed(feed.to_ascii_lowercase()));
        }
        None
    }

    /// The persisted spelling.
    pub fn as_str(&self) -> String {
        match self {
            MarketSourceId::Venue(id) => format!("{VENUE_PREFIX}{id}"),
            MarketSourceId::Feed(id) => format!("{FEED_PREFIX}{id}"),
        }
    }

    /// The venue's adapter id, when this is a venue.
    pub fn venue_id(&self) -> Option<&str> {
        match self {
            MarketSourceId::Venue(id) => Some(id.as_str()),
            MarketSourceId::Feed(_) => None,
        }
    }

    /// The feed's id, when this is a feed.
    pub fn feed_id(&self) -> Option<&str> {
        match self {
            MarketSourceId::Feed(id) => Some(id.as_str()),
            MarketSourceId::Venue(_) => None,
        }
    }

    /// Whether this source is a declared feed.
    pub fn is_feed(&self) -> bool {
        matches!(self, MarketSourceId::Feed(_))
    }

    /// The source a pane's config names.
    ///
    /// `source` wins when it parses. Without it, the legacy `exchange` key is read as
    /// [`MarketSourceId::Venue`], which is what every layout written before the key
    /// existed means. A `source` that does not parse is ignored rather than guessed at:
    /// the pane keeps reading its `exchange`, and [`crate::data::pane_config`] is what
    /// refuses to write such a value in the first place.
    pub fn from_pane_config(config: &Map<String, Value>) -> Option<Self> {
        if let Some(raw) = config.get(SOURCE_KEY).and_then(Value::as_str)
            && let Some(source) = MarketSourceId::parse(raw)
        {
            return Some(source);
        }
        config
            .get(LEGACY_EXCHANGE_KEY)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|exchange| !exchange.is_empty())
            .map(|exchange| MarketSourceId::Venue(exchange.to_ascii_lowercase()))
    }

    /// A human label: the venue's display name, or the feed's own label.
    pub fn label(&self) -> String {
        match self {
            MarketSourceId::Venue(id) => products::exchange_display_name(id),
            MarketSourceId::Feed(id) => feed_sources::registry()
                .get(id)
                .map(|spec| spec.label.clone())
                .unwrap_or_else(|| id.clone()),
        }
    }
}

// ---------------------------------------------------------------------------
// Channel set
// ---------------------------------------------------------------------------

/// A bitmask over the four channels a source can serve.
///
/// The vocabulary is [`FeedChannel`]'s — the same four names the feed file, the frame
/// envelope, the bridge and the pollers already use — so "which channels" means one
/// thing everywhere and no third spelling is introduced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ChannelSet(u8);

impl ChannelSet {
    /// No channels: a module (or a source) with no bridge dependency.
    pub const EMPTY: Self = Self(0);
    /// Price updates.
    pub const TICKER: Self = Self(1 << 0);
    /// Trade prints.
    pub const TRADES: Self = Self(1 << 1);
    /// Depth snapshots.
    pub const ORDERBOOK: Self = Self(1 << 2);
    /// Candles.
    pub const OHLCV: Self = Self(1 << 3);
    /// Every channel.
    pub const ALL: Self = Self(0b1111);

    /// The bit for one channel.
    pub const fn of(channel: FeedChannel) -> Self {
        match channel {
            FeedChannel::Ticker => Self::TICKER,
            FeedChannel::Trades => Self::TRADES,
            FeedChannel::Orderbook => Self::ORDERBOOK,
            FeedChannel::Ohlcv => Self::OHLCV,
        }
    }

    /// The set of a feed's declared channels.
    pub fn from_channels(channels: &[FeedChannel]) -> Self {
        let mut set = Self::EMPTY;
        for channel in channels {
            set.insert(*channel);
        }
        set
    }

    /// This set plus `channel`.
    pub fn with(mut self, channel: FeedChannel) -> Self {
        self.insert(channel);
        self
    }

    /// Add `channel`.
    pub fn insert(&mut self, channel: FeedChannel) {
        self.0 |= Self::of(channel).0;
    }

    /// Whether `channel` is in this set.
    pub fn contains(self, channel: FeedChannel) -> bool {
        self.0 & Self::of(channel).0 != 0
    }

    /// Whether every channel in `required` is in this set.
    pub fn contains_all(self, required: Self) -> bool {
        self.0 & required.0 == required.0
    }

    /// Whether this set is empty.
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The channels in `required` this set does not have.
    pub fn missing_from(self, declared: Self) -> Self {
        Self(self.0 & !declared.0)
    }

    /// The channels in this set, in the vocabulary's order.
    pub fn names(self) -> Vec<&'static str> {
        FeedChannel::ALL
            .iter()
            .copied()
            .filter(|channel| self.contains(*channel))
            .map(FeedChannel::as_str)
            .collect()
    }

    /// The channels in this set, ready for a sentence: `ticker, trades`, or
    /// `no channels`.
    pub fn describe(self) -> String {
        if self.is_empty() {
            return "no channels".to_string();
        }
        self.names().join(", ")
    }
}

// ---------------------------------------------------------------------------
// Capabilities
// ---------------------------------------------------------------------------

/// What one source actually serves.
///
/// Filled from the declared contracts only — [`products::products_for`] for a venue,
/// [`FeedSpec`] for a feed — so a popup row and a pane's empty state are both reporting
/// the same facts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceCapabilities {
    /// Channels the source declares.
    pub channels: ChannelSet,
    /// Whether a candle history/backfill path exists.
    pub history: bool,
    /// Product families the source advertises.
    ///
    /// Venues carry the product matrix. A feed declares no product contract, so this is
    /// empty and the pane's product family keeps coming from the venue it names.
    pub products: Vec<MarketType>,
    /// Interval vocabulary, when the source declares one.
    ///
    /// `None` means "no declaration": a feed without a `timeframe` map passes the pane's
    /// own interval through verbatim, so the caller offers its standard list.
    pub timeframes: Option<Vec<String>>,
    /// Declared poll cadence, in milliseconds.
    ///
    /// Only a feed can declare one; on the venue path each channel keeps its own
    /// default cadence ([`crate::data::local_feed`]).
    pub cadence_ms: Option<u64>,
    /// Wire dialect the payloads arrive in.
    pub dialect: PayloadFormat,
}

impl SourceCapabilities {
    /// Whether this source can serve everything `required` names.
    pub fn speaks(&self, required: ChannelSet) -> bool {
        self.channels.contains_all(required)
    }
}

/// One selectable source: its id, its label and what it serves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceEntry {
    /// The persisted id.
    pub id: MarketSourceId,
    /// Menu text: a venue's display name, or a feed's declared label.
    pub label: String,
    /// What the source serves.
    pub capabilities: SourceCapabilities,
}

/// Every source a pane can be pointed at: venues first, then declared feeds.
///
/// The venue list is the compiled/loaded venue inventory
/// ([`crate::data::gateway_registry`]) — the same list the app already knows, which is
/// filtered to the exchanges this build can actually open — or, when that inventory is
/// empty, the product catalog's own ids. The hardcoded nine-entry literal this replaced
/// is gone: an id reaches this list by being supported, not by being named in a menu.
///
/// Feeds are read from [`feed_sources::registry`] on every call, so the list follows
/// [`feed_sources::reload`].
pub fn sources() -> Vec<SourceEntry> {
    let mut entries = venues();
    entries.extend(feeds());
    entries
}

/// Venue sources, in catalog/registry order.
pub fn venues() -> Vec<SourceEntry> {
    venue_ids()
        .into_iter()
        .map(|id| SourceEntry {
            label: products::exchange_display_name(&id),
            capabilities: venue_capabilities(&id),
            id: MarketSourceId::Venue(id),
        })
        .collect()
}

/// Declared feed sources, in file order.
pub fn feeds() -> Vec<SourceEntry> {
    feed_sources::registry()
        .feeds()
        .iter()
        .map(|spec| SourceEntry {
            id: MarketSourceId::Feed(spec.id.clone()),
            label: spec.label.clone(),
            capabilities: feed_capabilities(spec),
        })
        .collect()
}

/// The entry for one source, when this build can serve it now.
pub fn entry(source: &MarketSourceId) -> Option<SourceEntry> {
    match source {
        MarketSourceId::Venue(id) => Some(SourceEntry {
            id: source.clone(),
            label: products::exchange_display_name(id),
            capabilities: venue_capabilities(id),
        }),
        MarketSourceId::Feed(id) => feed_sources::registry().get(id).map(|spec| SourceEntry {
            id: source.clone(),
            label: spec.label.clone(),
            capabilities: feed_capabilities(spec),
        }),
    }
}

/// What `source` serves, or `None` when a feed it names is not declared.
pub fn capabilities(source: &MarketSourceId) -> Option<SourceCapabilities> {
    entry(source).map(|entry| entry.capabilities)
}

/// Capabilities of a venue.
///
/// Every venue is read through the same bridge ([`crate::data::bridge`]) — a socket
/// adapter where this build has one, REST polling otherwise — and that bridge serves all
/// four channels for any venue it can open. What a venue advertises beyond that comes
/// from the product matrix: its product families, and whether any of them has a
/// replay/backfill path. A venue outside the matrix therefore reports no products and no
/// guaranteed history, rather than inventing either.
pub fn venue_capabilities(venue: &str) -> SourceCapabilities {
    let venue = venue.trim();
    let rows = products::products_for(venue);
    SourceCapabilities {
        channels: ChannelSet::ALL,
        history: rows
            .iter()
            .any(|row| products::supports_history(venue, row.product)),
        products: rows.iter().map(|row| row.product).collect(),
        timeframes: Some(TIMEFRAMES.iter().map(|tf| (*tf).to_string()).collect()),
        cadence_ms: None,
        // The venue path speaks ccxt unified JSON through the bridge.
        dialect: PayloadFormat::Ccxt,
    }
}

/// Capabilities of a declared feed.
///
/// Its channels are the ones the entry declares ([`FeedSpec::speaks`] is the same
/// answer); its history path exists only when the feed both speaks candles and declares
/// a `rest.ohlcv` endpoint ([`feed_stream::fetch_history`] has nowhere to go otherwise);
/// its interval vocabulary is the `timeframe` map's keys, or `None` when the entry
/// declares none and passes the pane's interval through.
pub fn feed_capabilities(spec: &FeedSpec) -> SourceCapabilities {
    let channels = ChannelSet::from_channels(&spec.channels);
    SourceCapabilities {
        channels,
        history: channels.contains(FeedChannel::Ohlcv) && spec.rest.ohlcv.is_some(),
        products: Vec::new(),
        timeframes: if spec.timeframe.is_empty() {
            None
        } else {
            Some(ordered_timeframes(spec.timeframe.keys()))
        },
        cadence_ms: spec.poll_ms,
        dialect: spec.format,
    }
}

/// The intervals to offer for `source`.
///
/// A venue serves [`TIMEFRAMES`]; a feed offers the keys of its `timeframe` map, and —
/// when it declares none — the same standard list, because such a feed passes the pane's
/// interval through unchanged. `None` means the source is not there (a feed id that is
/// no longer declared), so there is nothing honest to offer.
pub fn timeframes(source: Option<&MarketSourceId>) -> Option<Vec<String>> {
    let standard = || TIMEFRAMES.iter().map(|tf| (*tf).to_string()).collect();
    match source {
        None => Some(standard()),
        Some(source) => match capabilities(source) {
            Some(capabilities) => Some(capabilities.timeframes.unwrap_or_else(standard)),
            None => None,
        },
    }
}

/// Why `source` cannot serve a module that requires `required`, in one sentence.
///
/// `None` means it can. This is the one reason string the popup and the pane's empty
/// state share, so a disabled row and an empty pane cannot disagree: it names the
/// channels the source declares, because "no data" without that is a mystery.
pub fn unavailable_reason(source: &MarketSourceId, required: ChannelSet) -> Option<String> {
    if required.is_empty() {
        return None;
    }
    match source {
        // The bridge serves all four channels from any venue it can open; a venue that
        // returns nothing is an empty market, not a missing capability.
        MarketSourceId::Venue(_) => None,
        MarketSourceId::Feed(id) => {
            let registry = feed_sources::registry();
            let Some(spec) = registry.get(id) else {
                return Some(format!(
                    "Feed `{id}` is not declared, so this pane has no market data. \
                     Pick another source in the pane menu."
                ));
            };
            let declared = ChannelSet::from_channels(&spec.channels);
            if declared.contains_all(required) {
                return None;
            }
            Some(format!(
                "Feed `{}` does not declare {}; it declares {}. \
                 Pick another source in the pane menu.",
                spec.label,
                required.missing_from(declared).describe(),
                declared.describe(),
            ))
        }
    }
}

/// The read-only cadence line the popup shows for the chosen source.
///
/// Only a feed declares a cadence, so only a feed gets a line: `poll_ms` when the entry
/// set one (it applies to every channel it speaks), otherwise the default cadence of the
/// channel the module consumes — which is what [`crate::data::feed_sources`] falls back
/// to, so the number shown is the number used.
pub fn cadence_readout(source: &MarketSourceId, required: ChannelSet) -> Option<String> {
    let MarketSourceId::Feed(id) = source else {
        return None;
    };
    let registry = feed_sources::registry();
    let spec = registry.get(id)?;
    if let Some(poll_ms) = spec.poll_ms {
        return Some(format!("Cadence {poll_ms} ms for every channel (declared)"));
    }
    // The module's own channel when it has one, the ticker otherwise: the fastest
    // channel a feed without a declared cadence can be polled at.
    let channel = FeedChannel::ALL
        .iter()
        .copied()
        .find(|channel| required.contains(*channel))
        .unwrap_or(FeedChannel::Ticker);
    Some(format!(
        "Cadence {} ms ({} default)",
        channel.default_poll_ms(),
        channel.as_str()
    ))
}

/// The [`MarketSource`] a pane's persisted source maps to.
///
/// No key at all keeps [`MarketSource::Auto`], which is what every legacy layout means
/// and what the process-level preference resolves; an explicit venue pins the pane to the
/// venue ([`MarketSource::Local`]) even when a feed is the process default, and a feed
/// names its id.
pub fn market_source(source: Option<&MarketSourceId>) -> MarketSource {
    match source {
        None => MarketSource::Auto,
        Some(MarketSourceId::Venue(_)) => MarketSource::Local,
        Some(MarketSourceId::Feed(id)) => MarketSource::Feed(id.clone()),
    }
}

/// The declared interval keys, in the pane's own vocabulary order.
///
/// A feed's map is a `BTreeMap`, so its natural order is alphabetical (`1h` before `1m`).
/// The popup is read by a trader, not sorted by a machine: the canonical
/// [`TIMEFRAMES`] order wins where an interval exists there, and anything the feed
/// invented afterwards keeps a stable alphabetical place.
fn ordered_timeframes<'a>(keys: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut keys: Vec<String> = keys.cloned().collect();
    keys.sort_by_key(|key| {
        let rank = TIMEFRAMES.iter().position(|tf| tf == key);
        (rank.unwrap_or(TIMEFRAMES.len()), key.clone())
    });
    keys
}

/// Venue ids a pane can be pointed at, deduplicated case-insensitively.
fn venue_ids() -> Vec<String> {
    let registry = crate::data::gateway_registry::GatewayRegistry::global().exchanges();
    let ids: Vec<String> = if registry.is_empty() {
        products::catalog_ids().map(str::to_string).collect()
    } else {
        registry
    };
    let mut seen: Vec<String> = Vec::with_capacity(ids.len());
    for id in ids {
        let id = id.trim().to_string();
        if id.is_empty() || seen.iter().any(|known| known.eq_ignore_ascii_case(&id)) {
            continue;
        }
        seen.push(id);
    }
    seen
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::feed_sources::with_test_feeds_file;

    fn config(pairs: &[(&str, &str)]) -> Map<String, Value> {
        let mut map = Map::new();
        for (key, value) in pairs {
            map.insert((*key).to_string(), Value::String((*value).to_string()));
        }
        map
    }

    fn feed_file(ohlcv: bool, timeframe: bool) -> String {
        let mut channels = vec!["ticker", "trades"];
        if ohlcv {
            channels.push("ohlcv");
        }
        let map = if timeframe {
            r#","timeframe":{"1m":"1","1h":"60"}"#
        } else {
            ""
        };
        let rest = if ohlcv {
            r#","rest":{"ohlcv":"https://feed.example/candles?symbol={symbol}&tf={timeframe}"}"#
        } else {
            ""
        };
        // A `rest` feed has to declare at least one template, so a feed without one is a
        // socket feed and is written as such.
        let kind = if ohlcv { "rest" } else { "ws" };
        let url = if ohlcv {
            "https://feed.example/{symbol}"
        } else {
            "wss://feed.example/stream"
        };
        format!(
            r#"{{"feeds":[{{"id":"desk","label":"Desk Feed","kind":"{kind}","url":"{url}","channels":[{}]{map}{rest}}}]}}"#,
            channels
                .iter()
                .map(|channel| format!("\"{channel}\""))
                .collect::<Vec<_>>()
                .join(",")
        )
    }

    // -- ids ----------------------------------------------------------------

    #[test]
    fn a_source_round_trips_through_its_persisted_spelling() {
        for source in [
            MarketSourceId::venue("binanceusdm"),
            MarketSourceId::feed("desk"),
        ] {
            assert_eq!(MarketSourceId::parse(&source.as_str()), Some(source));
        }
        assert_eq!(
            MarketSourceId::venue("BINANCE").as_str(),
            "venue:binance".to_string()
        );
        assert_eq!(
            MarketSourceId::feed("  Desk ").as_str(),
            "feed:desk".to_string()
        );
    }

    #[test]
    fn only_prefixed_ids_parse() {
        // A bare venue id is not a source id: the legacy key is read as a venue, but a
        // `source` value must say which kind it names.
        assert_eq!(MarketSourceId::parse("binance"), None);
        assert_eq!(MarketSourceId::parse("exchange:binance"), None);
        assert_eq!(MarketSourceId::parse("venue:"), None);
        assert_eq!(MarketSourceId::parse("feed:   "), None);
        assert_eq!(MarketSourceId::parse(""), None);
    }

    #[test]
    fn a_layout_without_source_reads_its_exchange_as_the_venue() {
        let legacy = config(&[("exchange", "binanceusdm"), ("symbol", "BTC/USDT:USDT")]);
        assert_eq!(
            MarketSourceId::from_pane_config(&legacy),
            Some(MarketSourceId::venue("binanceusdm"))
        );

        let explicit = config(&[("source", "feed:desk"), ("exchange", "binance")]);
        assert_eq!(
            MarketSourceId::from_pane_config(&explicit),
            Some(MarketSourceId::feed("desk"))
        );
    }

    #[test]
    fn an_unreadable_source_leaves_the_legacy_exchange_in_charge() {
        let mut pane = config(&[("exchange", "okx")]);
        pane.insert("source".into(), Value::String("binance".into()));
        assert_eq!(
            MarketSourceId::from_pane_config(&pane),
            Some(MarketSourceId::venue("okx"))
        );
        assert_eq!(
            MarketSourceId::from_pane_config(&config(&[("symbol", "BTC/USDT")])),
            None
        );
    }

    // -- channels -----------------------------------------------------------

    #[test]
    fn a_channel_set_answers_membership_and_describes_itself() {
        let set = ChannelSet::TICKER.with(FeedChannel::Trades);
        assert_eq!(
            set,
            ChannelSet::from_channels(&[FeedChannel::Trades, FeedChannel::Ticker])
        );
        assert!(set.contains(FeedChannel::Ticker));
        assert!(!set.contains(FeedChannel::Ohlcv));
        assert_eq!(set.names(), vec!["ticker", "trades"]);
        assert_eq!(set.describe(), "ticker, trades");
        assert_eq!(ChannelSet::EMPTY.describe(), "no channels");
        assert!(ChannelSet::ALL.contains_all(set));
        assert!(!set.contains_all(ChannelSet::ALL));
        assert_eq!(
            ChannelSet::ALL.missing_from(set),
            ChannelSet::ORDERBOOK.with(FeedChannel::Ohlcv)
        );
        // An empty requirement is always satisfied — and is what protects the modules
        // that own no bridge.
        assert!(ChannelSet::EMPTY.contains_all(ChannelSet::EMPTY));
    }

    // -- capabilities -------------------------------------------------------

    #[test]
    fn a_venue_advertises_the_product_matrix_and_every_channel() {
        let capabilities = venue_capabilities("binanceusdm");
        assert_eq!(capabilities.channels, ChannelSet::ALL);
        assert_eq!(
            capabilities.products,
            vec![MarketType::Swap, MarketType::Future]
        );
        assert!(capabilities.history, "USD-M has a replay path");
        assert_eq!(capabilities.dialect, PayloadFormat::Ccxt);
        assert_eq!(
            capabilities.timeframes,
            Some(TIMEFRAMES.iter().map(|tf| (*tf).to_string()).collect())
        );

        // A COIN-M product is live-only, so a venue with only that family has no
        // history path to advertise.
        let coinm = venue_capabilities("binancecoinm");
        assert!(!coinm.history);
        // A venue outside the matrix advertises nothing it cannot back up.
        let unknown = venue_capabilities("some-venue");
        assert!(unknown.products.is_empty());
        assert!(!unknown.history);
        assert_eq!(unknown.channels, ChannelSet::ALL);
    }

    #[test]
    fn a_feed_advertises_exactly_what_it_declares() {
        with_test_feeds_file(|path| {
            std::fs::write(path, feed_file(true, true)).expect("feed file");
            let registry = feed_sources::reload();
            let spec = registry.get("desk").expect("declared feed");

            let capabilities = feed_capabilities(spec);
            assert_eq!(
                capabilities.channels,
                ChannelSet::TICKER
                    .with(FeedChannel::Trades)
                    .with(FeedChannel::Ohlcv)
            );
            assert!(capabilities.history, "rest.ohlcv is declared");
            assert!(capabilities.products.is_empty(), "a feed names no products");
            assert_eq!(
                capabilities.timeframes,
                Some(vec!["1m".to_string(), "1h".to_string()])
            );
            assert_eq!(capabilities.dialect, PayloadFormat::Native);
            // Every declared channel is one `speaks` agrees with.
            for channel in FeedChannel::ALL {
                assert_eq!(
                    capabilities.channels.contains(channel),
                    spec.speaks(channel)
                );
            }
        });
    }

    #[test]
    fn a_feed_without_a_history_endpoint_reports_no_history() {
        with_test_feeds_file(|path| {
            std::fs::write(path, feed_file(false, false)).expect("feed file");
            let registry = feed_sources::reload();
            let spec = registry.get("desk").expect("declared feed");
            let capabilities = feed_capabilities(spec);
            assert!(!capabilities.history, "no rest.ohlcv template");
            assert_eq!(capabilities.timeframes, None, "no timeframe map");
            assert_eq!(capabilities.cadence_ms, None);
            assert!(!capabilities.channels.contains(FeedChannel::Ohlcv));
        });
    }

    // -- the source list ----------------------------------------------------

    #[test]
    fn the_source_list_carries_venues_then_the_declared_feeds() {
        with_test_feeds_file(|path| {
            std::fs::write(path, feed_file(true, true)).expect("feed file");
            feed_sources::reload();

            let listed = sources();
            let venue_entries: Vec<_> = listed.iter().filter(|entry| !entry.id.is_feed()).collect();
            assert!(!venue_entries.is_empty(), "venues are always listed");
            // Labels are display names, never raw adapter ids.
            assert!(
                venue_entries
                    .iter()
                    .all(|entry| entry.label != entry.id.venue_id().unwrap_or_default()),
                "a venue is labelled by the catalog"
            );

            let feed_entries: Vec<_> = listed.iter().filter(|entry| entry.id.is_feed()).collect();
            assert_eq!(feed_entries.len(), 1);
            assert_eq!(feed_entries[0].label, "Desk Feed");
            assert_eq!(feed_entries[0].id, MarketSourceId::feed("desk"));

            // The list reflects a reload: removing the feed removes the row.
            std::fs::write(path, r#"{"feeds":[]}"#).expect("empty feed file");
            feed_sources::reload();
            assert!(sources().iter().all(|entry| !entry.id.is_feed()));
        });
    }

    #[test]
    fn a_venue_is_listed_once_even_when_two_sources_name_it() {
        let venues = venues();
        let mut ids: Vec<String> = venues
            .iter()
            .filter_map(|entry| entry.id.venue_id().map(str::to_string))
            .collect();
        let count = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(count, ids.len(), "no venue is offered twice");
    }

    // -- honesty ------------------------------------------------------------

    #[test]
    fn an_unserved_channel_is_reported_with_what_the_source_declares() {
        with_test_feeds_file(|_| {
            let feed = MarketSourceId::feed("missing");
            let reason = unavailable_reason(&feed, ChannelSet::OHLCV).expect("reason");
            assert!(reason.contains("missing"), "{reason}");
            assert!(reason.contains("not declared"), "{reason}");
        });
        // A venue serves all four channels, so it is never gated.
        assert_eq!(
            unavailable_reason(&MarketSourceId::venue("binance"), ChannelSet::ALL),
            None
        );
        // A module with no channel requirement is never gated either.
        assert_eq!(
            unavailable_reason(&MarketSourceId::feed("anything"), ChannelSet::EMPTY),
            None
        );
    }

    #[test]
    fn a_feed_that_does_not_speak_the_module_channel_is_gated_with_its_own_list() {
        with_test_feeds_file(|path| {
            std::fs::write(path, feed_file(false, false)).expect("feed file");
            feed_sources::reload();
            let feed = MarketSourceId::feed("desk");

            let reason = unavailable_reason(&feed, ChannelSet::OHLCV).expect("reason");
            assert!(
                reason.contains("ohlcv"),
                "names the missing channel: {reason}"
            );
            assert!(
                reason.contains("ticker, trades"),
                "names what it does declare: {reason}"
            );
            // The channels it does declare are served, alone and together.
            assert_eq!(unavailable_reason(&feed, ChannelSet::TICKER), None);
            assert_eq!(
                unavailable_reason(&feed, ChannelSet::TICKER.with(FeedChannel::Trades)),
                None
            );
            // One channel short is short: the gate is per required set, not per any-of.
            let reason = unavailable_reason(&feed, ChannelSet::TICKER.with(FeedChannel::Orderbook))
                .expect("a missing channel gates the module");
            assert!(reason.contains("orderbook"), "{reason}");
        });
    }

    #[test]
    fn the_timeframe_list_follows_the_source() {
        with_test_feeds_file(|path| {
            std::fs::write(path, feed_file(true, false)).expect("feed file");
            feed_sources::reload();

            // No source at all, and a venue: the standard venue vocabulary.
            let standard: Vec<String> = TIMEFRAMES.iter().map(|tf| (*tf).to_string()).collect();
            assert_eq!(timeframes(None), Some(standard.clone()));
            assert_eq!(
                timeframes(Some(&MarketSourceId::venue("binance"))),
                Some(standard.clone())
            );
            // A feed with no map passes the pane's interval through, so the same list
            // applies.
            assert_eq!(
                timeframes(Some(&MarketSourceId::feed("desk"))),
                Some(standard)
            );
            // An undeclared feed has no vocabulary to offer.
            assert_eq!(timeframes(Some(&MarketSourceId::feed("gone"))), None);

            std::fs::write(path, feed_file(true, true)).expect("feed file");
            feed_sources::reload();
            assert_eq!(
                timeframes(Some(&MarketSourceId::feed("desk"))),
                Some(vec!["1m".to_string(), "1h".to_string()])
            );
        });
    }

    #[test]
    fn the_cadence_readout_answers_for_a_feed_only() {
        with_test_feeds_file(|path| {
            std::fs::write(path, feed_file(true, false)).expect("feed file");
            feed_sources::reload();

            // A venue has no declared cadence to read out.
            assert_eq!(
                cadence_readout(&MarketSourceId::venue("binance"), ChannelSet::OHLCV),
                None
            );
            // A feed without `poll_ms` reports the default for the channel the module
            // consumes, which is the interval the poller actually uses.
            let readout = cadence_readout(&MarketSourceId::feed("desk"), ChannelSet::OHLCV)
                .expect("a feed has a cadence");
            assert!(readout.contains("4000 ms"), "{readout}");
            assert!(readout.contains("ohlcv"), "{readout}");
            let ticker = cadence_readout(&MarketSourceId::feed("desk"), ChannelSet::TICKER)
                .expect("a feed has a cadence");
            assert!(ticker.contains("4000 ms"), "{ticker}");
            // A feed id that is gone has no cadence to report.
            assert_eq!(
                cadence_readout(&MarketSourceId::feed("gone"), ChannelSet::TICKER),
                None
            );
        });
    }

    #[test]
    fn the_bridge_source_follows_the_persisted_choice() {
        // No key keeps the process preference, which is what a legacy layout means.
        assert_eq!(market_source(None), MarketSource::Auto);
        // An explicit venue pins the pane to the venue.
        assert_eq!(
            market_source(Some(&MarketSourceId::venue("bybit"))),
            MarketSource::Local
        );
        assert_eq!(
            market_source(Some(&MarketSourceId::feed("desk"))),
            MarketSource::Feed("desk".to_string())
        );
    }
}
