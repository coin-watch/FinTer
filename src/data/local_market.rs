//! Local, unauthenticated market data straight from the venue through ccxt.
//!
//! FinTer has always compiled a ccxt adapter for every catalog venue, but only
//! used it for authenticated calls (`fetch_balance`, order placement): candles,
//! tickers, the tape, depth and the symbol catalog all came from the CoinWatch
//! gateway. That made a build with no backend useless — every pane rendered
//! "No API service URL configured" — even though the venue endpoints the data
//! comes from are public. Guest Mode has to work with no account and no
//! backend, so this module fetches the same data directly from the venue.
//!
//! Three rules keep the module honest:
//!
//! - **No credentials.** Clients are created with no key, secret or password and
//!   only call public endpoints. Anything authenticated stays in
//!   [`crate::data::exchange_balance`] and the trade desk.
//! - **No panics on the network path.** Venue errors, empty books and unknown
//!   symbols come back as `Err` or an empty vector and are logged; a pane shows
//!   an empty state, never a spinner that cannot end.
//! - **One client per venue account.** [`DeskMarket::ccxt_type`] selects the
//!   account type and the cached client is shared by every pane on that venue, so
//!   ccxt's rate limiter sees the whole process's traffic instead of one budget
//!   per pane.
//!
//! Freshness is bounded by REST polling: this ccxt release ships no WebSocket
//! (`watch_*`) surface, so [`super::local_feed`] owns the cadence and this module
//! only answers requests. The symbol list is cached separately (see
//! [`MARKETS_TTL`]) because `load_markets` returns thousands of markets and
//! polling it per update would dominate the venue's rate limit.
//!
//! # What per-pane polling costs
//!
//! Panes own their own [`crate::data::bridge::Bridge`], so two chart panes on the
//! same pair run two pollers. They share the client (and therefore the rate
//! limiter, which sleeps instead of failing), but not the requests: N panes on one
//! pair cost about N polls per interval. [`super::local_feed`] documents the
//! intervals picked to keep that inside a venue's public limits; sharing one
//! process-wide stream per (venue, symbol, channels) is deliberately out of scope
//! for this change.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use ccxt::types::{Market, OHLCV, OrderBook as CcxtOrderBook, Ticker, Trade};
use ccxt::{Config, Params, TypedExchange, TypedExchangeExt};
use tracing::{debug, warn};

use crate::data::models::{OhlcvCandle, SymbolInfo};
use crate::data::orderbook::{OrderBook, PriceLevel};
use crate::data::products::MarketType;
use crate::data::tick::{TradeSide, UnifiedTick};
use crate::data::trade_store::DeskMarket;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Environment variable that selects where market data comes from.
///
/// `auto` (default), `local` or `gateway`; see [`MarketSource::resolve`].
pub const SOURCE_ENV: &str = "FINTER_MARKET_SOURCE";

/// How long a venue's market list is trusted before `load_markets` runs again.
///
/// Eight hours is the compromise between two costs: refetching thousands of
/// markets per poll (expensive, and on some venues rate-limit heavy) and listing a
/// pair that was launched after the app started (rare). A symbol the cache does
/// not know is passed through to the venue unchanged, so a new listing still works
/// on the first request — it just is not offered in the catalog until the next
/// refresh.
const MARKETS_TTL: Duration = Duration::from_secs(8 * 60 * 60);

/// Rows asked for per `fetch_ohlcv` call while building a candle window.
///
/// Small enough that a venue which truncates a page still answers the *newest* rows
/// of the span (OKX caps at 300), large enough that a 500-candle chart bootstrap
/// costs two requests instead of five.
const PAGE_SPAN_ROWS: i64 = 300;

/// Upper bound on candle pages one history request may cost.
///
/// Sizes [`MAX_CANDLES`] at [`PAGE_SPAN_ROWS`] rows per page (5000 / 300 = 17), so a
/// full backfill fits, while a venue that ignores `since` still terminates after one
/// or two pages instead of looping.
const MAX_CANDLE_PAGES: usize = 24;

/// Largest candle window a single request may ask for.
const MAX_CANDLES: u32 = 5_000;

/// Largest book depth a single request may ask for.
const MAX_BOOK_DEPTH: u32 = 500;

/// Per-symbol ticker fallback bound.
///
/// Venues without `fetchTickers` answer the watchlist one symbol at a time; a
/// watchlist longer than this keeps the per-pane ticker bridges (one request per
/// track) rather than firing dozens of requests in one poll.
const PER_SYMBOL_TICKER_LIMIT: usize = 40;

/// Socket timeout for a market-data request.
const REQUEST_TIMEOUT_MS: i64 = 10_000;

// ---------------------------------------------------------------------------
// Source selection
// ---------------------------------------------------------------------------

/// Which market-data source a build should use.
///
/// Parsed from [`SOURCE_ENV`]. `Auto` is the venue: market data comes from ccxt —
/// WebSockets through [`crate::data::pro_stream`] where the build has a socket
/// adapter, REST polling through [`crate::data::local_feed`] otherwise. A backend
/// origin no longer changes that; the CoinWatch gateway is used only when
/// `FINTER_MARKET_SOURCE=gateway` asks for it, and a declared feed when
/// `FINTER_MARKET_SOURCE=feed` does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MarketSource {
    /// Read market data straight from the venue through ccxt (socket or REST).
    ///
    /// The default, whatever the backend settings say: CoinWatch stopped relaying
    /// realtime market data, and a venue the app can already reach is a better
    /// source than a relay that may refuse. The gateway stays available, but only
    /// because someone asked for it.
    #[default]
    Auto,
    /// Always read market data straight from the venue through ccxt.
    Local,
    /// Always read market data from the CoinWatch gateway (the historical
    /// behaviour). Still the only source for data ccxt cannot serve, e.g. the
    /// news and market-cap endpoints.
    Gateway,
    /// Read market data from a declared custom feed
    /// ([`crate::data::feed_sources`]), by id.
    ///
    /// An empty id means "the file's `default` entry"; [`configured_source`]
    /// resolves it once at startup so the rest of the app never has to.
    Feed(String),
}

/// Where one market-data request is served from.
///
/// [`MarketSource::resolve`] produces this; consumers should match on it rather
/// than re-deriving the rule, so a forced source keeps meaning the same thing
/// everywhere.
///
/// Owned rather than borrowed: the source is a live preference now (the settings page
/// can change it under a running pane), so a route may outlive the value it came from.
/// Only the feed variant carries a string, so a render-path decision allocates nothing
/// in the two common cases.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarketRoute {
    /// ccxt REST polling (see [`super::local_feed`]).
    Local,
    /// CoinWatch REST/WebSocket.
    Gateway,
    /// A declared custom feed, by id (see [`super::feed_sources`]).
    Feed(String),
}

impl MarketRoute {
    /// See [`backend_expected`]: true only for the gateway route.
    ///
    /// Kept on the route so the answer is a pure function of the decision, which is
    /// what makes the local/feed/gateway × configured/unconfigured matrix testable
    /// without touching the environment.
    pub fn backend_expected(&self) -> bool {
        matches!(self, MarketRoute::Gateway)
    }

    /// See [`venue_catalog_available`]: every source that addresses a venue itself.
    pub fn venue_catalog_available(&self) -> bool {
        matches!(self, MarketRoute::Local | MarketRoute::Feed(_))
    }
}

impl MarketSource {
    /// Parse a [`SOURCE_ENV`] value.
    ///
    /// Case-insensitive. `feed:<id>` selects a declared custom feed and a bare
    /// `feed` selects the file's `default` entry (see [`configured_source`]).
    /// Anything unrecognised (including an empty value) means
    /// [`MarketSource::Auto`] so a typo cannot silently disable market data.
    pub fn parse(raw: &str) -> Self {
        let raw = raw.trim();
        let lowered = raw.to_ascii_lowercase();
        match lowered.as_str() {
            "local" => MarketSource::Local,
            "gateway" => MarketSource::Gateway,
            "" | "auto" => MarketSource::Auto,
            "feed" => MarketSource::Feed(String::new()),
            other => match other.strip_prefix("feed:") {
                // Feed ids are slugs (`[a-z0-9-]`), so lower-casing cannot lose
                // information the validator would have accepted.
                Some(id) => MarketSource::Feed(id.trim().to_string()),
                None => MarketSource::Auto,
            },
        }
    }

    /// Serde-ish name used in logs and diagnostics.
    pub fn as_str(&self) -> String {
        match self {
            MarketSource::Auto => "auto".to_string(),
            MarketSource::Local => "local".to_string(),
            MarketSource::Gateway => "gateway".to_string(),
            MarketSource::Feed(id) if id.is_empty() => "feed".to_string(),
            MarketSource::Feed(id) => format!("feed:{id}"),
        }
    }

    /// Decide the source.
    ///
    /// Deliberately not a function of the backend URL: `auto` means the venue, always
    /// ([`MarketSource::Auto`]). Callers used to pass "is a gateway configured?" in
    /// here, which made market data depend on account settings; the only thing that
    /// selects the gateway now is an explicit `FINTER_MARKET_SOURCE=gateway`.
    pub fn resolve(&self) -> MarketRoute {
        match self {
            MarketSource::Auto | MarketSource::Local => MarketRoute::Local,
            MarketSource::Gateway => MarketRoute::Gateway,
            MarketSource::Feed(id) => MarketRoute::Feed(id.clone()),
        }
    }
}

// ---------------------------------------------------------------------------
// Preference: env > settings file > built-in default
// ---------------------------------------------------------------------------

/// Where a market-data preference came from.
///
/// Carried all the way to the settings page, because a user who picked "WebSocket"
/// and got REST polling must be able to see *why* — the answer is always one of these
/// three, and never a mystery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefOrigin {
    /// An environment variable at launch; it wins over everything and the UI says so.
    Environment,
    /// The settings file (`marketSource` / `marketTransport`).
    Settings,
    /// Nothing was configured: the built-in default.
    Default,
}

/// A resolved preference plus where it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preference<T> {
    pub value: T,
    pub origin: PrefOrigin,
    /// The raw value of the variable that won, for an honest UI line.
    pub env_value: Option<String>,
}

/// How the local ccxt source delivers live updates.
///
/// The same vocabulary the settings page offers and `FINTER_MARKET_TRANSPORT` accepts:
/// a socket subscription, or the REST pollers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportChoice {
    /// `watch_*` subscriptions through [`crate::data::pro_stream`].
    Ws,
    /// The pollers in [`crate::data::local_feed`].
    Rest,
}

impl TransportChoice {
    pub fn as_str(self) -> &'static str {
        match self {
            TransportChoice::Ws => "ws",
            TransportChoice::Rest => "rest",
        }
    }

    /// Parse the settings/env vocabulary, accepting the aliases the env always took.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ws" | "websocket" | "socket" => Some(TransportChoice::Ws),
            "rest" | "http" | "poll" => Some(TransportChoice::Rest),
            _ => None,
        }
    }
}

/// The settings-file half of the preference, updated when settings commit.
///
/// Behind a plain mutex: it is written a handful of times per session and read on
/// render paths, so an uncontended lock is cheaper than the atomics it would replace.
#[derive(Debug, Default)]
struct SettingsPrefs {
    source: Option<String>,
    transport: Option<String>,
}

fn settings_prefs() -> &'static std::sync::Mutex<SettingsPrefs> {
    static PREFS: std::sync::Mutex<SettingsPrefs> = std::sync::Mutex::new(SettingsPrefs {
        source: None,
        transport: None,
    });
    &PREFS
}

/// Apply the market preferences stored in the settings record.
///
/// Called when settings load and on every commit, so a change in the settings page
/// takes effect without a restart: the next route decision, catalog load and bridge
/// start see the new value. `None`/an empty string means "not configured", which keeps
/// the built-in default.
pub fn apply_settings(source: Option<&str>, transport: Option<&str>) {
    let mut prefs = settings_prefs()
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let next = SettingsPrefs {
        source: source
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        transport: transport
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
    };
    if prefs.source != next.source || prefs.transport != next.transport {
        tracing::info!(
            "market preferences: source={:?} transport={:?}",
            next.source,
            next.transport
        );
        *prefs = next;
    }
}

/// The environment's source override, read once (the process env cannot change here).
fn env_source() -> Option<&'static str> {
    static ENV: OnceLock<Option<String>> = OnceLock::new();
    ENV.get_or_init(|| {
        std::env::var(SOURCE_ENV)
            .ok()
            .map(|raw| raw.trim().to_string())
            .filter(|raw| !raw.is_empty())
    })
    .as_deref()
}

/// The environment's transport override, read once.
fn env_transport() -> Option<&'static str> {
    static ENV: OnceLock<Option<String>> = OnceLock::new();
    ENV.get_or_init(|| {
        std::env::var(crate::data::pro_stream::TRANSPORT_ENV)
            .ok()
            .map(|raw| raw.trim().to_string())
            .filter(|raw| !raw.is_empty())
    })
    .as_deref()
}

/// Resolve the source preference: env, then settings, then the built-in default.
///
/// Pure over its two inputs so the precedence matrix is a unit test instead of a
/// claim. An *unrecognised* env value does not win: [`MarketSource::parse`] folds it
/// to `auto`, and a typo must not look like a deliberate choice in the UI.
pub fn resolve_source(env: Option<&str>, settings: Option<&str>) -> Preference<MarketSource> {
    if let Some(raw) = env.map(str::trim).filter(|raw| !raw.is_empty()) {
        if let Some(value) = parse_source_choice(raw) {
            return Preference {
                value,
                origin: PrefOrigin::Environment,
                env_value: Some(raw.to_string()),
            };
        }
        tracing::warn!(
            "{SOURCE_ENV}=`{raw}` is not one of auto|local|gateway|feed:<id>; ignoring it"
        );
    }
    if let Some(raw) = settings.map(str::trim).filter(|raw| !raw.is_empty())
        && let Some(value) = parse_source_choice(raw)
    {
        return Preference {
            value,
            origin: PrefOrigin::Settings,
            env_value: None,
        };
    }
    Preference {
        value: MarketSource::Local,
        origin: PrefOrigin::Default,
        env_value: None,
    }
}

/// Parse a stored/env source, folding `auto` onto the venue it means.
///
/// `None` is an unrecognised value: [`MarketSource::parse`] folds a typo to `auto`,
/// which would otherwise look deliberate.
fn parse_source_choice(raw: &str) -> Option<MarketSource> {
    match MarketSource::parse(raw) {
        MarketSource::Auto if raw.trim().eq_ignore_ascii_case("auto") => Some(MarketSource::Local),
        MarketSource::Auto => None,
        other => Some(other),
    }
}

/// Resolve the transport preference, with the same precedence.
pub fn resolve_transport(env: Option<&str>, settings: Option<&str>) -> Preference<TransportChoice> {
    if let Some(raw) = env.map(str::trim).filter(|raw| !raw.is_empty()) {
        match TransportChoice::parse(raw) {
            Some(value) => {
                return Preference {
                    value,
                    origin: PrefOrigin::Environment,
                    env_value: Some(raw.to_string()),
                };
            }
            None => tracing::warn!(
                "{}",
                format!(
                    "{} = `{raw}` is not one of ws|rest; ignoring it",
                    crate::data::pro_stream::TRANSPORT_ENV
                )
            ),
        }
    }
    if let Some(raw) = settings.map(str::trim).filter(|raw| !raw.is_empty())
        && let Some(value) = TransportChoice::parse(raw)
    {
        return Preference {
            value,
            origin: PrefOrigin::Settings,
            env_value: None,
        };
    }
    Preference {
        // A socket wherever the build has one: the same default the transport used
        // before this was configurable.
        value: TransportChoice::Ws,
        origin: PrefOrigin::Default,
        env_value: None,
    }
}

/// The source this process will use right now, resolved from the live preference.
///
/// A bare `feed` and a `feed:<id>` whose file no longer lists it both fall back to the
/// venue: removing a feed in the settings page must not leave every pane pointed at a
/// source that cannot answer.
pub fn source_preference() -> Preference<MarketSource> {
    let settings = settings_prefs()
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .source
        .clone();
    let mut preference = resolve_source(env_source(), settings.as_deref());
    preference.value = normalise_feed(preference.value);
    preference
}

/// The transport this process will use right now.
pub fn transport_preference() -> Preference<TransportChoice> {
    let settings = settings_prefs()
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .transport
        .clone();
    resolve_transport(env_transport(), settings.as_deref())
}

/// Resolve a bare `feed` and a vanished feed id against the feed file.
fn normalise_feed(source: MarketSource) -> MarketSource {
    let MarketSource::Feed(id) = &source else {
        return source;
    };
    let registry = super::feed_sources::registry();
    let declared: Vec<String> = registry
        .feeds()
        .iter()
        .map(|feed| feed.id.clone())
        .collect();
    resolve_feed(id, &declared, registry.default_id())
}

/// Resolve a feed id against the ids the file actually declares.
///
/// Pure over the declared list so the fallback rules are unit tests rather than
/// claims. An empty id means the file's `default`. A feed that is not declared — the
/// usual case after the settings page deletes it — falls back to the venue instead of
/// leaving every pane pointed at a source that cannot answer.
fn resolve_feed(id: &str, declared: &[String], default: Option<&str>) -> MarketSource {
    let wanted = if id.trim().is_empty() {
        default
    } else {
        Some(id.trim())
    };
    match wanted {
        Some(id) if declared.iter().any(|candidate| candidate == id) => {
            MarketSource::Feed(id.to_string())
        }
        Some(id) => {
            tracing::warn!(
                "market data source names feed `{id}`, which the feed file does not list; \
                 using the venue"
            );
            MarketSource::Local
        }
        None => {
            tracing::warn!(
                "market data source is `feed` but no feed file declares a `default`; \
                 using the venue"
            );
            MarketSource::Local
        }
    }
}

/// The process-wide source, for callers that only need the value.
pub fn current_source() -> MarketSource {
    source_preference().value
}

/// Where market data for this process comes from right now.
///
/// The process-level view of [`MarketSource::resolve`], for callers that have no
/// pane config: the symbol catalog, and the empty-state predicates. A market pane
/// decides from its own [`crate::data::bridge::BridgeConfig`], which carries the
/// gateway URL it should talk to — see `BridgeConfig::market_route` — so a config
/// that names its own gateway never falls back to venue polling.
///
/// The relay cutoff is folded in here for the one source that can still be forced to
/// a relay: a build running `FINTER_MARKET_SOURCE=gateway` whose relay answered "no
/// market data" has already handed its panes to ccxt
/// ([`crate::data::bridge::relay_unavailable`]), so the process-level answer follows
/// the panes — catalog from `load_markets`, no "backend problem" report — instead of
/// claiming a source that refused. `auto` needs none of this: it is the venue.
pub fn route() -> MarketRoute {
    let route = current_source().resolve();
    match route {
        MarketRoute::Gateway if crate::data::bridge::relay_unavailable() => MarketRoute::Local,
        other => other,
    }
}

/// True when a configured backend is what is *supposed* to serve market data.
///
/// Only the gateway needs a CoinWatch origin. Local ccxt polling and a declared feed
/// are sources in their own right, so "no API URL configured" is not a fault for
/// them and nothing about the backend should be reported as broken while they are
/// serving the panes. Callers that report backend trouble — the exchange catalog's
/// failure flag, the guest banner — ask this rather than inferring it from
/// [`market_data_available`], which is true for a working feed too.
pub fn backend_expected() -> bool {
    route().backend_expected()
}

/// True when this source can build a symbol catalog from the venue itself.
///
/// Local ccxt polling and a declared feed both address venues directly, so
/// `load_markets` is the catalog; the gateway builds it from `/api/v1/symbols`
/// instead. A feed counts: its panes need exchange and symbol lists exactly like a
/// venue-backed pane, and leaving it on the compiled fallback lists would strand a
/// feed-only guest with no symbol search.
pub fn venue_catalog_available() -> bool {
    route().venue_catalog_available()
}

/// True when the guest banner has a market-data problem to report.
///
/// Pure over the resolved route and the two flags the UI already holds, so the rule
/// is testable without a window. A local or feed source never warns — it is serving
/// the panes — while the gateway warns both when no origin is configured at all and
/// when the configured origin could not be reached. The banner picks its wording
/// from [`market_data_available`], which is false in the first case only.
pub fn market_data_problem(
    route: MarketRoute,
    backend_configured: bool,
    gateway_failed: bool,
) -> bool {
    match route {
        MarketRoute::Local | MarketRoute::Feed(_) => false,
        MarketRoute::Gateway => !backend_configured || gateway_failed,
    }
}

/// True when the market panes have somewhere to get data from.
///
/// This is the predicate the chart/ticker/tape/book empty states should use
/// instead of [`crate::data::client::is_api_url_configured`]: in local mode there
/// is no backend URL and still plenty of data. Panels that genuinely need the
/// backend (news, market cap) keep the URL check.
pub fn market_data_available() -> bool {
    match route() {
        MarketRoute::Local => true,
        // A declared feed is a source in its own right: the pane renders its data
        // or the feed's own actionable error, never a "configure the backend" hint.
        MarketRoute::Feed(_) => true,
        MarketRoute::Gateway => crate::data::client::is_api_url_configured(),
    }
}

// ---------------------------------------------------------------------------
// One request target
// ---------------------------------------------------------------------------

/// A market-data request target: venue, FinTer symbol and catalog product.
///
/// `symbol` stays in FinTer's own vocabulary (`BTC/USDT`, `BTC/USDT:USDT`,
/// `BTC/USD:BTC`); [`resolve_symbol`] maps it onto whatever the venue lists.
#[derive(Clone, Copy, Debug)]
pub struct Venue<'a> {
    pub exchange: &'a str,
    pub symbol: &'a str,
    /// Catalog product family the caller asked for.
    pub product: MarketType,
}

impl<'a> Venue<'a> {
    pub fn new(exchange: &'a str, symbol: &'a str, product: MarketType) -> Self {
        Self {
            exchange,
            symbol,
            product,
        }
    }
}

// ---------------------------------------------------------------------------
// Client cache
// ---------------------------------------------------------------------------

/// Cache key: one client per (venue id, ccxt account type).
///
/// `DeskMarket::ccxt_type` collapses the catalog vocabulary onto the account types
/// ccxt understands (`spot`, `swap`), which is what decides which market family
/// `load_markets` returns on a unified venue.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ClientKey {
    exchange: String,
    account_type: &'static str,
}

struct CachedClient {
    exchange: String,
    account_type: &'static str,
    client: Box<dyn TypedExchange>,
    /// `load_markets` result, shared by reference so a poll loop does not clone
    /// thousands of markets per request.
    markets: Option<Arc<Vec<Market>>>,
    markets_loaded_at: Option<Instant>,
}

type ClientHandle = Arc<tokio::sync::Mutex<CachedClient>>;
type ClientCache = HashMap<ClientKey, ClientHandle>;

impl CachedClient {
    /// Drop this client from the process-wide cache.
    ///
    /// Called when the client has proven unusable (a load that yields no markets), so
    /// the next request builds a fresh one instead of inheriting the broken instance.
    /// Requests already holding this handle finish on it; only new lookups see the
    /// fresh client, which is exactly the granularity we need.
    fn evict(&self) {
        let key = ClientKey {
            exchange: self.exchange.clone(),
            account_type: self.account_type,
        };
        with_clients(|cache| {
            cache.remove(&key);
        });
    }
}

/// Process-wide client cache.
///
/// The typed ccxt methods take `&mut self`, so each client sits behind its own
/// `tokio::sync::Mutex`: two venues poll in parallel, two panes on one venue take
/// turns (which is what their shared rate limiter expects). The map itself is a
/// plain `std::sync::Mutex` held only for a lookup — never across an `.await`.
static CLIENTS: OnceLock<Mutex<ClientCache>> = OnceLock::new();

fn clients() -> &'static Mutex<ClientCache> {
    CLIENTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn with_clients<T>(f: impl FnOnce(&mut ClientCache) -> T) -> T {
    let mut cache = clients()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    f(&mut cache)
}

fn client_key(exchange: &str, product: MarketType) -> ClientKey {
    let exchange = exchange.trim().to_ascii_lowercase();
    let account_type = DeskMarket::from_product(product).ccxt_type(&exchange);
    ClientKey {
        exchange,
        account_type,
    }
}

fn new_client(key: &ClientKey) -> Option<Box<dyn TypedExchange>> {
    let mut config = Config::new()
        // ccxt's own limiter: it sleeps between calls instead of letting the venue
        // answer with a 429. Required now that polling replaces server-side
        // fan-out.
        .enable_rate_limit(true)
        .timeout_ms(REQUEST_TIMEOUT_MS);
    // Dedicated derivative adapters (`*usdm`, `*coinm`, `*futures`) bind their own
    // account type; for unified venues the account type decides which market
    // family loads. Same rule `exchange_balance` uses.
    if !DeskMarket::is_dedicated_futures_exchange(&key.exchange) {
        config = config.option_str("defaultType", key.account_type);
    }
    ccxt::from_id(&key.exchange, config.into_option())
}

/// The cached client for `(exchange, product)`, created on first use.
///
/// Two concurrent first calls may build two clients; the first inserted wins and
/// the loser is dropped, so every caller after that shares one instance.
async fn client_for(exchange: &str, product: MarketType) -> anyhow::Result<ClientHandle> {
    let key = client_key(exchange, product);
    if key.exchange.is_empty() {
        anyhow::bail!("No exchange selected");
    }
    if let Some(handle) = with_clients(|cache| cache.get(&key).cloned()) {
        return Ok(handle);
    }
    let client = new_client(&key).ok_or_else(|| {
        anyhow::anyhow!(
            "{} is not included in this build of ccxt",
            key.exchange.to_uppercase()
        )
    })?;
    let created = Arc::new(tokio::sync::Mutex::new(CachedClient {
        exchange: key.exchange.clone(),
        account_type: key.account_type,
        client,
        markets: None,
        markets_loaded_at: None,
    }));
    Ok(with_clients(|cache| {
        cache.entry(key).or_insert(created).clone()
    }))
}

/// `load_markets` once per client, refreshed after [`MARKETS_TTL`].
async fn ensure_markets(entry: &mut CachedClient) -> anyhow::Result<Arc<Vec<Market>>> {
    let fresh = entry
        .markets_loaded_at
        .map(|at| at.elapsed() < MARKETS_TTL)
        .unwrap_or(false);
    if fresh && let Some(markets) = &entry.markets {
        return Ok(Arc::clone(markets));
    }

    // `reload` tells ccxt to refetch; the first call only needs to load.
    let reload = entry.markets_loaded_at.is_some();
    entry.client.load_markets(reload).await;
    let mut markets = entry.client.markets();
    if markets.is_empty() {
        // A load can be cut short: ccxt fills its market map before the request
        // finishes, so a task cancelled mid-`load_markets` (a pane being dropped, a
        // socket channel giving up) leaves a client whose next `load_markets(false)`
        // returns that half-filled map *instantly* — no request, no error, no markets.
        // The same shape appears when a venue answers with an empty list once. Force
        // one real reload before believing it, otherwise a single hiccup poisons this
        // (venue, account type) for the rest of the process.
        warn!(
            "local market: {} ({}) has no markets after a load — reloading once",
            entry.exchange.to_uppercase(),
            entry.account_type
        );
        entry.client.load_markets(true).await;
        markets = entry.client.markets();
    }
    if markets.is_empty() {
        // Still nothing: this client is not going to serve anything, so drop it instead
        // of letting every later poll repeat the same instant failure. The next request
        // builds a fresh one.
        entry.evict();
        anyhow::bail!(
            "{} ({}) returned no markets",
            entry.exchange.to_uppercase(),
            entry.account_type
        );
    }
    let markets = Arc::new(markets);
    entry.markets = Some(Arc::clone(&markets));
    entry.markets_loaded_at = Some(Instant::now());
    Ok(markets)
}

/// Client + venue symbol for one request, with markets already loaded.
async fn prepare(venue: Venue<'_>) -> anyhow::Result<(ClientHandle, String)> {
    let client = client_for(venue.exchange, venue.product).await?;
    let unified = {
        let mut entry = client.lock().await;
        let markets = ensure_markets(&mut entry).await?;
        resolve_symbol(&markets, venue.symbol, venue.product)
    };
    Ok((client, unified))
}

// ---------------------------------------------------------------------------
// Symbol resolution (pure)
// ---------------------------------------------------------------------------

/// Split a FinTer symbol into `(base, quote, settle)`.
///
/// FinTer keeps the ccxt unified shape: `BTC/USDT` (spot), `BTC/USDT:USDT`
/// (USDⓈ-margined) and `BTC/USD:BTC` (coin-margined). The settle suffix is what
/// separates the two derivative families, so it is kept, upper-cased.
fn split_symbol(symbol: &str) -> (String, String, Option<String>) {
    let (pair, settle) = match symbol.split_once(':') {
        Some((pair, settle)) => (pair, Some(settle.trim().to_ascii_uppercase())),
        None => (symbol, None),
    };
    let (base, quote) = pair.split_once('/').unwrap_or((pair, ""));
    (
        base.trim().to_ascii_uppercase(),
        quote.trim().to_ascii_uppercase(),
        settle,
    )
}

/// The product family a ccxt market belongs to, `None` for options and anything
/// else FinTer does not trade.
fn market_product(market: &Market) -> Option<MarketType> {
    if market.option {
        return None;
    }
    if market.spot {
        return Some(MarketType::Spot);
    }
    if market.swap {
        return Some(MarketType::Swap);
    }
    if market.future {
        return Some(MarketType::Future);
    }
    MarketType::parse_gateway(&market.market_type)
}

/// Resolve a FinTer symbol onto the unified symbol the venue actually lists.
///
/// The rules, in order, and why each exists:
///
/// 1. A symbol that is already a unified symbol **of the requested family** on this
///    venue resolves to itself. A saved layout, a REST caller and the catalog all
///    speak unified symbols, so the common case must not depend on base/quote
///    parsing. The family check matters: asking a futures desk for a pair must not
///    silently land on that venue's spot book just because the spot symbol is the
///    shorter string.
/// 2. Base and quote must match. Without this, `BTC/USD:BTC` would happily resolve
///    to `BTC/USDT:USDT` on a venue that lists both.
/// 3. The product family must match: a spot request never resolves to a
///    derivative and a derivative request never resolves to spot. `swap` and
///    `future` are neighbours inside the derivative family (a venue may tag its
///    perpetuals either way), so within derivatives the exact product only
///    influences the ranking.
/// 4. A settle suffix must match when one is given — that is what keeps COIN-M
///    (`BTC/USD:BTC`) and USDⓈ-M (`BTC/USDT:USDT`) apart. A derivative request
///    without a settle prefers the linear contract (settle == quote), which is what
///    a bare `BTC/USDT` on a futures desk means; when the venue lists only the
///    inverse contract for that pair, the inverse is used instead of an empty pane.
/// 5. An active market gets a small nudge over a delisted sibling, and remaining
///    ties break on the symbol text so the answer never depends on the order the
///    venue happens to list its markets in.
///
/// Falls back to `symbol` unchanged when nothing matches, so the caller still
/// sends the venue a request and gets its own `BadSymbol` error instead of FinTer
/// inventing a symbol.
pub fn resolve_symbol(markets: &[Market], symbol: &str, product: MarketType) -> String {
    let wanted = symbol.trim();
    if wanted.is_empty() || markets.is_empty() {
        return wanted.to_string();
    }
    let same_family = |market: &Market| {
        market_product(market)
            .map(|candidate| candidate.is_derivative() == product.is_derivative())
            .unwrap_or(false)
    };
    if let Some(exact) = markets
        .iter()
        .find(|market| market.symbol.eq_ignore_ascii_case(wanted) && same_family(market))
    {
        return exact.symbol.clone();
    }

    let (base, quote, settle) = split_symbol(wanted);
    if base.is_empty() || quote.is_empty() {
        return wanted.to_string();
    }

    let mut best: Option<(&Market, i32)> = None;
    for market in markets {
        if !market.base.eq_ignore_ascii_case(&base) || !market.quote.eq_ignore_ascii_case(&quote) {
            continue;
        }
        let Some(candidate) = market_product(market) else {
            continue;
        };
        // Rule 3: same family, or nothing.
        if candidate.is_derivative() != product.is_derivative() {
            continue;
        }
        // Rule 4: an explicit settle must match.
        let market_settle = market
            .settle
            .as_deref()
            .map(|value| value.trim().to_ascii_uppercase());
        if let Some(wanted_settle) = &settle
            && market_settle.as_deref() != Some(wanted_settle.as_str())
        {
            continue;
        }

        let mut score = 0;
        if candidate == product {
            score += 8;
        }
        if settle.is_some() {
            score += 4;
        } else if product.is_derivative() {
            // No settle asked for: a bare derivative pair means the linear contract
            // on every unified venue FinTer ships.
            if market_settle.as_deref() == Some(quote.as_str()) {
                score += 2;
            }
        }
        if market.active {
            score += 1;
        }

        best = match best {
            Some((current, current_score))
                if score < current_score
                    || (score == current_score && current.symbol <= market.symbol) =>
            {
                Some((current, current_score))
            }
            _ => Some((market, score)),
        };
    }

    best.map(|(market, _)| market.symbol.clone())
        .unwrap_or_else(|| wanted.to_string())
}

// ---------------------------------------------------------------------------
// Model mapping (pure)
// ---------------------------------------------------------------------------

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

/// Venues report seconds or milliseconds depending on the adapter; FinTer is
/// always milliseconds.
fn to_millis(raw: i64) -> i64 {
    if raw > 0 && raw < 10_000_000_000 {
        raw * 1_000
    } else {
        raw
    }
}

/// Map one ccxt OHLCV row onto a FinTer candle.
///
/// Rows with a non-positive timestamp or a non-finite/non-positive price are
/// dropped: venues do emit zeroed rows for illiquid windows, and one NaN high
/// poisons every indicator downstream.
pub fn ohlcv_to_candle(row: &OHLCV) -> Option<OhlcvCandle> {
    let timestamp = to_millis(row[0] as i64);
    let (open, high, low, close, volume) = (row[1], row[2], row[3], row[4], row[5]);
    if timestamp <= 0
        || !open.is_finite()
        || !high.is_finite()
        || !low.is_finite()
        || !close.is_finite()
        || !volume.is_finite()
        || open <= 0.0
        || high <= 0.0
        || low <= 0.0
        || close <= 0.0
        || volume < 0.0
    {
        return None;
    }
    Some(OhlcvCandle {
        timestamp,
        open,
        high,
        low,
        close,
        volume,
    })
}

/// Merge `incoming` into `target`: upsert by timestamp, oldest first.
///
/// A candle that is already present is replaced, not appended — the same window
/// arrives again and again while it forms, and the newest snapshot has to win.
/// Sorting once per batch keeps this O(n log n) on the batch instead of an O(n)
/// insert per candle, which matters for a 5000-candle history merge on the chart
/// boot path.
pub fn merge_candles(target: &mut Vec<OhlcvCandle>, incoming: &[OhlcvCandle]) {
    if incoming.is_empty() {
        return;
    }
    let mut merged = std::mem::take(target);
    merged.reserve(incoming.len());
    merged.extend_from_slice(incoming);
    // Stable sort: for equal timestamps the existing row comes first and the
    // incoming one last, so the single pass below keeps the incoming snapshot.
    merged.sort_by_key(|candle| candle.timestamp);

    let mut folded: Vec<OhlcvCandle> = Vec::with_capacity(merged.len());
    for candle in merged {
        match folded.last_mut() {
            Some(last) if last.timestamp == candle.timestamp => *last = candle,
            _ => folded.push(candle),
        }
    }
    *target = folded;
}

/// Turn a ccxt book side into FinTer levels, dropping unusable rows.
fn map_side(rows: &[[f64; 2]], descending: bool) -> Vec<PriceLevel> {
    let mut levels: Vec<PriceLevel> = rows
        .iter()
        .filter(|[price, amount]| {
            price.is_finite() && amount.is_finite() && *price > 0.0 && *amount > 0.0
        })
        .map(|[price, amount]| PriceLevel::new(*price, *amount))
        .collect();
    // ccxt does not promise side order on every adapter, and the panel's depth bars
    // assume best-first, so sort here rather than trusting the venue.
    levels.sort_by(|a, b| {
        if descending {
            b.price.total_cmp(&a.price)
        } else {
            a.price.total_cmp(&b.price)
        }
    });
    levels
}

/// Map a ccxt book snapshot onto FinTer's [`OrderBook`].
pub fn map_order_book(exchange: &str, symbol: &str, book: &CcxtOrderBook) -> OrderBook {
    let timestamp_ms = book
        .timestamp
        .map(to_millis)
        .filter(|timestamp| *timestamp > 0)
        .unwrap_or_else(now_ms);
    let mut mapped = OrderBook::new(
        exchange,
        symbol,
        map_side(&book.bids, true),
        map_side(&book.asks, false),
        timestamp_ms,
    );
    // FinTer's nonce is unsigned; a negative venue sequence is not a gap marker we
    // can use, so drop it instead of wrapping.
    mapped.nonce = book.nonce.and_then(|nonce| u64::try_from(nonce).ok());
    mapped
}

/// Map a ccxt ticker onto a [`UnifiedTick`] carrying 24-hour statistics.
///
/// `amount` is zero and the side is [`TradeSide::Unknown`] on purpose: a ticker is
/// not a fill, and the tape must never count a snapshot as a trade (the gateway
/// ticker path does the same).
pub fn map_ticker(exchange: &str, symbol: &str, ticker: &Ticker) -> Option<UnifiedTick> {
    let price = ticker
        .last
        .or(ticker.close)
        .filter(|price| price.is_finite() && *price > 0.0)?;
    let timestamp_ms = ticker
        .timestamp
        .map(to_millis)
        .filter(|timestamp| *timestamp > 0)
        .unwrap_or_else(now_ms);
    let open_24h = ticker
        .open
        .filter(|value| value.is_finite() && *value > 0.0);
    let mut tick = UnifiedTick::new(
        exchange,
        symbol,
        price,
        0.0,
        TradeSide::Unknown,
        timestamp_ms,
    );
    tick.change_24h_percent = ticker
        .percentage
        .filter(|value| value.is_finite())
        .or_else(|| {
            let open = open_24h?;
            Some(((price - open) / open) * 100.0)
        });
    tick.quote_volume_24h = ticker.quote_volume.filter(|value| value.is_finite());
    tick.open_24h = open_24h;
    tick.high_24h = ticker.high.filter(|value| value.is_finite());
    tick.low_24h = ticker.low.filter(|value| value.is_finite());
    Some(tick)
}

/// Map a ccxt trade side string onto FinTer's taker side.
pub fn trade_side(raw: Option<&str>) -> TradeSide {
    match raw
        .map(str::trim)
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "buy" | "b" | "bid" => TradeSide::Buy,
        "sell" | "s" | "ask" => TradeSide::Sell,
        _ => TradeSide::Unknown,
    }
}

/// Map one ccxt trade onto a [`UnifiedTick`] for the tape.
///
/// `trade_id` is carried through because it is the only reliable way to keep a
/// REST polling tape from printing the same fill twice.
pub fn map_trade(exchange: &str, symbol: &str, trade: &Trade) -> Option<UnifiedTick> {
    let price = trade
        .price
        .filter(|price| price.is_finite() && *price > 0.0)?;
    let amount = trade
        .amount
        .filter(|amount| amount.is_finite() && *amount > 0.0)?;
    let timestamp_ms = trade
        .timestamp
        .map(to_millis)
        .filter(|timestamp| *timestamp > 0)
        .unwrap_or_else(now_ms);
    let mut tick = UnifiedTick::new(
        exchange,
        symbol,
        price,
        amount,
        trade_side(trade.side.as_deref()),
        timestamp_ms,
    );
    tick.trade_id = trade.id.clone().filter(|id| !id.trim().is_empty());
    Some(tick)
}

/// Decimal places when ccxt reports them as an integer step count.
fn decimals(value: Option<f64>) -> Option<i32> {
    let value = value.filter(|value| value.is_finite() && *value >= 0.0 && *value <= 12.0)?;
    if value.fract() != 0.0 {
        return None;
    }
    Some(value as i32)
}

/// Map one ccxt market onto a catalog [`SymbolInfo`], `None` for options.
pub fn symbol_info_from_market(market: &Market) -> Option<SymbolInfo> {
    let product = market_product(market)?;
    if market.symbol.trim().is_empty() {
        return None;
    }
    let info = SymbolInfo {
        symbol: market.symbol.clone(),
        base: market.base.clone(),
        quote: market.quote.clone(),
        base_asset: Some(market.base_id.clone()).filter(|id| !id.is_empty()),
        quote_asset: Some(market.quote_id.clone()).filter(|id| !id.is_empty()),
        symbol_type: product.as_str().to_string(),
        active: market.active,
        precision: None,
        tick_size: market.limits.price.min,
        price_precision: decimals(market.precision.price),
        amount_precision: decimals(market.precision.amount),
    };
    Some(info.normalized())
}

/// Active symbol infos from a market list, deduplicated and sorted.
///
/// Sorted because the watchlist renders the catalog order and a venue's own order
/// changes between calls; a stable list keeps the list from reshuffling under the
/// cursor.
fn collect_symbol_infos(markets: &[Market]) -> Vec<SymbolInfo> {
    let mut seen = HashSet::new();
    let mut infos: Vec<SymbolInfo> = markets
        .iter()
        .filter(|market| market.active)
        .filter_map(symbol_info_from_market)
        .filter(|info| seen.insert(info.symbol.clone()))
        .collect();
    infos.sort_by(|a, b| a.symbol.cmp(&b.symbol));
    infos
}

// ---------------------------------------------------------------------------
// Candle paging (pure decision, tested without network)
// ---------------------------------------------------------------------------

/// What one `fetch_ohlcv` page told the pager.
struct PageReport {
    /// Newest bar the venue returned.
    newest: i64,
    /// Oldest bar the venue returned.
    oldest: i64,
    /// Rows the venue actually served.
    served: usize,
    /// Rows the pager asked for.
    asked: i64,
}

/// What the pager does next.
#[derive(Debug, PartialEq, Eq)]
enum PageStep {
    /// The window cannot be extended further down.
    Stop,
    /// The venue truncated the span and answered its *older* part, so the newest
    /// bars are still missing: re-ask the same window with this many rows.
    RetryWithSmallerSpan(i64),
    /// Keep extending history downwards from this exclusive upper bound.
    ContinueFrom(i64),
}

/// Upper bound on how often one request shrinks its span.
const MAX_SPAN_NARROWINGS: u32 = 2;

/// Decide the pager's next move from one page of results.
///
/// Kept as a pure function because the interesting cases are exactly the ones no
/// test can provoke over the network: a venue that truncates a span and answers its
/// old end (OKX at 300 rows) versus one that ignores `since` and answers its newest
/// page (Kraken) versus one that stops returning rows at all.
fn next_page_step(
    report: &PageReport,
    cursor: i64,
    timeframe_ms: i64,
    narrowings: u32,
) -> PageStep {
    // Two timeframes of slack: the newest bar a venue returns for "now" is the
    // forming candle, whose open can be up to one timeframe behind.
    let reached_top = report.newest.saturating_add(timeframe_ms.saturating_mul(2)) > cursor;
    if !reached_top && narrowings < MAX_SPAN_NARROWINGS && (report.served as i64) < report.asked {
        return PageStep::RetryWithSmallerSpan((report.served as i64).max(1));
    }
    if report.oldest <= 0 || report.oldest >= cursor {
        return PageStep::Stop;
    }
    PageStep::ContinueFrom(report.oldest)
}

// ---------------------------------------------------------------------------
// Fetchers
// ---------------------------------------------------------------------------

/// Candle history ending at `until` (or now), newest `limit` candles.
///
/// `until` matches the gateway's contract: the request returns the window that
/// *ends* there, so scrolling left on a chart asks for the same shape from either
/// source. The bar at `until` is excluded so a backfill never hands the chart a bar
/// it already has.
///
/// The window is filled from the newest end downwards, in [`PAGE_SPAN_ROWS`]-row
/// steps. That detail is what makes the result correct on every venue:
///
/// - A venue that honours `since` but caps a page (OKX answers at most 300 rows)
///   returns the *oldest* rows of the requested span. Asking for one huge span
///   would therefore produce a window that stops hours short of now — the chart
///   would render stale candles and look frozen. Keeping the span at the page size
///   means the first page is always the newest one, and paging only ever extends
///   history backwards.
/// - A venue that ignores `since` (Kraken) answers with its newest page, which
///   already fills the request in one call.
/// - If a venue caps *below* the span, the gap is detected and the span shrinks to
///   the page the venue actually served, so the newest bars are fetched again
///   instead of leaving a hole under `until`.
///
/// The loop is bounded by [`MAX_CANDLE_PAGES`], which covers [`MAX_CANDLES`] at the
/// span size, and by strict cursor progress, so a venue that keeps returning the
/// same rows ends the request instead of spinning.
pub async fn candles(
    venue: Venue<'_>,
    timeframe: &str,
    limit: u32,
    until: Option<i64>,
) -> anyhow::Result<Vec<OhlcvCandle>> {
    let target = limit.clamp(1, MAX_CANDLES) as usize;
    let timeframe_ms = crate::data::bridge::BridgeConfig::timeframe_to_ms(timeframe).max(1_000);
    let (client, unified) = prepare(venue).await?;

    // Exclusive upper bound of the window being filled. "Now" gets one timeframe of
    // slack so the forming candle (whose open is in the past) is included.
    let mut cursor = match until {
        Some(until) => until.max(1),
        None => now_ms().saturating_add(timeframe_ms),
    };
    let mut span_rows = PAGE_SPAN_ROWS.min(target as i64).max(1);
    let mut narrowings = 0u32;
    let mut candles: Vec<OhlcvCandle> = Vec::with_capacity(target);

    for _page in 0..MAX_CANDLE_PAGES {
        let remaining = target.saturating_sub(candles.len()) as i64;
        let ask_rows = span_rows.min(remaining.max(1)).max(1);
        let since = cursor.saturating_sub(ask_rows.saturating_mul(timeframe_ms));
        let rows = {
            let mut entry = client.lock().await;
            entry
                .client
                .fetch_ohlcv(
                    &unified,
                    Some(timeframe),
                    Some(since.max(0)),
                    Some(ask_rows),
                    Params::none(),
                )
                .await?
        };
        let batch: Vec<OhlcvCandle> = rows
            .iter()
            .filter_map(ohlcv_to_candle)
            .filter(|candle| candle.timestamp < cursor)
            .collect();
        if batch.is_empty() {
            break;
        }
        let report = PageReport {
            newest: batch
                .iter()
                .map(|candle| candle.timestamp)
                .max()
                .unwrap_or(cursor),
            oldest: batch
                .iter()
                .map(|candle| candle.timestamp)
                .min()
                .unwrap_or(cursor),
            served: batch.len(),
            asked: ask_rows,
        };
        merge_candles(&mut candles, &batch);
        if candles.len() >= target {
            break;
        }
        match next_page_step(&report, cursor, timeframe_ms, narrowings) {
            PageStep::Stop => break,
            PageStep::RetryWithSmallerSpan(rows) => {
                // The venue capped the page and answered its older rows; ask the same
                // window again at the size it actually serves.
                span_rows = span_rows.min(rows).max(1);
                narrowings += 1;
            }
            PageStep::ContinueFrom(next) => cursor = next,
        }
    }

    if candles.len() > target {
        let excess = candles.len() - target;
        candles.drain(..excess);
    }
    Ok(candles)
}

/// Level-2 book snapshot, best level first, at most `depth` rows per side.
pub async fn order_book(venue: Venue<'_>, depth: u32) -> anyhow::Result<OrderBook> {
    let (client, unified) = prepare(venue).await?;
    let limit = depth.clamp(1, MAX_BOOK_DEPTH) as i64;
    let book = {
        let mut entry = client.lock().await;
        entry
            .client
            .fetch_order_book(&unified, Some(limit), Params::none())
            .await?
    };
    let mapped = map_order_book(venue.exchange, venue.symbol, &book);
    if mapped.bids.is_empty() && mapped.asks.is_empty() {
        anyhow::bail!(
            "{} returned an empty order book for {}",
            venue.exchange.to_uppercase(),
            venue.symbol
        );
    }
    Ok(mapped)
}

/// One ticker snapshot with its 24-hour statistics.
pub async fn ticker(venue: Venue<'_>) -> anyhow::Result<UnifiedTick> {
    let (client, unified) = prepare(venue).await?;
    let ticker = {
        let mut entry = client.lock().await;
        entry.client.fetch_ticker(&unified, Params::none()).await?
    };
    map_ticker(venue.exchange, venue.symbol, &ticker).ok_or_else(|| {
        anyhow::anyhow!(
            "{} returned no price for {} ({unified})",
            venue.exchange.to_uppercase(),
            venue.symbol
        )
    })
}

/// Batch ticker snapshots, falling back to per-symbol calls.
///
/// `symbols` are FinTer symbols; the ticks carry the same FinTer symbol, not the
/// venue's unified one, so a watchlist row matches its own update. Venues that do
/// not implement `fetchTickers` (or answer with an empty map) are served one
/// symbol at a time, bounded by [`PER_SYMBOL_TICKER_LIMIT`].
pub async fn tickers(
    exchange: &str,
    product: MarketType,
    symbols: &[String],
) -> anyhow::Result<Vec<UnifiedTick>> {
    if symbols.is_empty() {
        return Ok(Vec::new());
    }
    let client = client_for(exchange, product).await?;
    let markets = {
        let mut entry = client.lock().await;
        ensure_markets(&mut entry).await?
    };
    let resolved: Vec<(&String, String)> = symbols
        .iter()
        .map(|symbol| (symbol, resolve_symbol(&markets, symbol, product)))
        .collect();
    let unified: Vec<String> = resolved.iter().map(|(_, ccxt)| ccxt.clone()).collect();

    let batch = {
        let mut entry = client.lock().await;
        entry
            .client
            .fetch_tickers(Some(unified), Params::none())
            .await
    };

    let mut ticks: Vec<UnifiedTick> = Vec::with_capacity(resolved.len());
    let mut answered: HashSet<&str> = HashSet::new();
    let mut per_symbol_requests: usize = 0;
    match batch {
        Ok(map) if !map.is_empty() => {
            for (finter, ccxt_symbol) in &resolved {
                let found = map.get(ccxt_symbol).or_else(|| {
                    map.iter()
                        .find(|(key, _)| key.eq_ignore_ascii_case(ccxt_symbol))
                        .map(|(_, ticker)| ticker)
                });
                if let Some(ticker) = found
                    && let Some(tick) = map_ticker(exchange, finter, ticker)
                {
                    ticks.push(tick);
                    answered.insert(finter.as_str());
                }
            }
        }
        Ok(_) => debug!(
            "local market: {} returned no batch tickers for {} symbols",
            exchange.to_uppercase(),
            resolved.len()
        ),
        Err(err) => debug!(
            "local market: {} does not serve batch tickers ({err}); asking per symbol",
            exchange.to_uppercase()
        ),
    }

    for (finter, ccxt_symbol) in &resolved {
        if per_symbol_requests >= PER_SYMBOL_TICKER_LIMIT {
            debug!(
                "local market: {} asked per symbol for {per_symbol_requests} tickers; stopping there",
                exchange.to_uppercase()
            );
            break;
        }
        if answered.contains(finter.as_str()) {
            continue;
        }
        per_symbol_requests += 1;
        let fetched = {
            let mut entry = client.lock().await;
            entry.client.fetch_ticker(ccxt_symbol, Params::none()).await
        };
        match fetched {
            Ok(ticker) => {
                if let Some(tick) = map_ticker(exchange, finter, &ticker) {
                    ticks.push(tick);
                }
            }
            Err(err) => debug!(
                "local market: {} ticker for {finter} failed: {err}",
                exchange.to_uppercase()
            ),
        }
    }

    Ok(ticks)
}

/// Recent executed trades for the tape, oldest first.
///
/// `limit` is the venue's page size, not a promise: polling returns the same fills
/// again between intervals, and [`super::local_feed`] de-duplicates them by
/// [`UnifiedTick::trade_id`] so each fill prints once.
pub async fn trades(
    venue: Venue<'_>,
    limit: u32,
    since: Option<i64>,
) -> anyhow::Result<Vec<UnifiedTick>> {
    let (client, unified) = prepare(venue).await?;
    let limit = limit.clamp(1, 1_000) as i64;
    let raw = {
        let mut entry = client.lock().await;
        entry
            .client
            .fetch_trades(&unified, since, Some(limit), Params::none())
            .await?
    };
    Ok(raw
        .iter()
        .filter_map(|trade| map_trade(venue.exchange, venue.symbol, trade))
        .collect())
}

/// Catalog symbols served by one venue account type.
///
/// `product` selects which ccxt account loads (`spot` or `swap`), not a hard
/// filter: a derivative adapter returns its perpetuals and dated futures, and each
/// row keeps its real [`SymbolInfo::symbol_type`]. Sorted, deduplicated, active
/// only — the watchlist renders this order directly.
pub async fn symbols(exchange: &str, product: MarketType) -> Vec<SymbolInfo> {
    match client_for(exchange, product).await {
        Ok(client) => {
            let markets = {
                let mut entry = client.lock().await;
                ensure_markets(&mut entry).await
            };
            match markets {
                Ok(markets) => collect_symbol_infos(&markets),
                Err(err) => {
                    warn!(
                        "local market: {} catalog unavailable: {err}",
                        exchange.to_uppercase()
                    );
                    Vec::new()
                }
            }
        }
        Err(err) => {
            warn!(
                "local market: {} catalog unavailable: {err}",
                exchange.to_uppercase()
            );
            Vec::new()
        }
    }
}

/// Account types to load for a venue's catalog.
///
/// One per market family the venue advertises, collapsed onto the ccxt account
/// vocabulary: a venue that lists spot and perpetuals needs two clients, a
/// dedicated derivative adapter needs one.
fn account_products(exchange: &str) -> Vec<MarketType> {
    let mut products: Vec<MarketType> = Vec::new();
    for entry in crate::data::products::products_for(exchange) {
        let product = if entry.product == MarketType::Spot {
            MarketType::Spot
        } else {
            MarketType::Swap
        };
        if !products.contains(&product) {
            products.push(product);
        }
    }
    if products.is_empty() {
        products.push(MarketType::Spot);
    }
    products
}

/// Every symbol a venue lists, across its advertised market families.
///
/// This is what the watchlist catalog is sourced from in local mode. An empty
/// result means the venue could not be reached; callers keep their built-in
/// fallback list rather than showing an empty picker.
pub async fn catalog_symbols(exchange: &str) -> Vec<SymbolInfo> {
    let mut seen = HashSet::new();
    let mut infos: Vec<SymbolInfo> = Vec::new();
    for product in account_products(exchange) {
        for info in symbols(exchange, product).await {
            if seen.insert(info.symbol.clone()) {
                infos.push(info);
            }
        }
    }
    infos.sort_by(|a, b| a.symbol.cmp(&b.symbol));
    infos
}

/// The compiled venues this build can serve market data for.
///
/// Reuses [`crate::data::exchange_balance::compiled_exchanges`] so the local
/// catalog can never advertise a venue the binary cannot instantiate.
pub fn compiled_venues() -> Vec<&'static str> {
    crate::data::exchange_balance::compiled_exchanges()
}

// ---------------------------------------------------------------------------
// Unit tests — no network: every case is a pure function over fabricated data
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn market(
        symbol: &str,
        base: &str,
        quote: &str,
        settle: Option<&str>,
        product: MarketType,
    ) -> Market {
        Market {
            id: symbol.replace(['/', ':'], ""),
            symbol: symbol.to_string(),
            base: base.to_string(),
            quote: quote.to_string(),
            settle: settle.map(str::to_string),
            base_id: base.to_string(),
            quote_id: quote.to_string(),
            market_type: product.as_str().to_string(),
            spot: product == MarketType::Spot,
            swap: product == MarketType::Swap,
            future: product == MarketType::Future,
            contract: product != MarketType::Spot,
            linear: match (product, settle) {
                (MarketType::Spot, _) => None,
                (_, Some(settle)) => Some(settle == quote),
                (_, None) => None,
            },
            inverse: match (product, settle) {
                (MarketType::Spot, _) => None,
                (_, Some(settle)) => Some(settle != quote),
                (_, None) => None,
            },
            active: true,
            ..Default::default()
        }
    }

    /// The three catalog shapes: Binance spot, USDⓈ-M and COIN-M.
    fn fabricated_markets() -> Vec<Market> {
        vec![
            market("BTC/USDT", "BTC", "USDT", None, MarketType::Spot),
            market("ETH/USDT", "ETH", "USDT", None, MarketType::Spot),
            market(
                "BTC/USDT:USDT",
                "BTC",
                "USDT",
                Some("USDT"),
                MarketType::Swap,
            ),
            market(
                "ETH/USDT:USDT",
                "ETH",
                "USDT",
                Some("USDT"),
                MarketType::Swap,
            ),
            market("BTC/USD:BTC", "BTC", "USD", Some("BTC"), MarketType::Swap),
            market("ETH/USD:ETH", "ETH", "USD", Some("ETH"), MarketType::Swap),
            market(
                "BTC/USDT:USDT-250926",
                "BTC",
                "USDT",
                Some("USDT"),
                MarketType::Future,
            ),
        ]
    }

    // -- client cache ------------------------------------------------------

    /// A client that cannot load markets must not be handed back for ever.
    ///
    /// This is the regression for the socket handover: a `load_markets` cut short (the
    /// pane's channel task was dropped mid-request) leaves ccxt with a non-null but
    /// empty market map, and every later `load_markets(false)` returns it *instantly*.
    /// Before, that client stayed in the cache and every REST poller failed in
    /// microseconds for the rest of the process; now `ensure_markets` evicts it, so the
    /// next request builds a fresh one.
    #[cfg(feature = "exchange-binance")]
    #[tokio::test]
    async fn a_client_that_yielded_no_markets_is_evicted() {
        let poisoned = client_for("binance", MarketType::Spot)
            .await
            .expect("cached client");
        {
            let entry = poisoned.lock().await;
            entry.evict();
        }
        let fresh = client_for("binance", MarketType::Spot)
            .await
            .expect("fresh client");
        assert!(
            !Arc::ptr_eq(&poisoned, &fresh),
            "an evicted client must not be reused"
        );
        // Leave the cache as we found it.
        {
            let entry = fresh.lock().await;
            entry.evict();
        }
    }

    // -- source parsing / routing ------------------------------------------

    #[test]
    fn parses_the_source_environment_vocabulary() {
        assert_eq!(MarketSource::parse("local"), MarketSource::Local);
        assert_eq!(MarketSource::parse("  LOCAL "), MarketSource::Local);
        assert_eq!(MarketSource::parse("Gateway"), MarketSource::Gateway);
        assert_eq!(MarketSource::parse("auto"), MarketSource::Auto);
        // A declared feed, by id or by the file's default.
        assert_eq!(
            MarketSource::parse("feed:My-Feed"),
            MarketSource::Feed("my-feed".to_string())
        );
        assert_eq!(
            MarketSource::parse("feed"),
            MarketSource::Feed(String::new())
        );
        // Anything unknown must not disable market data.
        assert_eq!(MarketSource::parse("ccxt"), MarketSource::Auto);
        assert_eq!(MarketSource::parse(""), MarketSource::Auto);
    }

    #[test]
    fn a_feed_source_routes_to_that_feed_whatever_the_backend_says() {
        let feed = MarketSource::Feed("my-feed".to_string());
        assert_eq!(feed.resolve(), MarketRoute::Feed("my-feed".to_string()));
        // The label survives a round trip through the logs' vocabulary.
        assert_eq!(feed.as_str(), "feed:my-feed");
    }

    #[test]
    fn routing_never_consults_the_backend_url() {
        // `auto` is the venue whether or not an origin is configured: that is the
        // whole point of making ccxt the default source, and it is why `resolve` takes
        // no "is a gateway configured?" argument any more.
        assert_eq!(MarketSource::Auto.resolve(), MarketRoute::Local);
        assert_eq!(MarketSource::Local.resolve(), MarketRoute::Local);
        assert_eq!(MarketSource::Gateway.resolve(), MarketRoute::Gateway);
        assert_eq!(
            MarketSource::Feed("my-feed".to_string()).resolve(),
            MarketRoute::Feed("my-feed".to_string())
        );
    }

    #[test]
    fn catalog_and_backend_predicates_follow_the_resolved_route() {
        // (source, catalog from the venue, backend expected)
        let matrix = [
            (MarketSource::Auto, true, false),
            (MarketSource::Local, true, false),
            (MarketSource::Gateway, false, true),
            (MarketSource::Feed("my-feed".to_string()), true, false),
        ];
        for (source, venue_catalog, backend_expected) in matrix {
            let route = source.resolve();
            assert_eq!(route.venue_catalog_available(), venue_catalog, "{source:?}");
            assert_eq!(route.backend_expected(), backend_expected, "{source:?}");
            // Exactly one of the two always holds: a route either builds its catalog
            // from the venue or needs the backend, and never both or neither.
            assert_ne!(route.venue_catalog_available(), route.backend_expected());
        }
    }

    #[test]
    fn the_guest_banner_only_reports_a_real_market_data_problem() {
        // A venue-backed source — local ccxt polling or a declared feed — is serving
        // the panes, so a missing or unreachable backend must not be reported on its
        // behalf, whatever the flags say.
        for backend_configured in [true, false] {
            for gateway_failed in [true, false] {
                assert!(!market_data_problem(
                    MarketRoute::Local,
                    backend_configured,
                    gateway_failed
                ));
                assert!(!market_data_problem(
                    MarketRoute::Feed("my-feed".to_string()),
                    backend_configured,
                    gateway_failed
                ));
            }
        }

        // The gateway with no origin at all is the "No API service URL configured"
        // case; a healthy gateway says nothing.
        assert!(market_data_problem(MarketRoute::Gateway, false, false));
        assert!(!market_data_problem(MarketRoute::Gateway, true, false));
        // A configured origin that could not be reached is still reported.
        assert!(market_data_problem(MarketRoute::Gateway, true, true));
    }

    #[test]
    fn the_source_precedence_is_env_then_settings_then_default() {
        use PrefOrigin::{Default, Environment, Settings};

        // (env, settings, expected value, expected origin)
        let matrix = [
            (
                Some("gateway"),
                Some("local"),
                MarketSource::Gateway,
                Environment,
            ),
            (
                Some("local"),
                Some("gateway"),
                MarketSource::Local,
                Environment,
            ),
            (None, Some("gateway"), MarketSource::Gateway, Settings),
            (
                None,
                Some("feed:my-feed"),
                MarketSource::Feed("my-feed".to_string()),
                Settings,
            ),
            (None, None, MarketSource::Local, Default),
            (Some("   "), Some(""), MarketSource::Local, Default),
            // A typo must neither win nor look like a deliberate choice in the UI.
            (
                Some("ccxt"),
                Some("gateway"),
                MarketSource::Gateway,
                Settings,
            ),
            (Some("ccxt"), None, MarketSource::Local, Default),
            // `auto` is an explicit environment choice even though it means the venue.
            (Some("auto"), None, MarketSource::Local, Environment),
        ];
        for (env, settings, value, origin) in matrix {
            let preference = resolve_source(env, settings);
            assert_eq!(preference.value, value, "env={env:?} settings={settings:?}");
            assert_eq!(
                preference.origin, origin,
                "env={env:?} settings={settings:?}"
            );
            // The UI reads this to explain the override, so it must name the value
            // that actually won — and only when the environment won.
            match origin {
                Environment => assert_eq!(preference.env_value.as_deref(), env),
                _ => assert_eq!(preference.env_value, None),
            }
        }
    }

    #[test]
    fn the_transport_precedence_matches_the_source_one() {
        use PrefOrigin::{Default, Environment, Settings};
        use TransportChoice::{Rest, Ws};

        let matrix = [
            (Some("rest"), Some("ws"), Rest, Environment),
            (Some("ws"), Some("rest"), Ws, Environment),
            (None, Some("rest"), Rest, Settings),
            (None, Some("websocket"), Ws, Settings),
            (None, None, Ws, Default),
            (Some(""), Some(""), Ws, Default),
            // Tuning on a typo is worse than honouring the stored choice.
            (Some("polling-ish"), Some("rest"), Rest, Settings),
            (Some("polling-ish"), None, Ws, Default),
        ];
        for (env, settings, value, origin) in matrix {
            let preference = resolve_transport(env, settings);
            assert_eq!(preference.value, value, "env={env:?} settings={settings:?}");
            assert_eq!(
                preference.origin, origin,
                "env={env:?} settings={settings:?}"
            );
        }
    }

    #[test]
    fn applying_settings_changes_the_route_without_a_restart() {
        // The preference is process-wide by design (the catalog and every pane read it),
        // so this test restores it and skips when the environment is already forcing a
        // source — the env wins over settings, which is the point of the matrix above.
        static PREFS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = PREFS_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        if std::env::var(SOURCE_ENV).is_ok()
            || std::env::var(crate::data::pro_stream::TRANSPORT_ENV).is_ok()
        {
            return;
        }

        // Nothing stored: the built-in default, which is what a fresh install has.
        apply_settings(None, None);
        assert_eq!(source_preference().value, MarketSource::Local);
        assert_eq!(source_preference().origin, PrefOrigin::Default);
        assert_eq!(route(), MarketRoute::Local);
        assert_eq!(transport_preference().value, TransportChoice::Ws);

        // A commit takes effect on the very next decision — no restart, no cache to
        // clear.
        apply_settings(Some("gateway"), Some("rest"));
        assert_eq!(source_preference().value, MarketSource::Gateway);
        assert_eq!(source_preference().origin, PrefOrigin::Settings);
        assert_eq!(route(), MarketRoute::Gateway);
        assert_eq!(transport_preference().value, TransportChoice::Rest);
        assert_eq!(transport_preference().origin, PrefOrigin::Settings);

        // Back to the venue, which is where the test leaves the process.
        apply_settings(Some("local"), None);
        assert_eq!(route(), MarketRoute::Local);
        assert_eq!(transport_preference().value, TransportChoice::Ws);
        apply_settings(None, None);
    }

    #[test]
    fn a_feed_source_falls_back_to_the_venue_when_it_is_not_declared() {
        let declared = vec!["my-feed".to_string(), "other".to_string()];
        // Declared: kept, including through a bare `feed` that resolves the default.
        assert_eq!(
            resolve_feed("my-feed", &declared, Some("other")),
            MarketSource::Feed("my-feed".to_string())
        );
        assert_eq!(
            resolve_feed("", &declared, Some("other")),
            MarketSource::Feed("other".to_string())
        );
        // Deleted by the settings page: the venue answers instead of an empty pane.
        assert_eq!(
            resolve_feed("gone", &declared, Some("other")),
            MarketSource::Local
        );
        assert_eq!(resolve_feed("", &declared, None), MarketSource::Local);
        assert_eq!(resolve_feed("my-feed", &[], None), MarketSource::Local);
    }

    #[test]
    fn default_source_is_auto() {
        assert_eq!(MarketSource::default(), MarketSource::Auto);
    }

    // -- symbol resolution -------------------------------------------------

    #[test]
    fn spot_pair_resolves_to_the_spot_market() {
        let markets = fabricated_markets();
        assert_eq!(
            resolve_symbol(&markets, "BTC/USDT", MarketType::Spot),
            "BTC/USDT"
        );
        // A derivative request must never resolve to the spot book.
        assert_eq!(
            resolve_symbol(&markets, "BTC/USDT", MarketType::Swap),
            "BTC/USDT:USDT"
        );
    }

    #[test]
    fn usdm_symbol_resolves_to_the_linear_contract() {
        let markets = fabricated_markets();
        assert_eq!(
            resolve_symbol(&markets, "BTC/USDT:USDT", MarketType::Swap),
            "BTC/USDT:USDT"
        );
        // A derivative family member keeps the request even when it is the wrong
        // one: the venue decides, not FinTer.
        assert_eq!(
            resolve_symbol(&markets, "ETH/USDT:USDT", MarketType::Future),
            "ETH/USDT:USDT"
        );
    }

    #[test]
    fn coinm_symbol_resolves_by_its_settle_currency() {
        let markets = fabricated_markets();
        assert_eq!(
            resolve_symbol(&markets, "BTC/USD:BTC", MarketType::Swap),
            "BTC/USD:BTC"
        );
        // A bare derivative pair picks the contract family this venue has for that
        // pair; a COIN-M venue only lists the inverse one, and an empty pane would
        // be worse than the contract that exists.
        assert_eq!(
            resolve_symbol(&markets, "BTC/USD", MarketType::Swap),
            "BTC/USD:BTC"
        );
        // ... and the spot family still resolves to the spot symbol.
        assert_eq!(
            resolve_symbol(&markets, "BTC/USD", MarketType::Spot),
            "BTC/USD"
        );
    }

    #[test]
    fn explicit_settle_beats_the_linear_preference() {
        let mut markets = fabricated_markets();
        // A venue listing both settles for the same pair: Binance-like.
        markets.push(market(
            "BTC/USD:USD",
            "BTC",
            "USD",
            Some("USD"),
            MarketType::Swap,
        ));
        // No settle asked for: the linear contract (settle == quote) wins.
        assert_eq!(
            resolve_symbol(&markets, "BTC/USD", MarketType::Swap),
            "BTC/USD:USD"
        );
        // An explicit settle overrides that preference.
        assert_eq!(
            resolve_symbol(&markets, "BTC/USD:BTC", MarketType::Swap),
            "BTC/USD:BTC"
        );
        assert_eq!(
            resolve_symbol(&markets, "BTC/USD:USD", MarketType::Swap),
            "BTC/USD:USD"
        );
    }

    #[test]
    fn a_pair_without_a_listing_in_that_family_is_passed_through() {
        let mut markets = fabricated_markets();
        // The venue keeps `ETH/USD:ETH` but drops the USDⓈ-M contract: a futures
        // desk asking for `ETH/USDT` must not be handed a different quote. The
        // request is passed through and the venue answers with its own error.
        markets.retain(|market| market.symbol != "ETH/USDT:USDT");
        assert_eq!(
            resolve_symbol(&markets, "ETH/USDT", MarketType::Swap),
            "ETH/USDT"
        );
        // The pair it does list still resolves inside the derivative family.
        assert_eq!(
            resolve_symbol(&markets, "ETH/USD:ETH", MarketType::Swap),
            "ETH/USD:ETH"
        );
    }

    #[test]
    fn dated_future_resolves_to_its_expiry() {
        let markets = fabricated_markets();
        assert_eq!(
            resolve_symbol(&markets, "BTC/USDT:USDT-250926", MarketType::Future),
            "BTC/USDT:USDT-250926"
        );
    }

    #[test]
    fn unknown_symbol_falls_back_to_the_request() {
        let markets = fabricated_markets();
        assert_eq!(
            resolve_symbol(&markets, "DOGE/USDT", MarketType::Spot),
            "DOGE/USDT"
        );
        // No markets loaded yet: still send something the venue can answer.
        assert_eq!(
            resolve_symbol(&[], "BTC/USDT", MarketType::Spot),
            "BTC/USDT"
        );
        assert_eq!(resolve_symbol(&markets, "  ", MarketType::Spot), "");
    }

    #[test]
    fn resolution_is_independent_of_venue_order() {
        let markets = fabricated_markets();
        let mut reversed = markets.clone();
        reversed.reverse();
        for (symbol, product) in [
            ("BTC/USDT", MarketType::Spot),
            ("BTC/USDT", MarketType::Swap),
            ("BTC/USD:BTC", MarketType::Swap),
        ] {
            assert_eq!(
                resolve_symbol(&markets, symbol, product),
                resolve_symbol(&reversed, symbol, product),
                "{symbol} must resolve the same way whatever order the venue lists"
            );
        }
    }

    // -- candles -----------------------------------------------------------

    #[test]
    fn maps_ohlcv_rows_and_drops_unusable_ones() {
        let good = ohlcv_to_candle(&[1_700_000_000_000.0, 10.0, 12.0, 9.0, 11.0, 5.0]);
        assert_eq!(
            good,
            Some(OhlcvCandle {
                timestamp: 1_700_000_000_000,
                open: 10.0,
                high: 12.0,
                low: 9.0,
                close: 11.0,
                volume: 5.0,
            })
        );
        // Seconds are normalised to milliseconds.
        assert_eq!(
            ohlcv_to_candle(&[1_700_000_000.0, 1.0, 1.0, 1.0, 1.0, 0.0])
                .map(|candle| candle.timestamp),
            Some(1_700_000_000_000)
        );
        // An empty window: no timestamp, no candle.
        assert_eq!(ohlcv_to_candle(&[0.0, 1.0, 1.0, 1.0, 1.0, 0.0]), None);
        // NaN prices poison indicators downstream.
        assert_eq!(ohlcv_to_candle(&[1.0, f64::NAN, 1.0, 1.0, 1.0, 1.0]), None);
        assert_eq!(ohlcv_to_candle(&[1.0, 0.0, 1.0, 1.0, 1.0, 1.0]), None);
    }

    fn candle(timestamp: i64, close: f64) -> OhlcvCandle {
        OhlcvCandle {
            timestamp,
            open: close,
            high: close,
            low: close,
            close,
            volume: 1.0,
        }
    }

    #[test]
    fn merging_upserts_by_timestamp_and_stays_sorted() {
        let mut candles = vec![candle(1_000, 1.0), candle(2_000, 2.0)];
        // The forming candle arrives again with a new close, plus an older bar that
        // paging found afterwards.
        merge_candles(&mut candles, &[candle(2_000, 9.0), candle(500, 0.5)]);

        assert_eq!(
            candles.iter().map(|c| c.timestamp).collect::<Vec<_>>(),
            vec![500, 1_000, 2_000]
        );
        assert_eq!(
            candles
                .iter()
                .find(|c| c.timestamp == 2_000)
                .map(|c| c.close),
            Some(9.0),
            "the newest snapshot of a forming candle wins"
        );
        assert_eq!(candles.len(), 3, "no duplicate rows for one timestamp");
    }

    fn report(newest: i64, oldest: i64, served: usize, asked: i64) -> PageReport {
        PageReport {
            newest,
            oldest,
            served,
            asked,
        }
    }

    #[test]
    fn a_current_page_keeps_extending_history_downwards() {
        let cursor = 100_000;
        let timeframe = 1_000;
        // Bars 97_000..99_000 for a 3_000-ms span: the top is filled.
        let step = next_page_step(&report(99_000, 97_000, 3, 3), cursor, timeframe, 0);
        assert_eq!(step, PageStep::ContinueFrom(97_000));
    }

    #[test]
    fn a_truncated_page_is_re_asked_at_the_size_the_venue_serves() {
        // Asked for 300 rows from `cursor - 300 bars`, the venue answered 100 rows
        // that sit far *below* the cursor: it capped its page and returned the old end
        // of the span, so the newest bars are still missing.
        let cursor = 1_000_000;
        let timeframe = 1_000;
        let step = next_page_step(&report(700_000, 699_900, 100, 300), cursor, timeframe, 0);
        assert_eq!(step, PageStep::RetryWithSmallerSpan(100));

        // One narrowing is enough: the retry served the span it was asked for, so the
        // top is filled and paging continues downwards.
        let step = next_page_step(&report(999_000, 998_700, 300, 300), cursor, timeframe, 1);
        assert_eq!(step, PageStep::ContinueFrom(998_700));
    }

    #[test]
    fn paging_stops_instead_of_looping() {
        let timeframe = 1_000;
        // After the allowed narrowings, accept the page and walk down.
        let step = next_page_step(
            &report(700_000, 400_000, 300, 300),
            1_000_000,
            timeframe,
            MAX_SPAN_NARROWINGS,
        );
        assert_eq!(step, PageStep::ContinueFrom(400_000));

        // No progress: the oldest bar *is* the cursor, so another request would
        // return the same rows.
        let step = next_page_step(&report(999_000, 500_000, 10, 10), 500_000, timeframe, 0);
        assert_eq!(step, PageStep::Stop);

        // A venue that answered only pre-epoch rows is not worth another request
        // once the narrowing budget is spent.
        let step = next_page_step(
            &report(0, 0, 1, 10),
            500_000,
            timeframe,
            MAX_SPAN_NARROWINGS,
        );
        assert_eq!(step, PageStep::Stop);
    }

    #[test]
    fn merging_an_empty_batch_keeps_the_history() {
        let mut candles = vec![candle(1_000, 1.0)];
        merge_candles(&mut candles, &[]);
        assert_eq!(candles.len(), 1);
    }

    // -- order book --------------------------------------------------------

    fn book_row(price: f64, amount: f64) -> [f64; 2] {
        [price, amount]
    }

    #[test]
    fn maps_order_book_sides_best_first_and_drops_bad_levels() {
        let raw = CcxtOrderBook {
            symbol: Some("BTC/USDT".to_string()),
            timestamp: Some(1_700_000_000_000),
            bids: vec![
                book_row(100.0, 1.0),
                book_row(f64::NAN, 2.0),
                book_row(0.0, 3.0),
                book_row(102.0, 1.5),
                book_row(101.0, 0.0),
                book_row(99.0, f64::INFINITY),
            ],
            asks: vec![
                book_row(105.0, 2.0),
                book_row(103.0, 1.0),
                book_row(104.0, -1.0),
                book_row(106.0, 3.0),
            ],
            nonce: Some(42),
            ..Default::default()
        };

        let book = map_order_book("binance", "BTC/USDT", &raw);
        assert_eq!(
            book.bids.iter().map(|l| l.price).collect::<Vec<_>>(),
            vec![102.0, 100.0]
        );
        assert_eq!(
            book.asks.iter().map(|l| l.price).collect::<Vec<_>>(),
            vec![103.0, 105.0, 106.0]
        );
        assert_eq!(book.timestamp_ms, 1_700_000_000_000);
        assert_eq!(book.nonce, Some(42));
        assert_eq!(book.best_bid(), Some(102.0));
        assert_eq!(book.best_ask(), Some(103.0));
    }

    #[test]
    fn negative_book_nonce_is_dropped_not_wrapped() {
        let raw = CcxtOrderBook {
            bids: vec![book_row(100.0, 1.0)],
            asks: vec![book_row(101.0, 1.0)],
            nonce: Some(-1),
            ..Default::default()
        };
        assert_eq!(map_order_book("okx", "BTC/USDT", &raw).nonce, None);
    }

    // -- ticker / trades ---------------------------------------------------

    #[test]
    fn maps_ticker_statistics_onto_a_tick() {
        let raw = Ticker {
            symbol: "BTC/USDT".to_string(),
            timestamp: Some(1_700_000_000_000),
            last: Some(50_000.0),
            open: Some(48_000.0),
            high: Some(51_000.0),
            low: Some(47_500.0),
            quote_volume: Some(1_234_567.0),
            ..Default::default()
        };
        let tick = map_ticker("binance", "BTC/USDT", &raw).expect("ticker maps");
        assert_eq!(tick.exchange, "binance");
        assert_eq!(tick.symbol, "BTC/USDT");
        assert_eq!(tick.price, 50_000.0);
        assert_eq!(tick.amount, 0.0, "a ticker is not a fill");
        assert_eq!(tick.side, TradeSide::Unknown);
        assert_eq!(tick.timestamp_ms, 1_700_000_000_000);
        assert_eq!(tick.open_24h, Some(48_000.0));
        assert_eq!(tick.high_24h, Some(51_000.0));
        assert_eq!(tick.low_24h, Some(47_500.0));
        assert_eq!(tick.quote_volume_24h, Some(1_234_567.0));
        // No percentage from the venue: derived from the 24h open.
        let change = tick.change_24h_percent.expect("derived change");
        assert!((change - ((50_000.0 - 48_000.0) / 48_000.0) * 100.0).abs() < 1e-9);
    }

    #[test]
    fn ticker_falls_back_to_close_and_rejects_a_priceless_snapshot() {
        let raw = Ticker {
            close: Some(1.5),
            ..Default::default()
        };
        assert_eq!(
            map_ticker("kraken", "XBT/USD", &raw).map(|t| t.price),
            Some(1.5)
        );
        assert!(map_ticker("kraken", "XBT/USD", &Ticker::default()).is_none());
    }

    #[test]
    fn maps_trade_sides() {
        assert_eq!(trade_side(Some("buy")), TradeSide::Buy);
        assert_eq!(trade_side(Some("SELL")), TradeSide::Sell);
        assert_eq!(trade_side(Some(" bid ")), TradeSide::Buy);
        assert_eq!(trade_side(None), TradeSide::Unknown);
        assert_eq!(trade_side(Some("cross")), TradeSide::Unknown);
    }

    #[test]
    fn maps_trades_with_id_and_side() {
        let raw = Trade {
            id: Some("884422".to_string()),
            symbol: "BTC/USDT".to_string(),
            timestamp: Some(1_700_000_000_000),
            side: Some("sell".to_string()),
            price: Some(50_100.0),
            amount: Some(0.25),
            ..Default::default()
        };
        let tick = map_trade("bybit", "BTC/USDT", &raw).expect("trade maps");
        assert_eq!(tick.trade_id.as_deref(), Some("884422"));
        assert_eq!(tick.side, TradeSide::Sell);
        assert_eq!(tick.price, 50_100.0);
        assert_eq!(tick.amount, 0.25);
        assert_eq!(tick.timestamp_ms, 1_700_000_000_000);

        // A row without a price is not a fill.
        let empty = Trade {
            price: Some(0.0),
            amount: Some(1.0),
            ..Default::default()
        };
        assert!(map_trade("bybit", "BTC/USDT", &empty).is_none());
    }

    // -- catalog -----------------------------------------------------------

    #[test]
    fn symbol_infos_carry_the_catalog_product_names() {
        let markets = fabricated_markets();
        let infos = collect_symbol_infos(&markets);
        let by_symbol = |symbol: &str| {
            infos
                .iter()
                .find(|info| info.symbol == symbol)
                .unwrap_or_else(|| panic!("{symbol} must be in the catalog"))
        };
        assert_eq!(by_symbol("BTC/USDT").symbol_type, "spot");
        assert_eq!(by_symbol("BTC/USDT").base, "BTC");
        assert_eq!(by_symbol("BTC/USDT").quote, "USDT");
        assert_eq!(by_symbol("BTC/USDT:USDT").symbol_type, "swap");
        assert_eq!(by_symbol("BTC/USD:BTC").symbol_type, "swap");
        assert_eq!(by_symbol("BTC/USDT:USDT-250926").symbol_type, "future");
        // Sorted, so the watchlist order does not depend on the venue's.
        let mut sorted = infos
            .iter()
            .map(|info| info.symbol.clone())
            .collect::<Vec<_>>();
        sorted.sort();
        assert_eq!(
            infos
                .iter()
                .map(|info| info.symbol.clone())
                .collect::<Vec<_>>(),
            sorted
        );
    }

    #[test]
    fn inactive_and_option_markets_are_not_offered() {
        let mut markets = fabricated_markets();
        markets[0].active = false;
        let mut option = market(
            "BTC/USDT:USDT-251226-100000-C",
            "BTC",
            "USDT",
            Some("USDT"),
            MarketType::Swap,
        );
        option.swap = false;
        option.option = true;
        markets.push(option);
        let infos = collect_symbol_infos(&markets);
        assert!(infos.iter().all(|info| info.symbol != "BTC/USDT"));
        assert!(infos.iter().all(|info| !info.symbol.ends_with("-C")));
    }

    #[test]
    fn every_compiled_venue_can_be_catalogued() {
        let venues = compiled_venues();
        assert!(!venues.is_empty(), "at least one venue must be enabled");
        for venue in venues {
            assert!(
                !account_products(venue).is_empty(),
                "{venue} must ask for at least one account type"
            );
        }
    }
}
