//! Runtime catalog of the market-data sources a pane can be pointed at.
//!
//! A source is a *provider*, not a venue. There are exactly two kinds:
//!
//! - **`ccxt`** — the built-in provider. One entry covers every venue this build can
//!   open, because ccxt *is* how FinTer reaches them (socket where the build has an
//!   adapter, REST polling otherwise). Which venue a pane reads is a separate question,
//!   answered by the pane's `exchange` key.
//! - **a declared feed** — an endpoint the operator named in `feeds.json`, by id
//!   ([`crate::data::feed_sources`]).
//!
//! Both are usable at the same time: the source is per pane, so one dashboard may price
//! one chart from `ccxt` and another from a feed. There is no app-wide source and no
//! environment variable that selects one — `FINTER_MARKET_SOURCE` was removed with the
//! global switch.
//!
//! # One persisted spelling
//!
//! A pane's choice is stored under the `source` key as `"ccxt"` / `"feed:<feed_id>"`
//! ([`MarketSourceId::as_str`]). Two older shapes still read correctly:
//!
//! - `"venue:<adapter_id>"`, written by the build that modelled a source per venue, reads
//!   as [`MarketSourceId::Ccxt`]: the pane's `exchange` already names the venue, so
//!   nothing is lost, and the next write stores `"ccxt"`;
//! - a layout with no `source` key at all reads as `ccxt` too
//!   ([`MarketSourceId::from_pane_config`]), so every layout written before the key
//!   existed keeps working unchanged.
//!
//! # A feed is a transport, not a venue
//!
//! Choosing a feed never clears `exchange`, `symbol` or `market_type`: the feed still
//! spells the pair through the venue (`FeedSpec::vendor_symbol(exchange, symbol)`), and
//! the product family still classifies the pane. The venue is the market's identity, so
//! the popup's Exchange section is shown for every market module, whatever the source.
//!
//! # Capabilities are declared, never inferred from a name
//!
//! [`SourceCapabilities`] is what a source actually serves: its channels, whether it has
//! a history path, its products, its interval vocabulary, its cadence and its payload
//! dialect. The provider advertises every channel and the whole product matrix — a gap is
//! a venue's problem, not the provider's — while a feed advertises exactly the channels,
//! timeframe map and cadence its `feeds.json` entry declares. A pane pointed at a declared
//! feed that does not speak its module's channel therefore says so, instead of waiting for
//! a frame that can never arrive.
//!
//! # A vanished feed is a fallback, not an empty pane
//!
//! [`resolve`] is the one place a pane's choice becomes the transport it will use. A feed
//! the file no longer declares resolves to `ccxt` with a sentence explaining it, so
//! removing a feed degrades to working prices with a visible reason.
//!
//! [`sources`] reads [`crate::data::feed_sources::registry`] on every call, so a feed
//! added, edited or removed on the settings page shows up in the popup immediately
//! ([`crate::data::feed_sources::reload`] is what publishes it).

use serde_json::{Map, Value};

use crate::data::feed_sources::{self, FeedChannel, FeedSpec};
use crate::data::local_market::MarketSource;
use crate::data::models::SymbolInfo;
use crate::data::normalize::PayloadFormat;
use crate::data::products::{self, AssetClass, MarketType, ModuleKind};
use crate::data::trade_store::{self, DeskMarket};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Config key a pane persists its source under.
pub const SOURCE_KEY: &str = "source";

/// The market's identity: the venue whose catalog, product matrix and symbol spelling
/// the pane uses. Always present, whatever the source — a feed needs it to spell the pair.
pub const LEGACY_EXCHANGE_KEY: &str = "exchange";

/// The built-in provider, as persisted and as labelled.
pub const CCXT: &str = "ccxt";

/// Prefix of a persisted feed source.
pub const FEED_PREFIX: &str = "feed:";

/// Prefix of the venue-level source an older build persisted.
///
/// Read-only compatibility: it is accepted and resolves to [`MarketSourceId::Ccxt`].
const LEGACY_VENUE_PREFIX: &str = "venue:";

/// The interval vocabulary the provider serves, shared by the chart toolbar and the pane
/// Timeframe section so the two can never offer different lists.
pub const TIMEFRAMES: &[&str] = &[
    "1s", "1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "6h", "8h", "12h", "1d", "1w", "1M",
];

// ---------------------------------------------------------------------------
// Source id
// ---------------------------------------------------------------------------

/// A market-data source, as a pane persists it.
///
/// [`MarketSourceId::Ccxt`] is the provider that reaches every venue; `Feed` is the id of
/// an entry [`crate::data::feed_sources`] validated.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MarketSourceId {
    /// The ccxt provider.
    Ccxt,
    /// A declared feed, by id.
    Feed(String),
}

impl MarketSourceId {
    /// The ccxt provider.
    pub fn ccxt() -> Self {
        MarketSourceId::Ccxt
    }

    /// A feed source, trimmed and case-folded the way [`MarketSourceId::parse`] accepts it.
    pub fn feed(id: impl Into<String>) -> Self {
        MarketSourceId::Feed(id.into().trim().to_ascii_lowercase())
    }

    /// Parse a persisted spelling.
    ///
    /// Accepts `ccxt`, `feed:<id>`, and — for layouts written by the build that modelled
    /// a source per venue — `venue:<adapter_id>`, which means ccxt. `local` and `auto`
    /// were the settings-file spellings of the same provider, so they read as ccxt too. A
    /// bare venue id, an unknown prefix or an empty id returns `None`: the caller decides
    /// what that means, and it is never silently rewritten here.
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let lowered = raw.to_ascii_lowercase();
        if lowered == CCXT || lowered == "local" || lowered == "auto" {
            return Some(MarketSourceId::Ccxt);
        }
        if let Some(feed) = lowered.strip_prefix(FEED_PREFIX) {
            let feed = feed.trim();
            if feed.is_empty() {
                return None;
            }
            return Some(MarketSourceId::Feed(feed.to_string()));
        }
        if let Some(venue) = lowered.strip_prefix(LEGACY_VENUE_PREFIX) {
            // The venue an older layout named is still in `exchange`, so the provider is
            // all the source says now.
            return (!venue.trim().is_empty()).then_some(MarketSourceId::Ccxt);
        }
        None
    }

    /// The persisted spelling: `ccxt` or `feed:<id>`.
    pub fn as_str(&self) -> String {
        match self {
            MarketSourceId::Ccxt => CCXT.to_string(),
            MarketSourceId::Feed(id) => format!("{FEED_PREFIX}{id}"),
        }
    }

    /// The feed's id, when this is a feed.
    pub fn feed_id(&self) -> Option<&str> {
        match self {
            MarketSourceId::Feed(id) => Some(id.as_str()),
            MarketSourceId::Ccxt => None,
        }
    }

    /// Whether this source is a declared feed.
    pub fn is_feed(&self) -> bool {
        matches!(self, MarketSourceId::Feed(_))
    }

    /// The source a pane's config names.
    ///
    /// `source` wins when it parses. A `venue:<adapter>` value reads as ccxt. Without a
    /// `source` key, any pane that names an `exchange` is reading the provider — that is
    /// what every layout written before the key existed means. A config with neither
    /// returns `None`, which the caller reads as the default.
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
            .map(|_| MarketSourceId::Ccxt)
    }

    /// A human label: `ccxt`, or the feed's own declared label.
    pub fn label(&self) -> String {
        match self {
            MarketSourceId::Ccxt => CCXT.to_string(),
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
/// Filled from the declared contracts only — the provider's own promise for ccxt, the
/// [`FeedSpec`] for a feed — so a popup row and a pane's empty state report the same
/// facts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceCapabilities {
    /// Channels the source declares.
    pub channels: ChannelSet,
    /// Whether a candle history/backfill path exists.
    pub history: bool,
    /// Product families the source advertises.
    ///
    /// The provider carries the whole matrix; a feed declares none, and the pane's
    /// product family keeps coming from the venue it names.
    pub products: Vec<MarketType>,
    /// Interval vocabulary, when the source declares one.
    ///
    /// `None` means "no declaration": a feed without a `timeframe` map passes the pane's
    /// own interval through verbatim, so the caller offers its standard list.
    pub timeframes: Option<Vec<String>>,
    /// Declared poll cadence, in milliseconds.
    ///
    /// Only a feed can declare one; on the provider's path each channel keeps its own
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
    /// Menu text: `ccxt`, or a feed's declared label.
    pub label: String,
    /// What the source serves.
    pub capabilities: SourceCapabilities,
}

/// The sources a pane can be pointed at: the ccxt provider, then declared feeds.
///
/// Feeds are read from [`feed_sources::registry`] on every call, so the list follows
/// [`feed_sources::reload`].
pub fn sources() -> Vec<SourceEntry> {
    let mut entries = vec![SourceEntry {
        id: MarketSourceId::Ccxt,
        label: CCXT.to_string(),
        capabilities: ccxt_capabilities(),
    }];
    entries.extend(feeds());
    entries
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

/// The entry for one source, when it is available now.
pub fn entry(source: &MarketSourceId) -> Option<SourceEntry> {
    match source {
        MarketSourceId::Ccxt => Some(SourceEntry {
            id: MarketSourceId::Ccxt,
            label: CCXT.to_string(),
            capabilities: ccxt_capabilities(),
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

/// Capabilities of the ccxt provider.
///
/// The provider reaches every venue this build can open through the same
/// [`crate::data::bridge`], so it serves all four channels, has a history path and
/// carries the whole product matrix. A venue that cannot open, or that lists no
/// instrument in a product, is the venue's problem: it shows up as an empty market, not
/// as a missing provider capability.
pub fn ccxt_capabilities() -> SourceCapabilities {
    SourceCapabilities {
        channels: ChannelSet::ALL,
        history: true,
        products: MarketType::ALL.to_vec(),
        timeframes: Some(TIMEFRAMES.iter().map(|tf| (*tf).to_string()).collect()),
        cadence_ms: None,
        // The provider path speaks ccxt unified JSON through the bridge.
        dialect: PayloadFormat::Ccxt,
    }
}

/// Capabilities of a declared feed.
///
/// Its channels are the ones the entry declares ([`FeedSpec::speaks`] is the same
/// answer); its history path exists only when the feed both speaks candles and declares a
/// `rest.ohlcv` endpoint ([`crate::data::feed_stream`] has nowhere to go otherwise); its
/// interval vocabulary is the `timeframe` map's keys, or `None` when the entry declares
/// none and passes the pane's interval through.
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
/// The provider serves [`TIMEFRAMES`]. A declared feed offers the keys of its `timeframe`
/// map, and — when it declares none — the same standard list, because such a feed passes
/// the pane's interval through unchanged. A feed that is no longer declared falls back to
/// the provider ([`resolve`]), so it offers the provider's list.
pub fn timeframes_for(source: Option<&MarketSourceId>) -> Option<Vec<String>> {
    let standard = || TIMEFRAMES.iter().map(|tf| (*tf).to_string()).collect();
    match resolve(source).effective {
        MarketSourceId::Ccxt => Some(standard()),
        feed @ MarketSourceId::Feed(_) => capabilities(&feed)
            .map(|capabilities| capabilities.timeframes.unwrap_or_else(standard))
            .or_else(|| Some(standard())),
    }
}

/// The interval vocabulary a feed *declares*, when it declares one.
///
/// [`timeframes_for`] answers "what should the picker offer", which falls back to the
/// provider's list. This answers "what can this source not translate", so a reconciliation
/// only rewrites an interval the feed genuinely lacks: the provider and a feed without a
/// `timeframe` map pass any interval through.
pub fn declared_timeframes(source: Option<&MarketSourceId>) -> Option<Vec<String>> {
    let spec = feed_spec(source)?;
    if spec.timeframe.is_empty() {
        return None;
    }
    Some(ordered_timeframes(spec.timeframe.keys()))
}

/// Why `source` cannot serve a module that requires `required`, in one sentence.
///
/// `None` means it can. This is the one reason string the popup and the pane's empty state
/// share, so a disabled row and an empty pane cannot disagree: it names the channels the
/// source declares, because "no data" without that is a mystery.
///
/// Only a *declared* feed can be gated. The provider serves every channel, and a feed the
/// file no longer declares is not gated either: it falls back to the provider, and
/// [`resolve`] explains that instead of blanking the pane.
pub fn unavailable_reason(source: &MarketSourceId, required: ChannelSet) -> Option<String> {
    if required.is_empty() {
        return None;
    }
    let MarketSourceId::Feed(id) = source else {
        return None;
    };
    let registry = feed_sources::registry();
    let spec = registry.get(id)?;
    let declared = ChannelSet::from_channels(&spec.channels);
    if declared.contains_all(required) {
        return None;
    }
    Some(format!(
        "Feed `{}` does not declare {}; it declares {}.",
        spec.label,
        required.missing_from(declared).describe(),
        declared.describe(),
    ))
}

/// What a pane's chosen source resolves to right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedSource {
    /// The source the pane's bridge must use.
    pub effective: MarketSourceId,
    /// Why the pane is not on the source it names, when it is not.
    pub note: Option<String>,
}

/// Resolve a pane's choice into the transport it will actually use.
///
/// No choice and [`MarketSourceId::Ccxt`] are the provider. A declared feed is itself. A
/// feed the file no longer lists falls back to the provider with a sentence naming it, so
/// removing a feed never leaves a pane silent or empty — the pane keeps working and says
/// where its prices come from.
pub fn resolve(source: Option<&MarketSourceId>) -> ResolvedSource {
    let Some(source) = source else {
        return ResolvedSource {
            effective: MarketSourceId::Ccxt,
            note: None,
        };
    };
    match source {
        MarketSourceId::Ccxt => ResolvedSource {
            effective: MarketSourceId::Ccxt,
            note: None,
        },
        MarketSourceId::Feed(id) => {
            if feed_sources::registry().get(id).is_some() {
                ResolvedSource {
                    effective: source.clone(),
                    note: None,
                }
            } else {
                ResolvedSource {
                    effective: MarketSourceId::Ccxt,
                    note: Some(format!(
                        "Feed `{id}` is not declared, so this pane reads ccxt. \
                         Pick another source in the pane menu."
                    )),
                }
            }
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

/// The [`MarketSource`] a resolved source maps to.
///
/// [`MarketSourceId::Ccxt`] is the ccxt provider ([`MarketSource::Local`]); a feed names
/// its id. There is no process-wide value left to fall back on, so no case is "whatever
/// the app is set to".
pub fn market_source(source: Option<&MarketSourceId>) -> MarketSource {
    match source {
        Some(MarketSourceId::Feed(id)) => MarketSource::Feed(id.clone()),
        _ => MarketSource::Local,
    }
}

/// One venue the provider can open: the market's identity, not a source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Venue {
    /// Adapter id (`binanceusdm`, `okx`).
    pub id: String,
    /// Catalog display name (`Binance USD-M Futures`), never the raw adapter id.
    pub label: String,
}

/// Venues a pane can name: the inventory this build can open, in catalog order.
///
/// The list is what the `Exchange` section renders. It is deliberately *not* a source
/// list: every one of these is reached through the single ccxt source.
pub fn venues() -> Vec<Venue> {
    venue_ids()
        .into_iter()
        .map(|id| Venue {
            label: products::exchange_display_name(&id),
            id,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// One option provider per popup field
// ---------------------------------------------------------------------------

/// One selectable value of a popup field, and whether the source decided it.
///
/// Every field the popup renders reads its rows from exactly one `*_for` function below.
/// The renderer therefore carries no per-source rule: it draws `label`, writes `value`,
/// and — when [`FieldOption::fixed_by`] names a feed — draws the row checked and
/// disabled with a note naming that feed, so the user sees a source decision instead of
/// a one-item list pretending to be a choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldOption {
    /// The value written into the pane's config.
    pub value: String,
    /// Menu text.
    pub label: String,
    /// The feed that fixes this field to this one value, if any.
    ///
    /// `None` on every ordinary row, and on a feed that leaves the field to the venue.
    pub fixed_by: Option<String>,
}

impl FieldOption {
    /// An ordinary, selectable row.
    pub fn choice(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            fixed_by: None,
        }
    }

    /// True when the source, not the user, decided this value.
    pub fn is_fixed(&self) -> bool {
        self.fixed_by.is_some()
    }
}

/// A feed's label when it fixes a field, or `None`.
///
/// A feed that declares a field *and* leaves exactly one option on the table is a fix:
/// one row that looked selectable would hide the fact that the feed carries one product,
/// one symbol or one venue.
fn pin(options: &mut [FieldOption], feed: Option<&FeedSpec>, declared: bool) {
    if !declared || options.len() != 1 {
        return;
    }
    if let Some(spec) = feed {
        options[0].fixed_by = Some(spec.label.clone());
    }
}

/// The feed a (resolved) source names, when it is declared.
fn feed_spec(source: Option<&MarketSourceId>) -> Option<FeedSpec> {
    let MarketSourceId::Feed(id) = resolve(source).effective else {
        return None;
    };
    feed_sources::registry().get(&id).cloned()
}

/// The venue a pane's data actually comes from.
///
/// A feed that names a `venue` is spelled and described with it; every other case keeps
/// the pane's `exchange`, which is the market's identity. Panes, titles and REST templates
/// all read this, so the header cannot claim a venue the data does not come from.
pub fn effective_exchange(source: Option<&MarketSourceId>, exchange: &str) -> String {
    match feed_spec(source) {
        Some(spec) => spec.venue_for(exchange).to_string(),
        None => exchange.to_string(),
    }
}

/// The product family a feed declares, when it declares one.
///
/// The one accessor a *runtime* resolver needs: a feed that carries a single family
/// decides the pane's product, whatever the venue's matrix says, because the data is the
/// feed's. `None` on the provider and on a feed that leaves the family to the venue.
pub fn declared_product(source: Option<&MarketSourceId>) -> Option<MarketType> {
    feed_spec(source).and_then(|spec| spec.product)
}

/// The `Exchange` rows for a source.
///
/// The provider offers every venue this build can open ([`venues`]). A feed that declares
/// a `venue` offers that one alone, fixed: it is the venue its vendor vocabulary, catalog
/// and product family belong to, so pointing the pane at a different exchange would only
/// mislabel the data. A feed that declares none keeps the venue list, because it reaches
/// whatever venue the pane names.
pub fn exchanges_for(source: Option<&MarketSourceId>) -> Vec<FieldOption> {
    let spec = feed_spec(source);
    let mut options: Vec<FieldOption> = match spec.as_ref().and_then(|spec| spec.venue.as_ref()) {
        Some(venue) => vec![FieldOption::choice(
            venue.clone(),
            products::exchange_display_name(venue),
        )],
        None => venues()
            .into_iter()
            .map(|venue| FieldOption::choice(venue.id, venue.label))
            .collect(),
    };
    let declared = spec.as_ref().is_some_and(|spec| spec.venue.is_some());
    pin(&mut options, spec.as_ref(), declared);
    options
}

/// The `Type` rows for a source.
///
/// The provider offers the venue matrix filtered through the module capability matrix
/// ([`crate::data::product_menu::product_entries`]). A feed that declares a `product`
/// offers that family alone, labelled with its asset class when the vendor is not crypto
/// (`Equity · Spot`), because that is what it carries; the module's support is reported in
/// the row instead of silently substituting another product. A feed that declares none
/// keeps the matrix, exactly as before the key existed.
pub fn products_for(
    source: Option<&MarketSourceId>,
    exchange: &str,
    module: ModuleKind,
) -> Vec<FieldOption> {
    let spec = feed_spec(source);
    let exchange = effective_exchange(source, exchange);
    let declared_product = spec.as_ref().and_then(|spec| spec.product);
    let mut options: Vec<FieldOption> = match declared_product {
        Some(product) => {
            let market = DeskMarket::from_product(product);
            let asset_class = spec
                .as_ref()
                .map(FeedSpec::asset_class)
                .unwrap_or(AssetClass::Crypto);
            let mut label = if asset_class.is_crypto() {
                product.default_label().to_string()
            } else {
                format!("{asset_class} · {}", product.default_label())
            };
            // The module's own capability matrix decides whether this family is usable,
            // so a feed that carries spot cannot look like a product a positions pane
            // trades. The row is still offered — it is what the feed carries — and says
            // so instead of the pane silently landing on a family that does not exist.
            let advertised = products::ExchangeProduct {
                product,
                label: product.default_label(),
                history: false,
                asset_class,
            };
            if !products::support_for(&advertised, module).is_usable() {
                label.push_str(" · not usable by this module");
            }
            vec![FieldOption::choice(market.as_str(), label)]
        }
        None => crate::data::product_menu::product_entries(&exchange, module)
            .into_iter()
            .map(|entry| FieldOption::choice(entry.market.as_str(), entry.label))
            .collect(),
    };
    let declared = declared_product.is_some();
    pin(&mut options, spec.as_ref(), declared);
    options
}

/// The `Symbol` rows for a source.
///
/// A feed that declares `symbols` offers exactly those, in the order the operator wrote
/// them: they are the instruments it answers for, and the pane symbol is one of them or
/// the pane says so ([`outside_universe_reason`]). The provider — and a feed that declares
/// no list — offers the venue's catalogue, with the pane's current symbol and the
/// bootstrap list first when the catalogue has not loaded, which is what keeps a cold
/// start or an offline Guest Mode configurable.
pub fn symbols_for(
    source: Option<&MarketSourceId>,
    exchange: &str,
    product: DeskMarket,
    current: &str,
) -> Vec<FieldOption> {
    let spec = feed_spec(source);
    let exchange = effective_exchange(source, exchange);
    if let Some(spec) = spec.as_ref()
        && !spec.symbols.is_empty()
    {
        let mut options: Vec<FieldOption> = spec
            .symbols
            .iter()
            .map(|symbol| FieldOption::choice(symbol.clone(), symbol.clone()))
            .collect();
        pin(&mut options, Some(spec), true);
        return options;
    }
    catalogue_symbols(&exchange, product, current)
        .into_iter()
        .map(|symbol| FieldOption::choice(symbol.clone(), symbol))
        .collect()
}

/// Why a pane's symbol is outside the universe its source declares, in one sentence.
///
/// `None` means it is inside (or the source declares no universe). The pane renders this
/// instead of data: another instrument's prices are worse than an honest empty state.
pub fn outside_universe_reason(source: Option<&MarketSourceId>, symbol: &str) -> Option<String> {
    let spec = feed_spec(source)?;
    if spec.serves_symbol(symbol) {
        return None;
    }
    let listed = spec
        .symbols
        .iter()
        .map(|symbol| format!("`{symbol}`"))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "Feed `{}` does not carry `{symbol}`; it serves {listed}.",
        spec.label
    ))
}

/// Symbols of `exchange` in `product`, as the picker offers them.
///
/// Two states, deliberately distinguished:
///
/// - **Catalogue not loaded yet** — a cold start, Guest Mode with no reachable catalogue,
///   or offline. The pane's current symbol comes first, then [`BOOTSTRAP_SYMBOLS`], both
///   filtered by product class, so the pane stays configurable.
/// - **Catalogue loaded** — the venue answered, and its list is the truth. An empty result
///   is then honest (the venue has no instrument in that product) and is never padded with
///   another product's symbols.
///
/// Filtering is [`trade_store::symbols_for_market`] / [`trade_store::symbol_fits_market`],
/// the rule the trade desk applies, so the menu cannot offer a futures symbol to a spot
/// pane.
pub fn catalogue_symbols(exchange: &str, product: DeskMarket, current: &str) -> Vec<String> {
    let exchange = api_exchange_id(exchange);
    let registry = crate::data::gateway_registry::GatewayRegistry::global();
    symbol_choices(
        &exchange,
        product,
        current,
        registry.symbols_loaded(&exchange),
        &registry.symbol_infos(&exchange),
    )
}

/// [`catalogue_symbols`]'s rule, over an explicit catalogue state.
///
/// Split out so both branches are unit tests rather than claims: the registry is
/// process-wide and cannot be put into a "loaded but empty" state from a test.
pub fn symbol_choices(
    exchange: &str,
    product: DeskMarket,
    current: &str,
    loaded: bool,
    infos: &[SymbolInfo],
) -> Vec<String> {
    if loaded {
        return trade_store::symbols_for_market(exchange, product, infos);
    }
    let mut choices: Vec<String> = Vec::new();
    let current = current.trim();
    if !current.is_empty() && trade_store::symbol_fits_market(exchange, product, current) {
        choices.push(current.to_string());
    }
    for symbol in BOOTSTRAP_SYMBOLS {
        if choices.iter().any(|offered| offered == symbol) {
            continue;
        }
        if trade_store::symbol_fits_market(exchange, product, symbol) {
            choices.push((*symbol).to_string());
        }
    }
    choices
}

/// Normalize an exchange id to the spelling the catalog and ccxt ask for.
///
/// Gate.io was renamed to Gate in ccxt, so the legacy `gateio` id — still present in older
/// saved layouts — must be asked for as `gate`. One spelling rule, one place: the popup,
/// the bridge and the catalogue lookup all read it.
pub fn api_exchange_id(exchange: &str) -> String {
    let exchange = exchange.trim().to_lowercase();
    match exchange.as_str() {
        "gateio" => "gate".to_string(),
        _ => exchange,
    }
}

/// The symbols every venue lists, offered while its catalogue has not loaded.
///
/// Guest Mode, a cold start and an offline launch have no catalogue, and a popup with no
/// symbol at all would leave the primary module unconfigurable. Kept in exactly one place,
/// next to the rule that reads it.
pub const BOOTSTRAP_SYMBOLS: [&str; 7] = [
    "BTC/USDT",
    "ETH/USDT",
    "SOL/USDT",
    "BNB/USDT",
    "XRP/USDT",
    "DOGE/USDT",
    "ADA/USDT",
];

/// The declared interval keys, in the pane's own vocabulary order.
///
/// A feed's map is a `BTreeMap`, so its natural order is alphabetical (`1h` before `1m`).
/// The popup is read by a trader, not sorted by a machine: the canonical [`TIMEFRAMES`]
/// order wins where an interval exists there, and anything the feed invented afterwards
/// keeps a stable alphabetical place.
fn ordered_timeframes<'a>(keys: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut keys: Vec<String> = keys.cloned().collect();
    keys.sort_by_key(|key| {
        let rank = TIMEFRAMES.iter().position(|tf| tf == key);
        (rank.unwrap_or(TIMEFRAMES.len()), key.clone())
    });
    keys
}

/// Venue ids a pane can name, deduplicated case-insensitively.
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
        for source in [MarketSourceId::ccxt(), MarketSourceId::feed("desk")] {
            assert_eq!(MarketSourceId::parse(&source.as_str()), Some(source));
        }
        assert_eq!(MarketSourceId::ccxt().as_str(), "ccxt");
        assert_eq!(
            MarketSourceId::feed("  Desk ").as_str(),
            "feed:desk".to_string()
        );
        assert_eq!(MarketSourceId::parse("  CCXT "), Some(MarketSourceId::Ccxt));
    }

    #[test]
    fn a_venue_level_source_reads_as_the_provider() {
        // Written by the build that modelled one source per venue: the venue is still in
        // `exchange`, so the source is the provider — and the next write stores `ccxt`.
        assert_eq!(
            MarketSourceId::parse("venue:binanceusdm"),
            Some(MarketSourceId::Ccxt)
        );
        assert_eq!(
            MarketSourceId::from_pane_config(&config(&[
                ("source", "venue:bybit"),
                ("exchange", "bybit"),
            ])),
            Some(MarketSourceId::Ccxt)
        );
        // The settings-file spelling of the same provider is accepted too.
        assert_eq!(MarketSourceId::parse("local"), Some(MarketSourceId::Ccxt));
        assert_eq!(MarketSourceId::parse("auto"), Some(MarketSourceId::Ccxt));
    }

    #[test]
    fn only_known_spellings_parse() {
        // A bare venue id is not a source id: the `exchange` key names the venue.
        assert_eq!(MarketSourceId::parse("binance"), None);
        assert_eq!(MarketSourceId::parse("exchange:binance"), None);
        assert_eq!(MarketSourceId::parse("venue:"), None);
        assert_eq!(MarketSourceId::parse("feed:   "), None);
        assert_eq!(MarketSourceId::parse(""), None);
    }

    #[test]
    fn a_layout_without_source_reads_as_the_provider() {
        // A layout from before the key existed: the exchange is the market's identity,
        // and the source is the provider that reaches it.
        assert_eq!(
            MarketSourceId::from_pane_config(&config(&[
                ("exchange", "binanceusdm"),
                ("symbol", "BTC/USDT:USDT"),
            ])),
            Some(MarketSourceId::Ccxt)
        );
        // An explicit feed still wins over the exchange.
        assert_eq!(
            MarketSourceId::from_pane_config(&config(&[
                ("source", "feed:desk"),
                ("exchange", "binance"),
            ])),
            Some(MarketSourceId::feed("desk"))
        );
        // A pane with neither names no source at all, which the caller reads as the
        // default.
        assert_eq!(
            MarketSourceId::from_pane_config(&config(&[("symbol", "BTC/USDT")])),
            None
        );
    }

    #[test]
    fn an_unreadable_source_leaves_the_provider_in_charge() {
        let mut pane = config(&[("exchange", "okx")]);
        pane.insert("source".into(), Value::String("carrier-pigeon".into()));
        assert_eq!(
            MarketSourceId::from_pane_config(&pane),
            Some(MarketSourceId::Ccxt)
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
    fn the_provider_serves_every_channel_product_and_interval() {
        let capabilities = ccxt_capabilities();
        assert_eq!(capabilities.channels, ChannelSet::ALL);
        assert!(capabilities.history);
        assert_eq!(capabilities.products, MarketType::ALL.to_vec());
        assert_eq!(capabilities.dialect, PayloadFormat::Ccxt);
        assert_eq!(
            capabilities.timeframes,
            Some(TIMEFRAMES.iter().map(|tf| (*tf).to_string()).collect())
        );
        // A provider never gates a module, whatever channels it needs.
        assert_eq!(
            unavailable_reason(&MarketSourceId::Ccxt, ChannelSet::ALL),
            None
        );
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
    fn the_source_list_is_the_provider_then_the_declared_feeds() {
        with_test_feeds_file(|path| {
            std::fs::write(path, feed_file(true, true)).expect("feed file");
            feed_sources::reload();

            let listed = sources();
            assert_eq!(
                listed.first().map(|entry| entry.id.clone()),
                Some(MarketSourceId::Ccxt),
                "the provider is the first source"
            );
            assert_eq!(listed[0].label, CCXT);
            let feed_entries: Vec<_> = listed.iter().filter(|entry| entry.id.is_feed()).collect();
            assert_eq!(feed_entries.len(), 1);
            assert_eq!(feed_entries[0].label, "Desk Feed");
            assert_eq!(feed_entries[0].id, MarketSourceId::feed("desk"));

            // The list reflects a reload: removing the feed removes the row, and the
            // provider stays.
            std::fs::write(path, r#"{"feeds":[]}"#).expect("empty feed file");
            feed_sources::reload();
            let listed = sources();
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].id, MarketSourceId::Ccxt);
        });
    }

    // -- one option provider per field --------------------------------------

    /// A feed that publishes its whole universe: one venue, one product, two symbols and
    /// two intervals.
    fn universe_feed_file() -> &'static str {
        r#"{"feeds":[{"id":"vendor","label":"Vendor","kind":"ws","url":"wss://feed.example/s",
            "channels":["ticker","trades","orderbook"],"venue":"databento-glbx",
            "product":"future","asset_class":"commodity","symbols":["ES/USD","NQ/USD"],
            "timeframe":{"1m":"1","1h":"60"}}]}"#
    }

    #[test]
    fn every_field_reads_its_options_from_the_source() {
        with_test_feeds_file(|path| {
            std::fs::write(path, universe_feed_file()).expect("feed file");
            feed_sources::reload();
            let provider = MarketSourceId::Ccxt;
            let feed = MarketSourceId::feed("vendor");

            // Exchange: the provider offers the build's venues; a feed that names one
            // offers that alone, fixed, and says who fixed it.
            let exchanges = exchanges_for(Some(&provider));
            assert!(exchanges.len() > 1, "the provider reaches every venue");
            assert!(exchanges.iter().all(|option| !option.is_fixed()));
            let pinned = exchanges_for(Some(&feed));
            assert_eq!(pinned.len(), 1);
            assert_eq!(pinned[0].value, "databento-glbx");
            assert_eq!(pinned[0].fixed_by.as_deref(), Some("Vendor"));
            // A vendor venue is labelled by the catalog's fallback, not by a raw id.
            assert_eq!(pinned[0].label, "Databento-glbx");

            // Product: the provider's matrix for the module; the feed's one family,
            // labelled with its asset class because the vendor is not crypto.
            let products = products_for(Some(&provider), "binanceusdm", ModuleKind::Chart);
            assert!(products.iter().any(|option| option.value == "futures"));
            let pinned = products_for(Some(&feed), "binanceusdm", ModuleKind::Chart);
            assert_eq!(pinned.len(), 1);
            assert_eq!(pinned[0].value, "futures");
            assert_eq!(pinned[0].label, "commodity · Futures");
            assert_eq!(pinned[0].fixed_by.as_deref(), Some("Vendor"));

            // Symbol: the provider's catalogue fallback; the feed's own list, in the
            // operator's order.
            let symbols = symbols_for(Some(&provider), "binance", DeskMarket::Spot, "BTC/USDT");
            assert!(symbols.iter().any(|option| option.value == "BTC/USDT"));
            let symbols = symbols_for(Some(&feed), "binance", DeskMarket::Futures, "BTC/USDT");
            assert_eq!(
                symbols
                    .iter()
                    .map(|option| option.value.as_str())
                    .collect::<Vec<_>>(),
                vec!["ES/USD", "NQ/USD"]
            );
            assert!(
                symbols.iter().all(|option| !option.is_fixed()),
                "two rows, a real choice"
            );

            // Timeframe: the feed's map keys are the vocabulary, and only a feed that
            // declares one can refuse an interval.
            assert_eq!(
                timeframes_for(Some(&feed)),
                Some(vec!["1m".to_string(), "1h".to_string()])
            );
            assert_eq!(
                declared_timeframes(Some(&feed)),
                Some(vec!["1m".to_string(), "1h".to_string()])
            );
            assert_eq!(declared_timeframes(Some(&provider)), None);
        });
    }

    #[test]
    fn a_single_declared_value_is_a_decision_not_a_choice() {
        with_test_feeds_file(|path| {
            std::fs::write(
                path,
                r#"{"feeds":[{"id":"one","label":"One","kind":"ws","url":"wss://f.example/s",
                    "channels":["ticker"],"venue":"polygon","product":"spot",
                    "symbols":["AAPL/USD"]}]}"#,
            )
            .expect("feed file");
            feed_sources::reload();
            let feed = MarketSourceId::feed("one");

            // One venue, one product and one symbol: all three are fixed, and each row
            // carries the feed that decided it.
            for options in [
                exchanges_for(Some(&feed)),
                products_for(Some(&feed), "polygon", ModuleKind::Ticker),
                symbols_for(Some(&feed), "polygon", DeskMarket::Spot, "AAPL/USD"),
            ] {
                assert_eq!(options.len(), 1, "{options:?}");
                assert_eq!(options[0].fixed_by.as_deref(), Some("One"), "{options:?}");
            }
        });
    }

    #[test]
    fn a_feed_without_a_universe_leaves_every_field_to_the_venue() {
        with_test_feeds_file(|path| {
            std::fs::write(path, feed_file(true, true)).expect("feed file");
            feed_sources::reload();
            let feed = MarketSourceId::feed("desk");

            // No `venue`, `product` or `symbols`: the pane's exchange stays the identity
            // and the venue's matrix and catalog answer, exactly as before the keys.
            assert_eq!(
                exchanges_for(Some(&feed)).len(),
                exchanges_for(None).len(),
                "the venue list is offered"
            );
            assert!(
                exchanges_for(Some(&feed))
                    .iter()
                    .all(|option| !option.is_fixed())
            );
            assert_eq!(
                products_for(Some(&feed), "binanceusdm", ModuleKind::Chart),
                products_for(None, "binanceusdm", ModuleKind::Chart)
            );
            assert_eq!(
                symbols_for(Some(&feed), "binance", DeskMarket::Spot, "BTC/USDT"),
                symbols_for(None, "binance", DeskMarket::Spot, "BTC/USDT")
            );
            assert_eq!(
                effective_exchange(Some(&feed), "binance"),
                "binance",
                "the pane's exchange is the market identity"
            );
            assert_eq!(declared_product(Some(&feed)), None);
        });
    }

    #[test]
    fn the_declared_venue_is_the_one_the_runtime_and_the_header_use() {
        with_test_feeds_file(|path| {
            std::fs::write(path, universe_feed_file()).expect("feed file");
            feed_sources::reload();
            let feed = MarketSourceId::feed("vendor");

            assert_eq!(effective_exchange(Some(&feed), "binance"), "databento-glbx");
            assert_eq!(effective_exchange(None, "binance"), "binance");
            assert_eq!(
                effective_exchange(Some(&MarketSourceId::feed("gone")), "binance"),
                "binance",
                "a removed feed reads as the provider, so the pane keeps its venue"
            );
            assert_eq!(
                declared_product(Some(&feed)),
                Some(MarketType::Future),
                "the family the feed carries"
            );
        });
    }

    #[test]
    fn a_symbol_outside_the_feed_universe_says_so() {
        with_test_feeds_file(|path| {
            std::fs::write(path, universe_feed_file()).expect("feed file");
            feed_sources::reload();
            let feed = MarketSourceId::feed("vendor");

            assert_eq!(outside_universe_reason(Some(&feed), "ES/USD"), None);
            let reason = outside_universe_reason(Some(&feed), "BTC/USDT")
                .expect("a symbol the feed does not carry");
            assert!(reason.contains("BTC/USDT"), "{reason}");
            assert!(reason.contains("`ES/USD`, `NQ/USD`"), "{reason}");
            assert!(reason.contains("Vendor"), "the feed is named: {reason}");
            // The provider serves whatever its venue lists, and a feed without a list
            // serves whatever the pane names.
            assert_eq!(outside_universe_reason(None, "BTC/USDT"), None);
        });
    }

    /// Requirement: the `Symbol` section works before a venue's catalogue has loaded.
    ///
    /// The catalogue is process-cached and never persisted, so a cold start, Guest Mode
    /// with no reachable catalogue or an offline launch has none. The pane's own symbol
    /// comes first, then the bootstrap list, and both are filtered by product class — a
    /// spot pane is never offered a perpetual. A catalogue that *has* loaded stays the
    /// truth: an empty one keeps the honest "No symbol in this product".
    #[test]
    fn the_symbol_section_survives_an_unloaded_catalogue() {
        // Not loaded: the pane's own pair first, then the bootstrap list.
        let unloaded = symbol_choices("binance", DeskMarket::Spot, "ETH/BTC", false, &[]);
        assert_eq!(unloaded.first().map(String::as_str), Some("ETH/BTC"));
        assert!(unloaded.contains(&"BTC/USDT".to_string()), "{unloaded:?}");
        assert_eq!(
            unloaded.len(),
            1 + BOOTSTRAP_SYMBOLS.len(),
            "every bootstrap pair fits a spot pane: {unloaded:?}"
        );
        // The current symbol is never offered twice.
        let current_is_bootstrap =
            symbol_choices("binance", DeskMarket::Spot, "BTC/USDT", false, &[]);
        assert_eq!(current_is_bootstrap.len(), BOOTSTRAP_SYMBOLS.len());
        assert_eq!(
            current_is_bootstrap.first().map(String::as_str),
            Some("BTC/USDT")
        );
        assert_eq!(
            current_is_bootstrap
                .iter()
                .filter(|symbol| *symbol == "BTC/USDT")
                .count(),
            1
        );

        // The product class is honoured: a spot-only pair is not offered to a futures
        // pane, so a derivatives desk shows nothing rather than the wrong instrument.
        assert!(
            symbol_choices("binance", DeskMarket::Futures, "BTC/USDT", false, &[]).is_empty(),
            "a spot pair must never be offered to a futures pane on a spot venue"
        );
        // On a derivative venue every plain pair *is* a futures instrument, so the pane's
        // own symbol leads the same list.
        let futures_venue =
            symbol_choices("binanceusdm", DeskMarket::Futures, "BTC/USDT", false, &[]);
        assert_eq!(futures_venue.first().map(String::as_str), Some("BTC/USDT"));
        assert_eq!(futures_venue.len(), BOOTSTRAP_SYMBOLS.len());
        // A derivative-shaped current pair is dropped from a spot pane's list, which keeps
        // the spot bootstrap instead of offering the wrong instrument.
        let spot_pane = symbol_choices("binance", DeskMarket::Spot, "BTC/USDT:USDT", false, &[]);
        assert!(
            !spot_pane.contains(&"BTC/USDT:USDT".to_string()),
            "a perpetual is not a spot instrument: {spot_pane:?}"
        );
        assert_eq!(spot_pane, BOOTSTRAP_SYMBOLS);

        // Loaded but empty: the venue answered and has nothing in this product. That is
        // the honest empty state, and the bootstrap must not paper over it.
        assert!(symbol_choices("binance", DeskMarket::Spot, "BTC/USDT", true, &[]).is_empty());

        // Loaded: the catalogue is the list, whatever the pane was showing.
        let infos = [
            SymbolInfo::from_symbol("ETH/USDT"),
            SymbolInfo::from_symbol("BTC/USDT"),
        ];
        assert_eq!(
            symbol_choices("binance", DeskMarket::Spot, "SOL/USDT", true, &infos),
            vec!["ETH/USDT".to_string(), "BTC/USDT".to_string()]
        );
    }

    #[test]
    fn the_venues_are_markets_not_sources() {
        let venues = venues();
        assert!(!venues.is_empty(), "the venue inventory is never empty");
        // A venue is labelled by the catalog, never by its raw adapter id.
        assert!(
            venues.iter().all(|venue| venue.label != venue.id),
            "a venue is labelled by the display name"
        );
        // And no venue is offered as a source of its own.
        assert!(
            sources()
                .iter()
                .all(|entry| matches!(entry.id, MarketSourceId::Ccxt | MarketSourceId::Feed(_))),
            "every source is the provider or a feed"
        );
    }

    // -- honesty ------------------------------------------------------------

    #[test]
    fn a_removed_feed_falls_back_to_the_provider_with_a_reason() {
        with_test_feeds_file(|path| {
            std::fs::write(path, feed_file(true, false)).expect("feed file");
            feed_sources::reload();

            // A declared feed resolves to itself, silently.
            let resolved = resolve(Some(&MarketSourceId::feed("desk")));
            assert_eq!(resolved.effective, MarketSourceId::feed("desk"));
            assert_eq!(resolved.note, None);

            // A feed the file no longer lists resolves to the provider and says so.
            let resolved = resolve(Some(&MarketSourceId::feed("gone")));
            assert_eq!(resolved.effective, MarketSourceId::Ccxt);
            let note = resolved.note.expect("a reason");
            assert!(note.contains("gone"), "{note}");
            assert!(note.contains("ccxt"), "{note}");
            // And it is *not* gated: the pane keeps working on the provider rather than
            // showing an empty state.
            assert_eq!(
                unavailable_reason(&MarketSourceId::feed("gone"), ChannelSet::OHLCV),
                None
            );
            // No choice at all is the provider.
            assert_eq!(resolve(None).effective, MarketSourceId::Ccxt);
            assert_eq!(resolve(None).note, None);
        });
    }

    #[test]
    fn a_declared_feed_that_cannot_serve_a_module_is_gated_with_its_own_list() {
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
            // A module with no channel requirement is never gated.
            assert_eq!(unavailable_reason(&feed, ChannelSet::EMPTY), None);
        });
    }

    #[test]
    fn the_timeframe_list_follows_the_source() {
        with_test_feeds_file(|path| {
            std::fs::write(path, feed_file(true, false)).expect("feed file");
            feed_sources::reload();

            // No source at all, and the provider: the standard venue vocabulary.
            let standard: Vec<String> = TIMEFRAMES.iter().map(|tf| (*tf).to_string()).collect();
            assert_eq!(timeframes_for(None), Some(standard.clone()));
            assert_eq!(
                timeframes_for(Some(&MarketSourceId::Ccxt)),
                Some(standard.clone())
            );
            // A feed with no map passes the pane's interval through, so the same list
            // applies.
            assert_eq!(
                timeframes_for(Some(&MarketSourceId::feed("desk"))),
                Some(standard.clone())
            );
            // A feed that is gone falls back to the provider, so it offers its list.
            assert_eq!(
                timeframes_for(Some(&MarketSourceId::feed("gone"))),
                Some(standard)
            );

            std::fs::write(path, feed_file(true, true)).expect("feed file");
            feed_sources::reload();
            assert_eq!(
                timeframes_for(Some(&MarketSourceId::feed("desk"))),
                Some(vec!["1m".to_string(), "1h".to_string()])
            );
        });
    }

    #[test]
    fn the_cadence_readout_answers_for_a_feed_only() {
        with_test_feeds_file(|path| {
            std::fs::write(path, feed_file(true, false)).expect("feed file");
            feed_sources::reload();

            // The provider has no declared cadence to read out.
            assert_eq!(
                cadence_readout(&MarketSourceId::Ccxt, ChannelSet::OHLCV),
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
        // No choice and the provider both mean the ccxt path.
        assert_eq!(market_source(None), MarketSource::Local);
        assert_eq!(
            market_source(Some(&MarketSourceId::Ccxt)),
            MarketSource::Local
        );
        assert_eq!(
            market_source(Some(&MarketSourceId::feed("desk"))),
            MarketSource::Feed("desk".to_string())
        );

        // Two panes, two sources, one process: resolving one never depends on the other.
        // Both panes are in the same layout at the same time, and the feed pane keeps the
        // feed while the provider pane stays on ccxt.
        with_test_feeds_file(|path| {
            std::fs::write(path, feed_file(true, true)).expect("feed file");
            feed_sources::reload();

            let feed_pane = resolve(Some(&MarketSourceId::feed("desk")));
            let provider_pane = resolve(Some(&MarketSourceId::Ccxt));
            assert_ne!(feed_pane.effective, provider_pane.effective);
            assert_eq!(
                feed_pane.effective,
                MarketSourceId::feed("desk"),
                "a declared feed is its own source"
            );
            assert!(feed_pane.note.is_none(), "nothing to explain");
            assert_eq!(provider_pane.effective, MarketSourceId::Ccxt);
            assert_eq!(
                market_source(Some(&feed_pane.effective)),
                MarketSource::Feed("desk".to_string())
            );
            assert_eq!(
                market_source(Some(&provider_pane.effective)),
                MarketSource::Local
            );
        });
    }
}
