/// Gateway registry — live exchange and symbol lists from `coinwat.ch`.
///
/// Populated asynchronously in the background at startup; falls back to
/// built-in defaults until the API responds so the UI is never blocked.
///
/// Access via the process-wide singleton [`GatewayRegistry::global()`].
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use tracing::{error, info};

use crate::data::client::{service_base_url, tokio_runtime};
use crate::data::exchanges::{parse_exchanges_body, parse_symbols_body};
use crate::data::models::{ExchangeInfo, MarketInfo, SymbolInfo};
use crate::data::session_store;

// ---------------------------------------------------------------------------
// Defaults — shown while the API fetch is in flight
// ---------------------------------------------------------------------------

/// Exchange catalog advertised by CoinWatch (`COINWATCH_EXCHANGES`).
/// Used only until the API fetch completes or when it is unreachable.
const DEFAULT_EXCHANGES: &[&str] = &[
    "binance",
    "binanceusdm",
    "bitget",
    "bybit",
    "hyperliquid",
    "kraken",
    "krakenfutures",
    "okx",
];

fn display_label(id: &str) -> &'static str {
    match id {
        "binance" => "Binance",
        "binanceusdm" => "Binance USD-M Futures",
        "bitget" => "Bitget",
        "bybit" => "Bybit",
        "hyperliquid" => "Hyperliquid",
        "kraken" => "Kraken",
        "krakenfutures" => "Kraken Futures",
        "okx" => "OKX",
        _ => "Exchange",
    }
}

/// One product family in the compiled fallback catalog.
#[derive(Clone, Copy)]
struct DefaultMarket {
    market_type: &'static str,
    label: &'static str,
    history: bool,
}

const DEFAULT_SPOT_MARKET: DefaultMarket = DefaultMarket {
    market_type: "spot",
    label: "Spot",
    history: true,
};

const DEFAULT_PERPETUAL_MARKET: DefaultMarket = DefaultMarket {
    market_type: "swap",
    label: "Perpetual",
    history: true,
};

const DEFAULT_FUTURES_MARKET: DefaultMarket = DefaultMarket {
    market_type: "future",
    label: "Futures",
    history: true,
};

const DEFAULT_SPOT_ONLY: &[DefaultMarket] = &[DEFAULT_SPOT_MARKET];

const DEFAULT_MARKETS_BINANCE: &[DefaultMarket] = &[
    DEFAULT_SPOT_MARKET,
    DefaultMarket {
        market_type: "swap",
        label: "USD-M Futures",
        history: true,
    },
    DefaultMarket {
        market_type: "future",
        label: "COIN-M Futures",
        history: false,
    },
];

const DEFAULT_MARKETS_BINANCEUSDM: &[DefaultMarket] = &[
    DefaultMarket {
        market_type: "swap",
        label: "USD-M Futures",
        history: true,
    },
    DefaultMarket {
        market_type: "future",
        label: "USD-M Dated Futures",
        history: true,
    },
];

const DEFAULT_MARKETS_BITGET: &[DefaultMarket] = &[DEFAULT_SPOT_MARKET, DEFAULT_PERPETUAL_MARKET];

const DEFAULT_MARKETS_BYBIT: &[DefaultMarket] = &[
    DEFAULT_SPOT_MARKET,
    DEFAULT_PERPETUAL_MARKET,
    DEFAULT_FUTURES_MARKET,
];

const DEFAULT_MARKETS_HYPERLIQUID: &[DefaultMarket] =
    &[DEFAULT_SPOT_MARKET, DEFAULT_PERPETUAL_MARKET];

const DEFAULT_MARKETS_KRAKENFUTURES: &[DefaultMarket] =
    &[DEFAULT_PERPETUAL_MARKET, DEFAULT_FUTURES_MARKET];

const DEFAULT_MARKETS_OKX: &[DefaultMarket] = &[
    DEFAULT_SPOT_MARKET,
    DEFAULT_PERPETUAL_MARKET,
    DEFAULT_FUTURES_MARKET,
];

/// Product matrix used when the catalog has not supplied markets.
fn default_markets(exchange: &str) -> &'static [DefaultMarket] {
    match exchange.trim().to_ascii_lowercase().as_str() {
        "binance" => DEFAULT_MARKETS_BINANCE,
        "binanceusdm" => DEFAULT_MARKETS_BINANCEUSDM,
        "bitget" => DEFAULT_MARKETS_BITGET,
        "bybit" => DEFAULT_MARKETS_BYBIT,
        "hyperliquid" => DEFAULT_MARKETS_HYPERLIQUID,
        "krakenfutures" => DEFAULT_MARKETS_KRAKENFUTURES,
        "okx" => DEFAULT_MARKETS_OKX,
        _ => DEFAULT_SPOT_ONLY,
    }
}

fn fallback_market_infos(exchange: &str) -> Vec<MarketInfo> {
    default_markets(exchange)
        .iter()
        .map(|market| {
            MarketInfo::new(
                market.market_type,
                market.label,
                market.market_type,
                market.history,
            )
        })
        .collect()
}

const DEFAULT_SPOT_SYMBOLS: &[&str] = &[
    "BTC/USDT",
    "ETH/USDT",
    "SOL/USDT",
    "BNB/USDT",
    "XRP/USDT",
    "ADA/USDT",
    "DOGE/USDT",
    "MATIC/USDT",
];

const DEFAULT_USDM_SYMBOLS: &[&str] = &[
    "BTC/USDT:USDT",
    "ETH/USDT:USDT",
    "SOL/USDT:USDT",
    "XRP/USDT:USDT",
    "DOGE/USDT:USDT",
];

const DEFAULT_KRAKEN_SYMBOLS: &[&str] = &[
    "BTC/USD",
    "ETH/USD",
    "SOL/USD",
    "XRP/USD",
    "ADA/USD",
    "DOGE/USD",
];

const DEFAULT_HYPERLIQUID_SYMBOLS: &[&str] = &[
    "BTC/USDC",
    "ETH/USDC",
    "SOL/USDC",
    "BTC/USDC:USDC",
    "ETH/USDC:USDC",
    "SOL/USDC:USDC",
];

const DEFAULT_KRAKEN_FUTURES_SYMBOLS: &[&str] =
    &["BTC/USD:USD", "ETH/USD:USD", "SOL/USD:USD"];

/// Quote and settle conventions differ per venue; keep the fallback usable
/// until `/api/v1/symbols` responds.
fn default_symbols(exchange: &str) -> &'static [&'static str] {
    match exchange.trim().to_ascii_lowercase().as_str() {
        "binanceusdm" => DEFAULT_USDM_SYMBOLS,
        "hyperliquid" => DEFAULT_HYPERLIQUID_SYMBOLS,
        "kraken" => DEFAULT_KRAKEN_SYMBOLS,
        "krakenfutures" => DEFAULT_KRAKEN_FUTURES_SYMBOLS,
        _ => DEFAULT_SPOT_SYMBOLS,
    }
}

/// Venues this binary can actually instantiate. The API catalog may be
/// ahead of (or behind) the compiled feature set; never surface a venue the
/// build cannot use.
pub(crate) fn is_compiled_exchange(id: &str) -> bool {
    ccxt::from_id(id, None).is_some()
}

fn compiled_default_exchanges() -> &'static [&'static str] {
    static COMPILED: OnceLock<Vec<&'static str>> = OnceLock::new();
    COMPILED
        .get_or_init(|| {
            let compiled: Vec<&'static str> = DEFAULT_EXCHANGES
                .iter()
                .copied()
                .filter(|id| is_compiled_exchange(id))
                .collect();
            // A build with no exchange features still needs a non-empty UI fallback.
            if compiled.is_empty() {
                DEFAULT_EXCHANGES.to_vec()
            } else {
                compiled
            }
        })
        .as_slice()
}

fn compiled_exchange_infos(infos: Vec<ExchangeInfo>) -> Vec<ExchangeInfo> {
    infos
        .into_iter()
        .filter(|info| is_compiled_exchange(&info.id))
        .collect()
}

/// REST base shared with `ApiClient` and `BridgeConfig`.
/// Its build-channel default is staging on beta and production on release.
fn gateway_base() -> String {
    service_base_url()
}

// ---------------------------------------------------------------------------
// Inner state
// ---------------------------------------------------------------------------

#[derive(Default)]
struct RegistryInner {
    exchanges: Vec<String>,
    exchange_infos: Vec<ExchangeInfo>,
    /// True once the CoinWatch exchange request has completed successfully.
    exchanges_loaded: bool,
    exchanges_fetch_in_flight: bool,
    /// True if the last fetch attempt failed or no endpoint was configured.
    fetch_failed: bool,
    /// exchange_id → list of symbol strings
    symbols: HashMap<String, Vec<String>>,
    /// exchange_id → list of rich SymbolInfo
    symbol_infos: HashMap<String, Vec<SymbolInfo>>,
    /// set of exchange IDs for which a symbol fetch is already in flight
    symbol_fetches_in_flight: std::collections::HashSet<String>,
}

// ---------------------------------------------------------------------------
// GatewayRegistry
// ---------------------------------------------------------------------------

/// Process-wide registry of available exchanges and their trading symbols,
/// loaded lazily from the `coinwat.ch` gateway.
pub struct GatewayRegistry {
    inner: Arc<Mutex<RegistryInner>>,
}

static REGISTRY: OnceLock<GatewayRegistry> = OnceLock::new();

impl GatewayRegistry {
    /// Returns the process-wide singleton, initialising it on first call.
    ///
    /// The first call also kicks off a background fetch for the exchange list.
    pub fn global() -> &'static Self {
        REGISTRY.get_or_init(|| {
            let reg = Self {
                inner: Arc::new(Mutex::new(RegistryInner::default())),
            };
            reg.prefetch_exchanges();
            reg
        })
    }

    // -----------------------------------------------------------------------
    // Accessors — always return something (default until loaded)
    // -----------------------------------------------------------------------

    /// Returns the current exchange list as IDs.
    ///
    /// Returns built-in defaults until the API fetch completes.
    pub fn exchanges(&self) -> Vec<String> {
        let inner = self.inner.lock().unwrap();
        if inner.exchanges.is_empty() {
            compiled_default_exchanges()
                .iter()
                .map(|id| (*id).to_string())
                .collect()
        } else {
            inner.exchanges.clone()
        }
    }

    /// Returns only the exchanges confirmed loaded from the CoinWatch API.
    pub fn api_loaded_exchanges(&self) -> Option<Vec<String>> {
        let inner = self.inner.lock().unwrap();
        if inner.exchanges_loaded && !inner.exchanges.is_empty() {
            Some(inner.exchanges.clone())
        } else {
            None
        }
    }

    /// Returns true if the exchanges fetch attempt failed or could not run.
    pub fn fetch_failed(&self) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.fetch_failed
    }

    /// Returns true if exchanges were successfully loaded from the API.
    pub fn is_loaded(&self) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.exchanges_loaded
    }

    /// Returns the full exchange metadata list.
    pub fn exchange_infos(&self) -> Vec<ExchangeInfo> {
        let inner = self.inner.lock().unwrap();
        if inner.exchange_infos.is_empty() {
            compiled_default_exchanges()
                .iter()
                .map(|&id| ExchangeInfo::new(id, id, display_label(id)))
                .collect()
        } else {
            inner.exchange_infos.clone()
        }
    }

    /// Product families the loaded catalog advertises for `exchange`.
    ///
    /// Returns `None` when the API has not supplied markets for the venue, so
    /// callers can keep their narrower offline fallback.
    pub fn catalog_markets(&self, exchange: &str) -> Option<Vec<MarketInfo>> {
        let lower = exchange.trim().to_lowercase();
        let inner = self.inner.lock().unwrap();
        inner
            .exchange_infos
            .iter()
            .find(|info| info.id.eq_ignore_ascii_case(&lower))
            .filter(|info| !info.markets.is_empty())
            .map(|info| info.markets.clone())
    }

    /// Product families for `exchange`, falling back to the compiled matrix.
    ///
    /// The fallback matches the CoinWatch catalog so the UI can offer every
    /// product before the exchange fetch completes.
    pub fn markets(&self, exchange: &str) -> Vec<MarketInfo> {
        self.catalog_markets(exchange)
            .unwrap_or_else(|| fallback_market_infos(exchange))
    }

    /// Returns the symbol list for `exchange`.
    ///
    /// Returns built-in defaults until the exchange's symbol fetch completes.
    /// Automatically triggers a background fetch on first call for this exchange.
    pub fn symbols(&self, exchange: &str) -> Vec<String> {
        let lower = exchange.trim().to_lowercase();
        let fetching = {
            let inner = self.inner.lock().unwrap();
            if let Some(syms) = inner.symbols.get(exchange).or_else(|| inner.symbols.get(&lower))
                && !syms.is_empty()
            {
                return syms.clone();
            }
            inner.symbol_fetches_in_flight.contains(exchange)
                || inner.symbol_fetches_in_flight.contains(&lower)
        };

        if !fetching {
            self.prefetch_symbols(exchange);
        }

        default_symbols(exchange)
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    /// Returns the rich SymbolInfo list for `exchange`.
    pub fn symbol_infos(&self, exchange: &str) -> Vec<SymbolInfo> {
        let lower = exchange.trim().to_lowercase();
        let fetching = {
            let inner = self.inner.lock().unwrap();
            if let Some(syms) = inner.symbol_infos.get(exchange).or_else(|| inner.symbol_infos.get(&lower))
                && !syms.is_empty()
            {
                return syms.clone();
            }
            inner.symbol_fetches_in_flight.contains(exchange)
                || inner.symbol_fetches_in_flight.contains(&lower)
        };

        if !fetching {
            self.prefetch_symbols(exchange);
        }

        default_symbols(exchange)
            .iter()
            .map(|&s| SymbolInfo::from_symbol(s))
            .collect()
    }

    /// Snapshot of fetched exchange IDs and their fetched symbols, without fallback entries.
    pub fn fetched_catalog(&self) -> Vec<(String, Vec<SymbolInfo>)> {
        let inner = self.inner.lock().unwrap();
        inner.exchanges.iter().map(|exchange| {
            (exchange.clone(), inner.symbol_infos.get(exchange).cloned().unwrap_or_default())
        }).collect()
    }

    /// Check if symbols for `exchange` have been loaded from the API.
    pub fn symbols_loaded(&self, exchange: &str) -> bool {
        let lower = exchange.trim().to_lowercase();
        let inner = self.inner.lock().unwrap();
        inner.symbols.contains_key(exchange) || inner.symbols.contains_key(&lower)
    }

    // -----------------------------------------------------------------------
    // Background fetches
    // -----------------------------------------------------------------------

    /// Kick off a background fetch for the full exchange list.
    pub fn prefetch_exchanges(&self) {
        self.prefetch_exchanges_with_token(None);
    }

    /// Kick off a background fetch for the exchange list, using an explicit session token if provided.
    pub fn prefetch_exchanges_with_token(&self, token: Option<&str>) {
        let inner = Arc::clone(&self.inner);
        {
            let mut guard = inner.lock().unwrap();
            // Exchange catalogue is process-cached. Never start another request
            // while one is in flight or after a successful load.
            if guard.exchanges_loaded || guard.exchanges_fetch_in_flight {
                return;
            }
            guard.exchanges_fetch_in_flight = true;
        }
        let token_opt = token.map(str::to_string);
        tokio_runtime().spawn(async move {
            fetch_exchanges(inner, token_opt.as_deref()).await;
        });
    }

    /// Kick off a background fetch for `exchange` symbols (no-op if already
    /// loaded or currently fetching).
    pub fn prefetch_symbols(&self, exchange: &str) {
        self.prefetch_symbols_with_token(exchange, None);
    }

    /// Kick off a background fetch for `exchange` symbols with optional token.
    pub fn prefetch_symbols_with_token(&self, exchange: &str, token: Option<&str>) {
        let lower = exchange.trim().to_lowercase();
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.symbols.contains_key(exchange)
                || inner.symbols.contains_key(&lower)
                || inner.symbol_fetches_in_flight.contains(exchange)
                || inner.symbol_fetches_in_flight.contains(&lower)
            {
                return;
            }
            inner.symbol_fetches_in_flight.insert(exchange.to_string());
            inner.symbol_fetches_in_flight.insert(lower.clone());
        }

        let inner = Arc::clone(&self.inner);
        let exchange = exchange.to_string();
        let token_opt = token.map(str::to_string);
        tokio_runtime().spawn(async move {
            fetch_symbols(inner, &exchange, token_opt.as_deref()).await;
        });
    }

    /// Force a background fetch for `exchange` symbols, bypassing the cache.
    pub fn force_refresh_symbols(&self, exchange: &str) {
        self.force_refresh_symbols_with_token(exchange, None);
    }

    /// Force a background fetch for `exchange` symbols with optional token.
    pub fn force_refresh_symbols_with_token(&self, exchange: &str, token: Option<&str>) {
        let inner = Arc::clone(&self.inner);
        let exchange = exchange.to_string();
        let token_opt = token.map(str::to_string);
        tokio_runtime().spawn(async move {
            fetch_symbols(inner, &exchange, token_opt.as_deref()).await;
        });
    }

    /// Prefetch symbols for every exchange currently returned by the exchange list.
    pub fn prefetch_all_symbols(&self) {
        let exchanges = self.inner.lock().unwrap().exchanges.clone();
        for exchange in exchanges {
            self.prefetch_symbols(&exchange);
        }
    }

    /// Prefetch exchanges and symbols for all exchanges configured in the user's modules during a login session.
    pub fn prefetch_for_modules(&self, module_exchanges: &[String], token: Option<&str>) {
        self.prefetch_exchanges_with_token(token);
        for exchange in module_exchanges {
            let ex = exchange.trim();
            if !ex.is_empty() {
                self.prefetch_symbols_with_token(ex, token);
            }
        }
    }

    /// Refresh all registry data using the active login session.
    pub fn refresh_for_session(&self, token: Option<&str>) {
        let loaded_exchanges: Vec<String> = {
            let inner = self.inner.lock().unwrap();
            inner.symbols.keys().cloned().collect()
        };
        self.prefetch_exchanges_with_token(token);
        for exchange in loaded_exchanges {
            self.force_refresh_symbols_with_token(&exchange, token);
        }
    }
}

// ---------------------------------------------------------------------------
// Async fetch helpers
// ---------------------------------------------------------------------------

async fn fetch_exchanges(inner: Arc<Mutex<RegistryInner>>, token: Option<&str>) {
    let base = gateway_base();
    if base.trim().is_empty() {
        let mut guard = inner.lock().unwrap();
        guard.exchanges_fetch_in_flight = false;
        guard.fetch_failed = true;
        return;
    }
    let url = format!("{base}/api/v1/exchanges");
    info!("GatewayRegistry: fetching exchanges from API: {url}");

    let client = reqwest::Client::new();
    let mut req = client
        .get(&url)
        .header("Accept", "application/json")
        .header("Origin", base.clone())
        .header("Referer", format!("{}/", base));

    if let Some(t) = token {
        req = req.bearer_auth(t);
    } else if let Ok(Some(session)) = session_store::load_session() {
        req = req.bearer_auth(session.access_token);
    }

    match req.send().await {
        Ok(resp) if resp.status().is_success() => {
            match resp.text().await {
                Ok(body) => match parse_exchanges_body(&body) {
                    Ok(infos) => {
                        let infos = compiled_exchange_infos(infos);
                        let ids: Vec<String> = infos.iter().map(|e| e.id.clone()).collect();
                        info!(
                            "GatewayRegistry: {} usable exchanges loaded from CoinWatch API",
                            ids.len()
                        );
                        let mut guard = inner.lock().unwrap();
                        guard.exchanges = ids;
                        guard.exchange_infos = infos;
                        guard.exchanges_loaded = true;
                        guard.fetch_failed = false;
                        guard.exchanges_fetch_in_flight = false;
                    }
                    Err(e) => {
                        error!("GatewayRegistry: exchanges parse error: {e}");
                        inner.lock().unwrap().fetch_failed = true;
                    }
                },
                Err(e) => {
                    error!("GatewayRegistry: failed to read exchanges response: {e}");
                    inner.lock().unwrap().fetch_failed = true;
                }
            }
        }
        Ok(resp) => {
            let status = resp.status();
            if status.as_u16() == 402 {
                crate::data::credits::CreditStore::record(
                    "Exchanges",
                    "Not enough credits for market data catalog",
                    0,
                    1,
                    Some(&base),
                );
            }
            error!("GatewayRegistry: exchanges HTTP {}", status);
            inner.lock().unwrap().fetch_failed = true;
        }
        Err(e) => {
            error!("GatewayRegistry: exchanges fetch error: {e}");
            inner.lock().unwrap().fetch_failed = true;
        }
    }
    // Permit a later caller to retry after any unsuccessful response or parse failure.
    inner.lock().unwrap().exchanges_fetch_in_flight = false;
}

async fn fetch_symbols(inner: Arc<Mutex<RegistryInner>>, exchange: &str, token: Option<&str>) {
    let base = gateway_base();
    let lower_exchange = exchange.trim().to_lowercase();
    if base.trim().is_empty() {
        let mut guard = inner.lock().unwrap();
        guard.symbol_fetches_in_flight.remove(exchange);
        guard.symbol_fetches_in_flight.remove(&lower_exchange);
        return;
    }
    let encoded_exchange = urlencoding::encode(&lower_exchange);
    let url = format!("{base}/api/v1/symbols?exchange={encoded_exchange}");
    info!("GatewayRegistry: fetching symbols for {exchange} from API: {url}");

    let client = reqwest::Client::new();
    let mut req = client
        .get(&url)
        .header("Accept", "application/json")
        .header("Origin", base.clone())
        .header("Referer", format!("{}/", base));

    if let Some(t) = token {
        req = req.bearer_auth(t);
    } else if let Ok(Some(session)) = session_store::load_session() {
        req = req.bearer_auth(session.access_token);
    }

    match req.send().await {
        Ok(resp) if resp.status().is_success() => {
            match resp.text().await {
                Ok(body) => match parse_symbols_body(&body) {
                    Ok(infos) => {
                        let sym_strings: Vec<String> = infos.iter().map(|s| s.symbol.clone()).collect();
                        info!("GatewayRegistry: {} symbols loaded for {exchange}", sym_strings.len());
                        let mut guard = inner.lock().unwrap();
                        guard.symbols.insert(exchange.to_string(), sym_strings.clone());
                        guard.symbols.insert(lower_exchange.clone(), sym_strings);
                        guard.symbol_infos.insert(exchange.to_string(), infos.clone());
                        guard.symbol_infos.insert(lower_exchange.clone(), infos);
                        guard.symbol_fetches_in_flight.remove(exchange);
                        guard.symbol_fetches_in_flight.remove(&lower_exchange);
                    }
                    Err(e) => {
                        error!("GatewayRegistry: symbols parse error for {exchange}: {e}");
                        let mut guard = inner.lock().unwrap();
                        guard.symbol_fetches_in_flight.remove(exchange);
                        guard.symbol_fetches_in_flight.remove(&lower_exchange);
                    }
                },
                Err(e) => {
                    error!("GatewayRegistry: failed to read symbols response for {exchange}: {e}");
                    let mut guard = inner.lock().unwrap();
                    guard.symbol_fetches_in_flight.remove(exchange);
                    guard.symbol_fetches_in_flight.remove(&lower_exchange);
                }
            }
        }
        Ok(resp) => {
            let status = resp.status();
            if status.as_u16() == 402 {
                crate::data::credits::CreditStore::record(
                    "Watchlist",
                    "Not enough credits for symbol catalog",
                    0,
                    1,
                    Some(&base),
                );
            }
            error!("GatewayRegistry: symbols HTTP {} for {exchange}", status);
            let mut guard = inner.lock().unwrap();
            guard.symbol_fetches_in_flight.remove(exchange);
            guard.symbol_fetches_in_flight.remove(&lower_exchange);
        }
        Err(e) => {
            error!("GatewayRegistry: symbols fetch error for {exchange}: {e}");
            let mut guard = inner.lock().unwrap();
            guard.symbol_fetches_in_flight.remove(exchange);
            guard.symbol_fetches_in_flight.remove(&lower_exchange);
        }
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_returned_before_load() {
        let reg = GatewayRegistry {
            inner: Arc::new(Mutex::new(RegistryInner::default())),
        };
        // Exchanges: returns built-in defaults when empty
        let exch = reg.exchanges();
        assert!(!exch.is_empty());
        assert!(exch.contains(&"binance".to_string()));

        // Symbols: returns built-in defaults when empty
        let syms = reg.symbols("binance");
        assert!(!syms.is_empty());
        assert!(syms.contains(&"BTC/USDT".to_string()));
    }

    #[cfg(feature = "exchange-binance")]
    #[test]
    fn loaded_catalog_drops_uncompiled_venues() {
        let filtered = compiled_exchange_infos(vec![
            ExchangeInfo::new("binance", "binance", "Binance"),
            ExchangeInfo::new("not-a-real-exchange", "not-a-real-exchange", "Nope"),
        ]);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, "binance");
    }

    #[cfg(feature = "exchange-binance")]
    #[test]
    fn fallback_catalog_only_contains_compiled_venues() {
        assert!(
            compiled_default_exchanges()
                .iter()
                .all(|id| is_compiled_exchange(id))
        );
    }

    #[test]
    fn fallback_market_matrix_matches_the_catalog() {
        let reg = GatewayRegistry {
            inner: Arc::new(Mutex::new(RegistryInner::default())),
        };
        let summary = |exchange: &str| {
            reg.markets(exchange)
                .into_iter()
                .map(|market| (market.market_type, market.history))
                .collect::<Vec<_>>()
        };

        assert_eq!(
            summary("binance"),
            vec![
                ("spot".to_string(), true),
                ("swap".to_string(), true),
                ("future".to_string(), false),
            ]
        );
        assert_eq!(
            summary("binanceusdm"),
            vec![("swap".to_string(), true), ("future".to_string(), true)]
        );
        assert_eq!(
            summary("bitget"),
            vec![("spot".to_string(), true), ("swap".to_string(), true)]
        );
        assert_eq!(
            summary("bybit"),
            vec![
                ("spot".to_string(), true),
                ("swap".to_string(), true),
                ("future".to_string(), true),
            ]
        );
        assert_eq!(
            summary("hyperliquid"),
            vec![("spot".to_string(), true), ("swap".to_string(), true)]
        );
        assert_eq!(summary("kraken"), vec![("spot".to_string(), true)]);
        assert_eq!(
            summary("krakenfutures"),
            vec![("swap".to_string(), true), ("future".to_string(), true)]
        );
        assert_eq!(
            summary("okx"),
            vec![
                ("spot".to_string(), true),
                ("swap".to_string(), true),
                ("future".to_string(), true),
            ]
        );
        assert!(reg.catalog_markets("binance").is_none());
    }

    #[test]
    fn loaded_markets_override_the_fallback_matrix() {
        let mut binance = ExchangeInfo::new("binance", "binance", "Binance");
        binance.markets = vec![
            MarketInfo::new("spot", "Spot", "spot", true),
            MarketInfo::new("swap", "Perpetual", "swap", true),
        ];
        let reg = GatewayRegistry {
            inner: Arc::new(Mutex::new(RegistryInner {
                exchanges: vec!["binance".to_string()],
                exchange_infos: vec![binance],
                exchanges_loaded: true,
                ..Default::default()
            })),
        };

        let markets = reg.catalog_markets("binance").expect("loaded markets");
        assert_eq!(markets.len(), 2);
        assert_eq!(markets[1].label, "Perpetual");
        assert_eq!(reg.markets("BINANCE").len(), 2);
        assert_eq!(reg.markets("kraken")[0].market_type, "spot");
    }

    #[test]
    fn defaults_follow_the_exchange_quote() {
        let reg = GatewayRegistry {
            inner: Arc::new(Mutex::new(RegistryInner::default())),
        };
        assert!(reg.symbols("binanceusdm").contains(&"BTC/USDT:USDT".to_string()));
        assert!(reg.symbols("hyperliquid").contains(&"BTC/USDC".to_string()));
        assert!(reg.symbols("hyperliquid").contains(&"BTC/USDC:USDC".to_string()));
        assert!(reg.symbols("kraken").contains(&"BTC/USD".to_string()));
        assert!(reg.symbols("krakenfutures").contains(&"BTC/USD:USD".to_string()));
        assert!(reg.symbols("bitget").contains(&"BTC/USDT".to_string()));
    }

    #[test]
    fn loaded_exchanges_override_defaults() {
        let reg = GatewayRegistry {
            inner: Arc::new(Mutex::new(RegistryInner {
                exchanges: vec!["myexchange".to_string()],
                ..Default::default()
            })),
        };
        let exch = reg.exchanges();
        assert_eq!(exch, vec!["myexchange".to_string()]);
    }

    #[test]
    fn loaded_symbols_override_defaults() {
        let mut sym_map = HashMap::new();
        sym_map.insert(
            "binance".to_string(),
            vec!["ETH/BTC".to_string(), "SHIB/USDT".to_string()],
        );
        let reg = GatewayRegistry {
            inner: Arc::new(Mutex::new(RegistryInner {
                symbols: sym_map,
                ..Default::default()
            })),
        };
        let syms = reg.symbols("binance");
        assert!(syms.contains(&"ETH/BTC".to_string()));
        assert!(!syms.contains(&"BTC/USDT".to_string()));
    }

    #[test]
    fn unknown_exchange_returns_defaults() {
        let reg = GatewayRegistry {
            inner: Arc::new(Mutex::new(RegistryInner::default())),
        };
        // Even with no loaded data, returns built-in defaults
        let syms = reg.symbols("some_unknown_exchange");
        assert!(!syms.is_empty());
    }

    #[test]
    fn default_catalog_matches_coinwatch() {
        let reg = GatewayRegistry {
            inner: Arc::new(Mutex::new(RegistryInner::default())),
        };
        let catalog = [
            "binance",
            "binanceusdm",
            "bitget",
            "bybit",
            "hyperliquid",
            "kraken",
            "krakenfutures",
            "okx",
        ];
        let mut expected: Vec<String> = catalog
            .iter()
            .filter(|id| is_compiled_exchange(id))
            .map(|id| (*id).to_string())
            .collect();
        if expected.is_empty() {
            expected = catalog.iter().map(|id| (*id).to_string()).collect();
        }
        assert_eq!(reg.exchanges(), expected);

        let infos = reg.exchange_infos();
        let ids: Vec<String> = infos.iter().map(|info| info.id.clone()).collect();
        assert_eq!(ids, expected);
        assert!(infos.iter().all(|info| info.label != "Exchange"));
    }

    #[test]
    fn exchange_and_symbol_infos_fallback_and_loaded() {
        let reg = GatewayRegistry {
            inner: Arc::new(Mutex::new(RegistryInner::default())),
        };
        let ex_infos = reg.exchange_infos();
        assert!(!ex_infos.is_empty());
        assert_eq!(ex_infos[0].id, "binance");

        let sym_infos = reg.symbol_infos("binance");
        assert!(!sym_infos.is_empty());
        assert_eq!(sym_infos[0].symbol, "BTC/USDT");
        assert_eq!(sym_infos[0].base, "BTC");
        assert_eq!(sym_infos[0].quote, "USDT");
    }
}
