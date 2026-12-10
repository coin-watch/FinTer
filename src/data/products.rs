//! One authoritative product taxonomy for `exchange × product`.
//!
//! FinTer used to answer "which exchange provides which product" in three
//! disagreeing places: the CoinWatch contract, a hand-written
//! `available_for_exchange` list, and a `DEFAULT_MARKETS_*` table in the
//! gateway registry. This module is the single answer.
//!
//! Four orthogonal axes are modelled separately, because they were being
//! conflated into one `spot | margin | futures` enum plus ad-hoc string
//! inference:
//!
//! | axis | type | values |
//! | --- | --- | --- |
//! | product / instrument | [`MarketType`] | `spot`, `swap` (perpetual), `future` (dated) |
//! | account / margin mode | [`AccountMode`] | `cash`, `margin` — a venue account capability, not a catalog product |
//! | execution mode | [`TradingMode`](crate::data::trade_store::TradingMode) | `paper`, `live` |
//! | venue adapter | [`exchange_adapter_id`] | the ccxt class serving a product (one catalog id is one venue) |
//!
//! The product axis, the per-venue matrix and the adapter resolution mirror
//! `packages/contracts/src/exchanges.ts` in the realtime-ondemand workspace
//! (`MARKET_TYPES`, `EXCHANGE_MARKETS`, `exchangeAdapterId`, `inferMarketType`).
//! The contract is the source of truth. It deliberately carries **no options
//! and no margin product** — "there is no feed or storage contract for them
//! yet" — so neither does this module: [`MarketType`] has exactly three
//! variants and margin lives on the account axis.
//!
//! **One catalog id is one venue.** A venue advertises only the product
//! families that do not have a dedicated catalog id of their own: Binance is
//! three ids (`binance` spot, `binanceusdm` USD-M, `binancecoinm` COIN-M), so
//! `binance` offers no futures at all. The inference helpers below therefore
//! clamp their answer to what the venue advertises ([`advertises`]): the
//! contract leaves that gate to `marketForExchange`, and FinTer's panes are
//! keyed by catalog id, so a product the row does not carry is never returned
//! for it.
//!
//! [`EXCHANGE_CATALOG`] is the compiled matrix, and nothing in this build fetches
//! a catalog over the network: the runtime source is
//! [`GatewayRegistry`](crate::data::gateway_registry::GatewayRegistry), which is
//! seeded from the venues' own ccxt `load_markets` and falls back to these lists
//! when a venue cannot be reached. Keep the two in step — the tests here pin the
//! matrix a build advertises.

use std::fmt;

// ---------------------------------------------------------------------------
// Axis 1 — product / instrument
// ---------------------------------------------------------------------------

/// Product/instrument family. Mirrors `MARKET_TYPES` in the CoinWatch contract.
///
/// `swap` is a perpetual and `future` is a dated contract; neither implies the
/// other. Options and margin are intentionally absent: the contract has no
/// feed or storage contract for them, so they cannot be a product here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MarketType {
    /// Cash market: the base asset is bought and delivered.
    Spot,
    /// Perpetual derivative (no expiry in the symbol).
    Swap,
    /// Dated derivative (an expiry in the symbol, e.g. `-250926`).
    Future,
}

impl MarketType {
    /// Every product family the contract defines, in contract order.
    pub const ALL: [MarketType; 3] = [MarketType::Spot, MarketType::Swap, MarketType::Future];

    /// Serde name used by the contract and by the `/api/v1` `type` parameter.
    pub const fn as_str(self) -> &'static str {
        match self {
            MarketType::Spot => "spot",
            MarketType::Swap => "swap",
            MarketType::Future => "future",
        }
    }

    /// Parse a contract serde name (`spot`, `swap`, `future`).
    ///
    /// Strict about the vocabulary — `futures`, `perpetual` and `margin` are
    /// not contract product names. Use [`MarketType::parse_gateway`] for the
    /// looser vocabulary ccxt and saved layouts use.
    ///
    /// The name follows the contract's own `isMarketType`/serde names, and the
    /// `Option` return is deliberate: an unknown name must be rejected rather
    /// than defaulted to spot.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(value: &str) -> Option<Self> {
        let value = value.trim();
        if value.eq_ignore_ascii_case("spot") {
            Some(MarketType::Spot)
        } else if value.eq_ignore_ascii_case("swap") {
            Some(MarketType::Swap)
        } else if value.eq_ignore_ascii_case("future") {
            Some(MarketType::Future)
        } else {
            None
        }
    }

    /// Parse the looser `type` vocabulary used by ccxt, the gateway symbol
    /// catalog and saved layouts.
    pub fn parse_gateway(value: &str) -> Option<Self> {
        let value = value.trim();
        if value.eq_ignore_ascii_case("spot") || value.eq_ignore_ascii_case("cash") {
            Some(MarketType::Spot)
        } else if value.eq_ignore_ascii_case("swap")
            || value.eq_ignore_ascii_case("perpetual")
            || value.eq_ignore_ascii_case("perp")
        {
            Some(MarketType::Swap)
        } else if value.eq_ignore_ascii_case("future") || value.eq_ignore_ascii_case("futures") {
            Some(MarketType::Future)
        } else {
            None
        }
    }

    /// Whether the product is a derivative (margin/leverage/positions apply).
    pub const fn is_derivative(self) -> bool {
        !matches!(self, MarketType::Spot)
    }

    /// Venue-independent label, used when the catalog supplies none.
    pub const fn default_label(self) -> &'static str {
        match self {
            MarketType::Spot => "Spot",
            MarketType::Swap => "Perpetual",
            MarketType::Future => "Futures",
        }
    }
}

impl fmt::Display for MarketType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// ---------------------------------------------------------------------------
// Axis 2 — account / margin mode
// ---------------------------------------------------------------------------

/// How a venue account is traded.
///
/// Margin is an **account** capability, not a catalog product: `EXCHANGE_MARKETS`
/// advertises no margin product for any venue. The desk keeps the mode because
/// order placement and balance lookups need it (ccxt `defaultType` / `type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AccountMode {
    /// Cash account; no borrowing.
    Cash,
    /// Margin account; borrowing against collateral.
    Margin,
}

impl AccountMode {
    pub const ALL: [AccountMode; 2] = [AccountMode::Cash, AccountMode::Margin];

    pub const fn as_str(self) -> &'static str {
        match self {
            AccountMode::Cash => "cash",
            AccountMode::Margin => "margin",
        }
    }

    /// Parse an account-mode name (`cash`, `margin`); `spot` is accepted as a
    /// synonym for cash because that is how venues spell it.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(value: &str) -> Option<Self> {
        let value = value.trim();
        if value.eq_ignore_ascii_case("cash") || value.eq_ignore_ascii_case("spot") {
            Some(AccountMode::Cash)
        } else if value.eq_ignore_ascii_case("margin") {
            Some(AccountMode::Margin)
        } else {
            None
        }
    }

    /// Upper-case desk label (`CASH` / `MARGIN`).
    pub const fn label(self) -> &'static str {
        match self {
            AccountMode::Cash => "CASH",
            AccountMode::Margin => "MARGIN",
        }
    }

    pub const fn is_margin(self) -> bool {
        matches!(self, AccountMode::Margin)
    }

    /// ccxt `options.defaultType` (and balance `type` param) for a spot product
    /// in this account mode.
    pub fn ccxt_default_type(self, exchange: &str) -> &'static str {
        match self {
            // Bybit exposes margin trading through its unified spot account;
            // "margin" is not a valid default type there.
            AccountMode::Margin if exchange.trim().eq_ignore_ascii_case("bybit") => "spot",
            AccountMode::Margin => "margin",
            AccountMode::Cash => "spot",
        }
    }
}

/// Venues whose ccxt adapter exposes a margin account the desk can settle
/// against.
///
/// This is an account capability, not a catalog product: `EXCHANGE_MARKETS`
/// advertises no margin product anywhere. The list keeps the desk's `MARGIN`
/// selector reachable exactly where order placement and balance lookups already
/// supported it; it never adds a product.
const MARGIN_ACCOUNT_VENUES: &[&str] = &["binance", "bitget", "bybit", "kraken", "okx"];

const CASH_ONLY: &[AccountMode] = &[AccountMode::Cash];
const CASH_AND_MARGIN: &[AccountMode] = &[AccountMode::Cash, AccountMode::Margin];

/// Account modes the desk can offer for `exchange`.
///
/// Unknown venues get [`CASH_ONLY`]: FinTer must not invent a margin account
/// for a venue it has no contract for.
pub fn account_modes_for(exchange: &str) -> &'static [AccountMode] {
    let id = exchange.trim();
    if MARGIN_ACCOUNT_VENUES
        .iter()
        .any(|venue| venue.eq_ignore_ascii_case(id))
    {
        CASH_AND_MARGIN
    } else {
        CASH_ONLY
    }
}

// ---------------------------------------------------------------------------
// Axis 3 — asset class
// ---------------------------------------------------------------------------

/// What an instrument tracks, orthogonal to [`MarketType`] and to the venue.
///
/// Mirrors `ASSET_CLASSES` in the contract. Stock and commodity products are
/// listed inside the ordinary spot/swap/future catalogs, so `product` alone
/// cannot tell a tokenized equity from a crypto pair; the asset class carries
/// that distinction. `crypto` is the default: the contract omits
/// `assetClass` for any family that is crypto-only *or* that mixes classes,
/// because one family-level value cannot describe a mixed family and a wrong
/// label is worse than the default.
///
/// This is **not** inferred from symbols. `AAPLB`, `XAAPL`, `RAAPL` and `TSLAX`
/// are venue branding conventions that change; the catalog is the only source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum AssetClass {
    /// Crypto pair, tokenized or native. The default when the catalog is silent.
    #[default]
    Crypto,
    /// Tokenized equity.
    Equity,
    /// Commodity (`XAAPL`-style token or a commodity derivative).
    Commodity,
    /// Foreign-exchange pair.
    Fx,
    /// Equity/volatility index.
    Index,
}

impl AssetClass {
    /// Every asset class the contract defines, in contract order.
    pub const ALL: [AssetClass; 5] = [
        AssetClass::Crypto,
        AssetClass::Equity,
        AssetClass::Commodity,
        AssetClass::Fx,
        AssetClass::Index,
    ];

    /// Serde name used by the contract and by `/api/v1/exchanges`.
    pub const fn as_str(self) -> &'static str {
        match self {
            AssetClass::Crypto => "crypto",
            AssetClass::Equity => "equity",
            AssetClass::Commodity => "commodity",
            AssetClass::Fx => "fx",
            AssetClass::Index => "index",
        }
    }

    /// Parse a contract serde name; `None` for anything the contract does not
    /// define, so callers default to [`AssetClass::Crypto`] instead of guessing.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(value: &str) -> Option<Self> {
        let value = value.trim();
        AssetClass::ALL
            .into_iter()
            .find(|class| class.as_str().eq_ignore_ascii_case(value))
    }

    /// Whether this is the default class (the catalog said nothing).
    pub const fn is_crypto(self) -> bool {
        matches!(self, AssetClass::Crypto)
    }
}

impl fmt::Display for AssetClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// ---------------------------------------------------------------------------
// Axis 4 — venue adapter resolution
// ---------------------------------------------------------------------------

/// True when `id` ends with `suffix`, ASCII case-insensitively, without
/// allocating. Used on render paths.
fn ends_with_ignore_ascii_case(id: &str, suffix: &str) -> bool {
    let id = id.trim().as_bytes();
    let suffix = suffix.as_bytes();
    id.len() >= suffix.len() && id[id.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// The ccxt adapter class for a catalog id + product.
///
/// Mirrors `exchangeAdapterId`: one catalog id is one venue, so the adapter is
/// the id itself — `binanceusdm` and `binancecoinm` resolve to themselves.
/// `binance` used to multiplex all three families (`binance` + `swap` →
/// `binanceusdm`, + `future` → `binancecoinm`); it advertises spot only now, so
/// those mappings are gone on purpose: a stale `binance` + derivatives request
/// must fail instead of silently serving another venue's product under the
/// wrong catalog id. Balance and credential lookups keep using the pane's venue
/// id, because credentials are configured per catalog id.
pub fn exchange_adapter_id(id: &str, _product: MarketType) -> String {
    id.to_string()
}

/// The derivative product a dedicated adapter id implies, if any.
///
/// Mirrors `dedicatedMarketType`. Dedicated derivative adapters are derivative
/// venues regardless of the requested type.
pub fn dedicated_product(id: &str) -> Option<MarketType> {
    if ends_with_ignore_ascii_case(id, "usdm") {
        Some(MarketType::Swap)
    } else if ends_with_ignore_ascii_case(id, "coinm") || ends_with_ignore_ascii_case(id, "futures")
    {
        Some(MarketType::Future)
    } else {
        None
    }
}

/// True for `*usdm` / `*coinm` / `*futures` adapter ids.
pub fn is_dedicated_derivative_adapter(id: &str) -> bool {
    dedicated_product(id).is_some()
}

/// A requested product wins when the venue advertises it; otherwise a dedicated
/// derivative adapter keeps its historical fallback; otherwise the venue's own
/// first advertised product is served.
///
/// Mirrors `resolveMarketType` for the first two steps, with one deliberate
/// FinTer-side clamp: the contract answers with the request and leaves the gate
/// to `marketForExchange`, but a pane here is keyed by catalog id and must never
/// hold a product the venue does not advertise. So `binance` + `future` resolves
/// to `spot` (its only row), never to futures. A venue with no product contract
/// keeps the request.
pub fn resolve_product(id: &str, requested: MarketType) -> MarketType {
    if advertises(id, requested) {
        return requested;
    }
    if let Some(dedicated) = dedicated_product(id) {
        return dedicated;
    }
    default_product(id).unwrap_or(requested)
}

/// The first product `id` advertises, i.e. the one a pane falls back to.
///
/// `None` means FinTer has no product contract for the venue; callers must keep
/// their own documented fallback rather than inventing a product.
pub fn default_product(id: &str) -> Option<MarketType> {
    products_for(id).first().map(|entry| entry.product)
}

// ---------------------------------------------------------------------------
// The product matrix (mirrors EXCHANGE_MARKETS)
// ---------------------------------------------------------------------------

/// One tradable product family a catalog id exposes.
///
/// Mirrors `ExchangeMarket` in the contract: `type` → [`ExchangeProduct::product`],
/// `label`, `history`, and the optional `assetClass` → [`ExchangeProduct::asset_class`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExchangeProduct {
    pub product: MarketType,
    /// Venue-specific label from the contract (`Spot`, `Perpetual`,
    /// `USD-M Futures`, `COIN-M Futures`, …).
    pub label: &'static str,
    /// Whether the CHD replay/backfill path covers this product family.
    pub history: bool,
    /// Asset class of the whole family; [`AssetClass::Crypto`] when the contract
    /// omits `assetClass`.
    pub asset_class: AssetClass,
}

impl ExchangeProduct {
    /// A crypto product family, i.e. one the contract leaves `assetClass` unset.
    pub const fn new(product: MarketType, label: &'static str, history: bool) -> Self {
        Self {
            product,
            label,
            history,
            asset_class: AssetClass::Crypto,
        }
    }

    /// A family the contract marks as one non-crypto class
    /// (`ExchangeMarket.assetClass`).
    pub const fn with_asset_class(self, asset_class: AssetClass) -> Self {
        Self {
            asset_class,
            ..self
        }
    }

    /// Whether `module` can serve this product family, using this row's
    /// `history` flag.
    pub fn supports(self, module: ModuleKind) -> ModuleSupport {
        support_for(&self, module)
    }
}

/// One venue in the product matrix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExchangeCatalog {
    /// Catalog/ccxt id, e.g. `binance`.
    pub id: &'static str,
    /// Display label from the contract's `EXCHANGE_LABELS`.
    pub label: &'static str,
    /// Advertised product families, in contract order.
    pub products: &'static [ExchangeProduct],
}

/// Authoritative fallback product matrix for the nine advertised catalog ids.
///
/// Mirrors `EXCHANGE_MARKETS` in
/// `realtime-ondemand/packages/contracts/src/exchanges.ts` exactly — same ids,
/// same order, same products, same labels, same `history` flags. The tests in
/// this module pin it to that fixture. `history: false` means live-only
/// (Binance COIN-M: ccxt.pro streams it, CHD publishes no COIN-M venue, so
/// replay must report `unsupported` rather than replay it as USD-M).
///
/// One catalog id is one venue: `binance` carries spot only, and USD-M/COIN-M
/// appear under their own ids `binanceusdm`/`binancecoinm`. A product that has
/// its own catalog id is never advertised by a sibling venue.
pub const EXCHANGE_CATALOG: &[ExchangeCatalog] = &[
    ExchangeCatalog {
        id: "binance",
        label: "Binance",
        // Spot only: USD-M and COIN-M have their own catalog ids, so offering
        // them here would advertise the same products twice under one venue.
        products: &[ExchangeProduct::new(MarketType::Spot, "Spot", true)],
    },
    ExchangeCatalog {
        id: "binancecoinm",
        label: "Binance COIN-M Futures",
        products: &[
            ExchangeProduct::new(MarketType::Swap, "COIN-M Perpetual", false),
            ExchangeProduct::new(MarketType::Future, "COIN-M Dated Futures", false),
        ],
    },
    ExchangeCatalog {
        id: "binanceusdm",
        label: "Binance USD-M Futures",
        products: &[
            ExchangeProduct::new(MarketType::Swap, "USD-M Futures", true),
            ExchangeProduct::new(MarketType::Future, "USD-M Dated Futures", true),
        ],
    },
    ExchangeCatalog {
        id: "bitget",
        label: "Bitget",
        products: &[
            ExchangeProduct::new(MarketType::Spot, "Spot", true),
            ExchangeProduct::new(MarketType::Swap, "Perpetual", true),
        ],
    },
    ExchangeCatalog {
        id: "bybit",
        label: "Bybit",
        products: &[
            ExchangeProduct::new(MarketType::Spot, "Spot", true),
            ExchangeProduct::new(MarketType::Swap, "Perpetual", true),
            ExchangeProduct::new(MarketType::Future, "Futures", true),
        ],
    },
    ExchangeCatalog {
        id: "hyperliquid",
        label: "Hyperliquid",
        products: &[
            ExchangeProduct::new(MarketType::Spot, "Spot", true),
            ExchangeProduct::new(MarketType::Swap, "Perpetual", true),
        ],
    },
    ExchangeCatalog {
        id: "kraken",
        label: "Kraken",
        products: &[ExchangeProduct::new(MarketType::Spot, "Spot", true)],
    },
    ExchangeCatalog {
        id: "krakenfutures",
        label: "Kraken Futures",
        products: &[
            ExchangeProduct::new(MarketType::Swap, "Perpetual", true),
            ExchangeProduct::new(MarketType::Future, "Futures", true),
        ],
    },
    ExchangeCatalog {
        id: "okx",
        label: "OKX",
        products: &[
            ExchangeProduct::new(MarketType::Spot, "Spot", true),
            ExchangeProduct::new(MarketType::Swap, "Perpetual", true),
            ExchangeProduct::new(MarketType::Future, "Futures", true),
        ],
    },
];

/// Dedicated derivative adapters that are not catalog ids of their own.
///
/// Ordinary builds reach every advertised family through a catalog id
/// (`binanceusdm`, `binancecoinm`, `krakenfutures`). A build may still enable
/// such an adapter directly (`--features exchange-kucoinfutures`, or any venue
/// whose ccxt id ends in `usdm`/`coinm`/`futures`), so these rows keep the
/// fallback honest instead of reporting a spot market the venue does not have.
/// They mirror the catalog rows with the same shape, so two COIN-M ids cannot
/// describe the family differently.
const DEDICATED_COINM: &[ExchangeProduct] = &[
    ExchangeProduct::new(MarketType::Swap, "COIN-M Perpetual", false),
    ExchangeProduct::new(MarketType::Future, "COIN-M Dated Futures", false),
];
const DEDICATED_USDM: &[ExchangeProduct] = &[
    ExchangeProduct::new(MarketType::Swap, "USD-M Futures", true),
    ExchangeProduct::new(MarketType::Future, "USD-M Dated Futures", true),
];
const DEDICATED_FUTURES: &[ExchangeProduct] = &[
    ExchangeProduct::new(MarketType::Swap, "Perpetual", true),
    ExchangeProduct::new(MarketType::Future, "Futures", true),
];

fn dedicated_products(id: &str) -> Option<&'static [ExchangeProduct]> {
    if ends_with_ignore_ascii_case(id, "usdm") {
        Some(DEDICATED_USDM)
    } else if ends_with_ignore_ascii_case(id, "coinm") {
        Some(DEDICATED_COINM)
    } else if ends_with_ignore_ascii_case(id, "futures") {
        Some(DEDICATED_FUTURES)
    } else {
        None
    }
}

/// The matrix row for `id`, or `None` when the venue is not advertised.
pub fn catalog(id: &str) -> Option<&'static ExchangeCatalog> {
    let id = id.trim();
    EXCHANGE_CATALOG
        .iter()
        .find(|entry| entry.id.eq_ignore_ascii_case(id))
}

/// Catalog ids in the matrix, in contract order.
pub fn catalog_ids() -> impl Iterator<Item = &'static str> {
    EXCHANGE_CATALOG.iter().map(|entry| entry.id)
}

/// Display label for a catalog id.
pub fn exchange_label(id: &str) -> Option<&'static str> {
    catalog(id).map(|entry| entry.label)
}

/// The venue's display name, never the raw catalog id.
///
/// A venue outside the catalog keeps its own spelling rather than being shown
/// as a lowercase adapter id: `kucoin` → `Kucoin`, `binance` → `Binance`.
pub fn exchange_display_name(id: &str) -> String {
    match exchange_label(id) {
        Some(label) => label.to_string(),
        None => {
            let trimmed = id.trim();
            let mut chars = trimmed.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        }
    }
}

/// Display text for one `exchange × product`, e.g. `Binance · USD-M Futures`.
///
/// The product half is the catalog's own label ([`ExchangeProduct::label`]),
/// never a generic `SPOT`/`FUTURES`: a USD-M perpetual and a COIN-M contract
/// must not read the same. When the venue has no row for the product the
/// venue-independent [`MarketType::default_label`] is used, and the contract's
/// name wins as soon as one exists.
pub fn exchange_product_label(id: &str, product: MarketType) -> String {
    let venue = exchange_display_name(id);
    let product = product_for(id, product).map_or(product.default_label(), |row| row.label);
    format!("{venue} · {product}")
}

/// Products `id` advertises: the catalog row, else the dedicated-derivative
/// fallback for adapter ids that are not catalog ids of their own.
///
/// `None` means FinTer has no product contract for the venue. Callers must
/// degrade to an honest empty state (or their own documented display default)
/// instead of inventing a product.
pub fn advertised(id: &str) -> Option<&'static [ExchangeProduct]> {
    catalog(id)
        .map(|entry| entry.products)
        .or_else(|| dedicated_products(id))
}

/// Products `id` advertises, or an empty slice for an unknown venue.
pub fn products_for(id: &str) -> &'static [ExchangeProduct] {
    advertised(id).unwrap_or(&[])
}

/// The advertised row for one product family.
pub fn product_for(id: &str, product: MarketType) -> Option<ExchangeProduct> {
    products_for(id)
        .iter()
        .copied()
        .find(|entry| entry.product == product)
}

/// Whether `id` advertises `product`.
pub fn advertises(id: &str, product: MarketType) -> bool {
    product_for(id, product).is_some()
}

/// Whether the CHD replay/backfill path covers `product` on `id`.
pub fn supports_history(id: &str, product: MarketType) -> bool {
    product_for(id, product).is_some_and(|entry| entry.history)
}

// ---------------------------------------------------------------------------
// Symbol-shape inference (mirrors inferMarketType)
// ---------------------------------------------------------------------------

fn is_dated_symbol(symbol: &str) -> bool {
    let Some((_, suffix)) = symbol.rsplit_once('-') else {
        return false;
    };
    suffix.len() == 6 && suffix.chars().all(|c| c.is_ascii_digit())
}

/// True when the symbol's shape names a derivative: a `:settle` suffix
/// (`BTC/USDT:USDT`) or a `-YYMMDD` expiry (`BTC/USD-250926`).
///
/// The compiled symbol fallback ([`crate::data::models::SymbolInfo::from_symbol`])
/// types every symbol `spot`, so a row whose shape is a derivative must not be
/// offered to a spot pane on the strength of that default.
pub fn is_derivative_symbol(symbol: &str) -> bool {
    symbol.contains(':') || is_dated_symbol(symbol.trim())
}

/// Product family for a symbol when the client did not supply one.
///
/// Mirrors `inferMarketType`, in contract order:
/// - an explicit type the venue advertises wins;
/// - dedicated adapter ids keep their historical fallback;
/// - no settle colon → spot;
/// - `-YYMMDD` expiry → future;
/// - any other settle colon → swap.
///
/// The answer is then clamped to what `id` actually advertises: a product the
/// venue has no row for is never returned, so `binance` cannot infer `future`
/// for `BTC/USD:BTC` — that contract belongs to the `binancecoinm` id. The
/// contract leaves this gate to `marketForExchange`; FinTer's panes are keyed by
/// catalog id, so it is applied here instead. A venue with no product contract
/// keeps the pure shape inference.
pub fn infer_product(id: &str, symbol: &str, requested: Option<MarketType>) -> MarketType {
    let inferred = infer_product_shape(id, symbol, requested);
    if advertised(id).is_some() && !advertises(id, inferred) {
        return default_product(id).unwrap_or(inferred);
    }
    inferred
}

/// [`infer_product`] without the advertised-product clamp: the contract's own
/// symbol-shape rules, in contract order.
fn infer_product_shape(id: &str, symbol: &str, requested: Option<MarketType>) -> MarketType {
    if let Some(requested) = requested
        && advertises(id, requested)
    {
        return requested;
    }
    if let Some(dedicated) = dedicated_product(id) {
        return dedicated;
    }
    if !symbol.contains(':') {
        return MarketType::Spot;
    }
    if is_dated_symbol(symbol) {
        return MarketType::Future;
    }
    MarketType::Swap
}

/// Product for an explicit derivative desk selection.
///
/// The desk's `FUTURES` selection follows the symbol first (a `-YYMMDD` expiry
/// is a dated contract) and then the venue's own catalog: a venue that
/// advertises a perpetual stays on it (`binancecoinm` + `BTC/USD:BTC` →
/// `COIN-M Perpetual`), and a venue that advertises no derivative at all answers
/// with the product it does serve, never with an invented futures family.
/// Deliberately narrower than [`infer_product`]: the gateway infers `future`
/// for a `*futures` adapter id, while execution stays on the venue's perpetual
/// product.
pub fn desk_derivative_product(id: &str, symbol: &str) -> MarketType {
    let preferred = if is_dated_symbol(symbol) {
        MarketType::Future
    } else {
        MarketType::Swap
    };
    if advertises(id, preferred) {
        return preferred;
    }
    products_for(id)
        .iter()
        .map(|row| row.product)
        .find(|product| product.is_derivative())
        .or_else(|| default_product(id))
        .unwrap_or(preferred)
}

// ---------------------------------------------------------------------------
// Module capability matrix
// ---------------------------------------------------------------------------

/// A dashboard pane module whose data needs a product.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModuleKind {
    /// OHLCV candles (`/api/v1/ohlcv`, kline stream).
    Chart,
    /// Depth snapshots and deltas (`/api/v1/orderbook`, `orderbook` channel).
    OrderBook,
    /// Trade prints (`trades` channel).
    TradeTape,
    /// `/api/v1/ticker`.
    Ticker,
    /// Symbol catalog (`/api/v1/symbols?exchange=`), filtered by `type`.
    Watchlist,
    /// Coin-level market cap; product-agnostic.
    MarketCap,
    /// Order placement, paper and live.
    Execution,
    /// Open positions and PnL.
    Positions,
    /// `/api/alerts` price alerts; keyed by exchange + symbol, product-agnostic.
    Alerts,
    /// Order-book/trade replay and backfill (CHD venues only).
    History,
}

impl ModuleKind {
    pub const ALL: [ModuleKind; 10] = [
        ModuleKind::Chart,
        ModuleKind::OrderBook,
        ModuleKind::TradeTape,
        ModuleKind::Ticker,
        ModuleKind::Watchlist,
        ModuleKind::MarketCap,
        ModuleKind::Execution,
        ModuleKind::Positions,
        ModuleKind::Alerts,
        ModuleKind::History,
    ];

    /// Map a pane `module_type` string onto a module kind.
    pub fn from_pane_type(module_type: &str) -> Option<Self> {
        let module_type = module_type.trim();
        if module_type.eq_ignore_ascii_case("chart") {
            Some(ModuleKind::Chart)
        } else if module_type.eq_ignore_ascii_case("orderbook")
            || module_type.eq_ignore_ascii_case("order_book")
        {
            Some(ModuleKind::OrderBook)
        } else if module_type.eq_ignore_ascii_case("trades")
            || module_type.eq_ignore_ascii_case("tape")
        {
            Some(ModuleKind::TradeTape)
        } else if module_type.eq_ignore_ascii_case("ticker") {
            Some(ModuleKind::Ticker)
        } else if module_type.eq_ignore_ascii_case("watchlist") {
            Some(ModuleKind::Watchlist)
        } else if module_type.eq_ignore_ascii_case("marketcap")
            || module_type.eq_ignore_ascii_case("market_cap")
        {
            Some(ModuleKind::MarketCap)
        } else if module_type.eq_ignore_ascii_case("execution")
            || module_type.eq_ignore_ascii_case("tradedesk")
        {
            Some(ModuleKind::Execution)
        } else if module_type.eq_ignore_ascii_case("positions") {
            Some(ModuleKind::Positions)
        } else if module_type.eq_ignore_ascii_case("alerts") {
            Some(ModuleKind::Alerts)
        } else if module_type.eq_ignore_ascii_case("history")
            || module_type.eq_ignore_ascii_case("replay")
        {
            Some(ModuleKind::History)
        } else {
            None
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            ModuleKind::Chart => "chart",
            ModuleKind::OrderBook => "orderbook",
            ModuleKind::TradeTape => "trades",
            ModuleKind::Ticker => "ticker",
            ModuleKind::Watchlist => "watchlist",
            ModuleKind::MarketCap => "marketcap",
            ModuleKind::Execution => "execution",
            ModuleKind::Positions => "positions",
            ModuleKind::Alerts => "alerts",
            ModuleKind::History => "history",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            ModuleKind::Chart => "Chart",
            ModuleKind::OrderBook => "Order Book",
            ModuleKind::TradeTape => "Trades",
            ModuleKind::Ticker => "Ticker",
            ModuleKind::Watchlist => "Watchlist",
            ModuleKind::MarketCap => "Market Cap",
            ModuleKind::Execution => "Trade Desk",
            ModuleKind::Positions => "Positions",
            ModuleKind::Alerts => "Alerts",
            ModuleKind::History => "History",
        }
    }

    /// One-line description of what the module shows, for menus and the
    /// empty-pane module selector.
    ///
    /// It lives next to the label so the module list stays single-source: the
    /// selector renders these, and no other module list may carry its own copy.
    pub const fn description(self) -> &'static str {
        match self {
            ModuleKind::Chart => "Candlestick & technical indicators",
            ModuleKind::OrderBook => "Level 2 market depth & ladder",
            ModuleKind::TradeTape => "Real-time executed market tape",
            ModuleKind::Ticker => "Live price, stats & sparkline",
            ModuleKind::Watchlist => "Multi-symbol real-time price tracker",
            ModuleKind::MarketCap => "Crypto capitalization heatmap & table",
            ModuleKind::Execution => "Size and place paper or live orders",
            ModuleKind::Positions => "Open positions and unrealized P&L",
            ModuleKind::Alerts => "Price alerts for an exchange & symbol",
            ModuleKind::History => "Order-book and trade replay",
        }
    }

    /// Whether `module`'s data depends on the product family, so the pane
    /// settings popup offers a `Type` section for it.
    ///
    /// Market cap is coin-level and alerts are keyed by exchange + symbol, so
    /// neither gets the section. History/replay does: which products the replay
    /// path can serve is per-product, and that is what
    /// [`ModuleSupport::LiveOnly`] reports.
    pub const fn needs_product_selection(self) -> bool {
        matches!(
            self,
            ModuleKind::Chart
                | ModuleKind::OrderBook
                | ModuleKind::TradeTape
                | ModuleKind::Ticker
                | ModuleKind::Watchlist
                | ModuleKind::Execution
                | ModuleKind::Positions
                | ModuleKind::History
        )
    }
}

/// One entry in the pane settings popup's module list.
///
/// The list is the single source for both the popup and the agent-facing
/// `module_types` inventory ([`crate::data::pane_layout::module_types`]), so
/// adding a module means adding one variant and one entry — never two arrays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneModule {
    /// A real module: its `module_type` and menu label come from [`ModuleKind`],
    /// so the two cannot drift apart.
    Kind(ModuleKind),
    /// A module that is deliberately outside [`ModuleKind`] because it has no
    /// product dependency at all (news feed, sentiment index, clock).
    Agnostic {
        /// Value persisted in the pane's `module_type`.
        id: &'static str,
        /// Menu text.
        label: &'static str,
        /// One-line description for the empty-pane selector.
        description: &'static str,
    },
}

impl PaneModule {
    /// Value persisted in the pane's `module_type`.
    pub const fn id(self) -> &'static str {
        match self {
            PaneModule::Kind(kind) => kind.as_str(),
            PaneModule::Agnostic { id, .. } => id,
        }
    }

    /// Menu text.
    pub const fn label(self) -> &'static str {
        match self {
            PaneModule::Kind(kind) => kind.label(),
            PaneModule::Agnostic { label, .. } => label,
        }
    }

    /// One-line description shown under the label by the empty-pane module
    /// selector (and by any other list that wants more than a name).
    pub const fn description(self) -> &'static str {
        match self {
            PaneModule::Kind(kind) => kind.description(),
            PaneModule::Agnostic { description, .. } => description,
        }
    }

    /// The module kind, when the module is one FinTer can classify by product.
    pub const fn kind(self) -> Option<ModuleKind> {
        match self {
            PaneModule::Kind(kind) => Some(kind),
            PaneModule::Agnostic { .. } => None,
        }
    }

    /// Whether a pane's `module_type` names this module.
    ///
    /// Saved layouts spell some modules several ways (`tape`, `tradedesk`,
    /// `market_cap`); the product modules accept every alias
    /// [`ModuleKind::from_pane_type`] knows, the agnostic ones their own id.
    pub fn matches(self, module_type: &str) -> bool {
        match self.kind() {
            Some(kind) => ModuleKind::from_pane_type(module_type) == Some(kind),
            None => self.id().eq_ignore_ascii_case(module_type.trim()),
        }
    }
}

/// Every module the pane settings popup offers, in menu order.
///
/// `marketcap`, `alerts` and `history` are [`ModuleKind`]s without a product
/// dependency; `newsfeed`, `feargreed`, `time` and `agent` are product-agnostic
/// modules that deliberately have no `ModuleKind` at all.
///
/// This is the **only** module list: the pane settings popup, the empty-pane
/// selector and the agent-facing inventory
/// ([`crate::data::pane_layout::module_types`]) all render it. Adding a module
/// means adding one entry here.
pub const PANE_MODULES: &[PaneModule] = &[
    PaneModule::Kind(ModuleKind::Chart),
    PaneModule::Kind(ModuleKind::Ticker),
    PaneModule::Kind(ModuleKind::OrderBook),
    PaneModule::Kind(ModuleKind::TradeTape),
    PaneModule::Kind(ModuleKind::Positions),
    PaneModule::Kind(ModuleKind::Execution),
    PaneModule::Kind(ModuleKind::Watchlist),
    PaneModule::Kind(ModuleKind::MarketCap),
    PaneModule::Kind(ModuleKind::Alerts),
    PaneModule::Kind(ModuleKind::History),
    PaneModule::Agnostic {
        id: "newsfeed",
        label: "Newsfeed",
        description: "Real-time crypto & market news",
    },
    PaneModule::Agnostic {
        id: "feargreed",
        label: "Fear and Greed Index",
        description: "Crypto market sentiment index",
    },
    PaneModule::Agnostic {
        id: "time",
        label: "Time",
        description: "Multi-timezone market clocks",
    },
    PaneModule::Agnostic {
        id: "agent",
        label: "AI Agent",
        description: "Market analysis, layout & workspace control",
    },
];

/// Whether a module can serve a product family on a venue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModuleSupport {
    /// Live streaming and replay/backfill both work.
    Supported,
    /// Live only: the venue streams the product but the catalog reports
    /// `history: false`, so replay/backfill must report `unsupported` instead of
    /// substituting another product.
    LiveOnly,
    /// The product is not advertised for the venue, or the module has no
    /// meaning for it (spot has no positions).
    Unsupported,
}

impl ModuleSupport {
    /// Whether the module can show anything at all.
    pub const fn is_usable(self) -> bool {
        !matches!(self, ModuleSupport::Unsupported)
    }

    /// Whether replay/backfill is covered.
    pub const fn has_history(self) -> bool {
        matches!(self, ModuleSupport::Supported)
    }

    /// Whether live streaming works.
    pub const fn is_live(self) -> bool {
        self.is_usable()
    }
}

/// Capability of `module` for one advertised product row.
///
/// The only real constraints in the code today:
/// - spot has no positions — the desk holds a base-asset balance instead
///   (`execution_panel` gates every spot short/leverage affordance on it);
/// - replay/backfill exists only where the catalog reports `history`
///   (Binance COIN-M is live-only);
/// - options and margin accounts are outside the contract, so no module
///   advertises them.
pub fn support_for(advertised: &ExchangeProduct, module: ModuleKind) -> ModuleSupport {
    match module {
        ModuleKind::Positions if advertised.product == MarketType::Spot => {
            ModuleSupport::Unsupported
        }
        ModuleKind::History if !advertised.history => ModuleSupport::LiveOnly,
        _ => ModuleSupport::Supported,
    }
}

/// Capability of `module` for `product` on `exchange`.
pub fn module_support(exchange: &str, product: MarketType, module: ModuleKind) -> ModuleSupport {
    match product_for(exchange, product) {
        Some(advertised) => support_for(&advertised, module),
        None => ModuleSupport::Unsupported,
    }
}

/// Products `module` can serve on `exchange`, in catalog order.
///
/// Empty when the venue advertises nothing the module can use; the caller keeps
/// its honest empty state rather than inventing a product.
pub fn supported_products(exchange: &str, module: ModuleKind) -> Vec<MarketType> {
    products_for(exchange)
        .iter()
        .filter(|entry| entry.supports(module).is_usable())
        .map(|entry| entry.product)
        .collect()
}

// ---------------------------------------------------------------------------
// Tests — pinned to the contract
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Snapshot of `EXCHANGE_MARKETS` and `EXCHANGE_LABELS` from
    /// `/home/chaun/cw/realtime-ondemand/packages/contracts/src/exchanges.ts`.
    ///
    /// Copied by hand on purpose: the point of the test is that FinTer's own
    /// table cannot drift. Update this fixture only when the contract changes,
    /// never to make [`EXCHANGE_CATALOG`] pass.
    /// `(id, label, [(product, product label, history)])`
    type ContractRow = (
        &'static str,
        &'static str,
        &'static [(&'static str, &'static str, bool)],
    );

    const CONTRACT_MARKETS: &[ContractRow] = &[
        // Spot only: USD-M and COIN-M have their own catalog ids below.
        ("binance", "Binance", &[("spot", "Spot", true)]),
        (
            "binancecoinm",
            "Binance COIN-M Futures",
            &[
                ("swap", "COIN-M Perpetual", false),
                ("future", "COIN-M Dated Futures", false),
            ],
        ),
        (
            "binanceusdm",
            "Binance USD-M Futures",
            &[
                ("swap", "USD-M Futures", true),
                ("future", "USD-M Dated Futures", true),
            ],
        ),
        (
            "bitget",
            "Bitget",
            &[("spot", "Spot", true), ("swap", "Perpetual", true)],
        ),
        (
            "bybit",
            "Bybit",
            &[
                ("spot", "Spot", true),
                ("swap", "Perpetual", true),
                ("future", "Futures", true),
            ],
        ),
        (
            "hyperliquid",
            "Hyperliquid",
            &[("spot", "Spot", true), ("swap", "Perpetual", true)],
        ),
        ("kraken", "Kraken", &[("spot", "Spot", true)]),
        (
            "krakenfutures",
            "Kraken Futures",
            &[("swap", "Perpetual", true), ("future", "Futures", true)],
        ),
        (
            "okx",
            "OKX",
            &[
                ("spot", "Spot", true),
                ("swap", "Perpetual", true),
                ("future", "Futures", true),
            ],
        ),
    ];

    #[test]
    fn table_matches_the_contract_matrix() {
        assert_eq!(
            EXCHANGE_CATALOG.len(),
            CONTRACT_MARKETS.len(),
            "catalog id count must match EXCHANGE_MARKETS"
        );
        for (entry, (id, label, products)) in EXCHANGE_CATALOG.iter().zip(CONTRACT_MARKETS) {
            assert_eq!(&entry.id, id, "catalog order must match the contract");
            assert_eq!(&entry.label, label, "{id}: EXCHANGE_LABELS label");
            assert_eq!(
                entry.products.len(),
                products.len(),
                "{id}: product count must match the contract"
            );
            for (product, (market_type, product_label, history)) in
                entry.products.iter().zip(*products)
            {
                assert_eq!(
                    product.product.as_str(),
                    *market_type,
                    "{id}: product type must match the contract"
                );
                assert_eq!(&product.label, product_label, "{id}/{market_type}: label");
                assert_eq!(
                    product.history, *history,
                    "{id}/{market_type}: history flag"
                );
            }
        }
    }

    /// Snapshot of `ASSET_CLASSES` from the contract. The product matrix above
    /// marks no family yet, so the enum is the only thing to pin — but it must
    /// use the contract's vocabulary.
    #[test]
    fn asset_classes_match_the_contract() {
        let contract = ["crypto", "equity", "commodity", "fx", "index"];
        let ours: Vec<&str> = AssetClass::ALL.iter().map(|class| class.as_str()).collect();
        assert_eq!(ours, contract);
        for name in contract {
            assert_eq!(
                AssetClass::from_str(name).map(AssetClass::as_str),
                Some(name),
                "{name} must round-trip"
            );
        }
        assert_eq!(AssetClass::from_str("stocks"), None);
        assert_eq!(AssetClass::from_str(""), None);
        assert_eq!(AssetClass::default(), AssetClass::Crypto);
        assert!(AssetClass::Crypto.is_crypto());
        assert!(!AssetClass::Equity.is_crypto());
    }

    #[test]
    fn unknown_venues_advertise_no_product() {
        assert!(catalog("kucoin").is_none());
        assert!(products_for("kucoin").is_empty());
        assert!(advertised("kucoin").is_none());
        for module in ModuleKind::ALL {
            assert_eq!(
                module_support("kucoin", MarketType::Spot, module),
                ModuleSupport::Unsupported,
                "an unknown venue must not claim {} support",
                module.as_str()
            );
        }
    }

    #[test]
    fn margin_and_options_are_not_products() {
        assert!(MarketType::from_str("margin").is_none());
        assert!(MarketType::from_str("option").is_none());
        assert!(MarketType::from_str("futures").is_none(), "strict parse");
        assert_eq!(MarketType::from_str("future"), Some(MarketType::Future));
        assert_eq!(MarketType::parse_gateway("perp"), Some(MarketType::Swap));
        for entry in EXCHANGE_CATALOG {
            for product in entry.products {
                let label = product.label.to_ascii_lowercase();
                assert!(
                    !label.contains("margin") && !label.contains("option"),
                    "{} advertises an out-of-contract product: {}",
                    entry.id,
                    product.label
                );
            }
        }
    }

    #[test]
    fn adapter_ids_match_the_contract() {
        // exchangeAdapterId: one catalog id is one venue, so the adapter is the
        // id itself — `binance` no longer multiplexes USD-M/COIN-M.
        for (id, _, products) in CONTRACT_MARKETS {
            for (market_type, _, _) in *products {
                let product = MarketType::from_str(market_type).expect("contract name");
                assert_eq!(
                    exchange_adapter_id(id, product),
                    *id,
                    "{id}/{market_type} must keep its own id"
                );
            }
        }
        assert_eq!(
            exchange_adapter_id("binance", MarketType::Future),
            "binance",
            "a stale binance + future request must not be served as another venue"
        );
        assert_eq!(exchange_adapter_id("binance", MarketType::Swap), "binance");
        assert_eq!(
            exchange_adapter_id("BINANCEUSDM", MarketType::Swap),
            "BINANCEUSDM"
        );
        assert_eq!(dedicated_product("binanceusdm"), Some(MarketType::Swap));
        assert_eq!(dedicated_product("binancecoinm"), Some(MarketType::Future));
        assert_eq!(dedicated_product("krakenfutures"), Some(MarketType::Future));
        assert_eq!(dedicated_product("binance"), None);
        assert_eq!(dedicated_product("bybit"), None);
    }

    #[test]
    fn inference_matches_the_contract_rules() {
        let cases: &[(&str, &str, Option<MarketType>, MarketType)] = &[
            ("binance", "BTC/USDT", None, MarketType::Spot),
            ("binanceusdm", "BTC/USDT:USDT", None, MarketType::Swap),
            ("binancecoinm", "BTC/USD:BTC", None, MarketType::Future),
            ("krakenfutures", "BTC/USD:USD", None, MarketType::Future),
            (
                "krakenfutures",
                "BTC/USD:USD",
                Some(MarketType::Spot),
                MarketType::Future,
            ),
            (
                "krakenfutures",
                "BTC/USD:USD",
                Some(MarketType::Swap),
                MarketType::Swap,
            ),
            ("kraken", "BTC/USD", None, MarketType::Spot),
            ("okx", "BTC/USDT:USDT", None, MarketType::Swap),
            ("bybit", "BTC/USDT:USDT", None, MarketType::Swap),
            ("bybit", "BTC/USDT:USDT-261225", None, MarketType::Future),
            ("unknownvenue", "BTC/USDT", None, MarketType::Spot),
            ("unknownvenue", "BTC/USDT:USDT", None, MarketType::Swap),
        ];
        for (id, symbol, requested, expected) in cases {
            assert_eq!(
                infer_product(id, symbol, *requested),
                *expected,
                "{id} {symbol} requested={requested:?}"
            );
        }
    }

    /// The `binance` id is spot-only, so no symbol shape — a USD-M settle
    /// colon, a `-YYMMDD` expiry, or a COIN-M `BTC/USD:BTC` — may infer a
    /// derivative for it. COIN-M belongs to the `binancecoinm` catalog id.
    #[test]
    fn spot_only_binance_never_infers_a_derivative() {
        for symbol in [
            "BTC/USDT",
            "BTC/USDT:USDT",
            "BTC/USD:BTC",
            "BTC/USD:BTC-261225",
        ] {
            assert_eq!(
                infer_product("binance", symbol, None),
                MarketType::Spot,
                "binance {symbol} must stay spot"
            );
            assert_eq!(
                infer_product("binance", symbol, Some(MarketType::Future)),
                MarketType::Spot,
                "binance {symbol} must not accept a futures request"
            );
            assert_eq!(
                resolve_product("binance", MarketType::Future),
                MarketType::Spot,
                "binance {symbol}: the venue serves its first advertised product"
            );
        }
    }

    #[test]
    fn desk_derivative_requests_follow_the_catalog() {
        // The desk stays on the venue's perpetual unless the symbol itself names
        // a dated contract; `binance` has no derivative row at all, so it can
        // never be on futures — not even for a derivative-shaped symbol.
        assert_eq!(
            desk_derivative_product("binance", "BTC/USDT:USDT"),
            MarketType::Spot
        );
        assert_eq!(
            desk_derivative_product("binance", "BTC/USD:BTC"),
            MarketType::Spot
        );
        assert_eq!(
            desk_derivative_product("binance", "BTC/USD:BTC-250926"),
            MarketType::Spot,
            "a venue with no derivative row answers with the product it serves"
        );
        // COIN-M is its own venue now: perpetuals by default, dated by shape.
        assert_eq!(
            desk_derivative_product("binancecoinm", "BTC/USD:BTC"),
            MarketType::Swap,
            "binancecoinm trades COIN-M perpetuals unless the symbol is dated"
        );
        assert_eq!(
            desk_derivative_product("binancecoinm", "BTC/USD:BTC-261225"),
            MarketType::Future
        );
        assert_eq!(
            desk_derivative_product("binanceusdm", "BTC/USDT:USDT"),
            MarketType::Swap
        );
        assert_eq!(
            desk_derivative_product("krakenfutures", "BTC/USD:USD"),
            MarketType::Swap,
            "krakenfutures keeps the perpetual request type it had before"
        );
        // An adapter id outside the catalog keeps its own derivative rows.
        assert_eq!(
            desk_derivative_product("kucoinfutures", "BTC/USDT:USDT"),
            MarketType::Swap
        );
        assert_eq!(
            desk_derivative_product("kucoinfutures", "BTC/USDT:USDT-261225"),
            MarketType::Future
        );
    }

    #[test]
    fn dedicated_adapters_keep_their_family() {
        // COIN-M is a catalog id of its own, and it is live-only.
        assert_eq!(
            products_for("binancecoinm"),
            &[
                ExchangeProduct::new(MarketType::Swap, "COIN-M Perpetual", false),
                ExchangeProduct::new(MarketType::Future, "COIN-M Dated Futures", false),
            ]
        );
        assert!(advertises("binancecoinm", MarketType::Swap));
        assert!(advertises("binancecoinm", MarketType::Future));
        assert!(!advertises("binancecoinm", MarketType::Spot));
        // ...while `binance` itself is spot only.
        assert_eq!(
            products_for("binance"),
            &[ExchangeProduct::new(MarketType::Spot, "Spot", true)]
        );
        assert!(!advertises("binance", MarketType::Swap));
        assert!(!advertises("binance", MarketType::Future));
        // Catalog ids win over the adapter heuristic.
        assert_eq!(products_for("binanceusdm").len(), 2);
        assert_eq!(products_for("krakenfutures").len(), 2);
        // An adapter id outside the catalog keeps the COIN-M rows.
        assert_eq!(products_for("xyzcoinm"), products_for("binancecoinm"));
    }

    #[test]
    fn spot_is_the_only_advertised_kraken_product() {
        assert_eq!(
            products_for("kraken"),
            &[ExchangeProduct::new(MarketType::Spot, "Spot", true)]
        );
        assert_eq!(
            supported_products("kraken", ModuleKind::Positions),
            Vec::<MarketType>::new(),
            "spot has no positions"
        );
    }

    #[test]
    fn capability_matrix_gates_replay_and_positions() {
        // Binance COIN-M is live-only: replay must degrade honestly.
        assert_eq!(
            module_support("binancecoinm", MarketType::Future, ModuleKind::History),
            ModuleSupport::LiveOnly
        );
        assert_eq!(
            module_support("binancecoinm", MarketType::Swap, ModuleKind::History),
            ModuleSupport::LiveOnly
        );
        assert_eq!(
            module_support("binancecoinm", MarketType::Future, ModuleKind::Chart),
            ModuleSupport::Supported
        );
        assert_eq!(
            module_support("binanceusdm", MarketType::Swap, ModuleKind::History),
            ModuleSupport::Supported
        );
        // Spot has no positions; derivatives do.
        assert_eq!(
            module_support("binance", MarketType::Spot, ModuleKind::Positions),
            ModuleSupport::Unsupported
        );
        assert_eq!(
            module_support("bybit", MarketType::Future, ModuleKind::Positions),
            ModuleSupport::Supported
        );
        // Products the venue does not advertise are unsupported everywhere.
        for module in ModuleKind::ALL {
            assert_eq!(
                module_support("bitget", MarketType::Future, module),
                ModuleSupport::Unsupported,
                "bitget advertises no future product"
            );
            assert_eq!(
                module_support("binance", MarketType::Future, module),
                ModuleSupport::Unsupported,
                "binance is spot only, so {} cannot come from it",
                module.as_str()
            );
        }
        assert_eq!(
            supported_products("binance", ModuleKind::Chart),
            vec![MarketType::Spot]
        );
        assert_eq!(
            supported_products("binancecoinm", ModuleKind::Chart),
            vec![MarketType::Swap, MarketType::Future]
        );
    }

    #[test]
    fn margin_is_a_venue_account_mode() {
        assert_eq!(
            account_modes_for("Binance"),
            &[AccountMode::Cash, AccountMode::Margin]
        );
        assert_eq!(account_modes_for("kucoin"), &[AccountMode::Cash]);
        assert_eq!(account_modes_for("unknownvenue"), &[AccountMode::Cash]);
        // Bybit exposes margin through its unified spot account.
        assert_eq!(AccountMode::Margin.ccxt_default_type("bybit"), "spot");
        assert_eq!(AccountMode::Margin.ccxt_default_type("binance"), "margin");
        assert_eq!(AccountMode::Cash.ccxt_default_type("binance"), "spot");
    }

    #[test]
    fn pane_module_types_map_onto_module_kinds() {
        assert_eq!(ModuleKind::from_pane_type("Chart"), Some(ModuleKind::Chart));
        assert_eq!(
            ModuleKind::from_pane_type("tape"),
            Some(ModuleKind::TradeTape)
        );
        assert_eq!(
            ModuleKind::from_pane_type("tradedesk"),
            Some(ModuleKind::Execution)
        );
        assert_eq!(ModuleKind::from_pane_type("newsfeed"), None);
        assert_eq!(ModuleKind::from_pane_type(""), None);
        for module in ModuleKind::ALL {
            assert_eq!(ModuleKind::from_pane_type(module.as_str()), Some(module));
        }
    }

    /// The settings popup's module list must stay the single list: every
    /// [`ModuleKind`] plus the product-agnostic modules, each exactly once.
    #[test]
    fn pane_module_list_covers_every_module() {
        for kind in ModuleKind::ALL {
            let entry = PANE_MODULES
                .iter()
                .find(|entry| entry.kind() == Some(kind))
                .unwrap_or_else(|| panic!("{} is missing from the module list", kind.as_str()));
            assert_eq!(entry.id(), kind.as_str());
            assert_eq!(entry.label(), kind.label());
            assert!(entry.matches(kind.as_str()));
        }
        for (id, label) in [
            ("newsfeed", "Newsfeed"),
            ("feargreed", "Fear and Greed Index"),
            ("time", "Time"),
            ("agent", "AI Agent"),
        ] {
            let entry = PANE_MODULES
                .iter()
                .find(|entry| entry.id() == id)
                .unwrap_or_else(|| panic!("{id} is missing from the module list"));
            assert_eq!(entry.label(), label);
            assert!(entry.kind().is_none(), "{id} must stay product-agnostic");
        }
        assert_eq!(
            PANE_MODULES.len(),
            ModuleKind::ALL.len() + 4,
            "one entry per module kind plus the four product-agnostic modules"
        );
        for (index, entry) in PANE_MODULES.iter().enumerate() {
            assert!(
                !PANE_MODULES[..index]
                    .iter()
                    .any(|seen| seen.id() == entry.id()),
                "{} is listed twice",
                entry.id()
            );
        }
    }

    /// Every module carries the one-line description the empty-pane selector
    /// renders, so no list has to keep its own copy of the copy.
    #[test]
    fn every_module_has_a_description() {
        for module in PANE_MODULES {
            let description = module.description();
            assert!(
                !description.trim().is_empty(),
                "{} has no description",
                module.id()
            );
            assert!(
                !description.contains(concat!(".", "svg")),
                "{} describes an image instead of itself",
                module.id()
            );
            assert_eq!(description, module.description());
        }
        // The product modules take their description from the kind, so the two
        // can never drift apart.
        for kind in ModuleKind::ALL {
            assert_eq!(
                PaneModule::Kind(kind).description(),
                kind.description(),
                "{}",
                kind.as_str()
            );
        }
    }

    /// The user-facing product name comes from the contract, so two derivative
    /// families of the same venue never read the same.
    #[test]
    fn product_labels_come_from_the_contract() {
        assert_eq!(
            exchange_product_label("binance", MarketType::Spot),
            "Binance · Spot"
        );
        assert_eq!(
            exchange_product_label("binanceusdm", MarketType::Swap),
            "Binance USD-M Futures · USD-M Futures"
        );
        assert_eq!(
            exchange_product_label("binanceusdm", MarketType::Future),
            "Binance USD-M Futures · USD-M Dated Futures"
        );
        // COIN-M has its own venue, and its two families never read the same.
        assert_eq!(
            exchange_product_label("binancecoinm", MarketType::Swap),
            "Binance COIN-M Futures · COIN-M Perpetual"
        );
        assert_eq!(
            exchange_product_label("binancecoinm", MarketType::Future),
            "Binance COIN-M Futures · COIN-M Dated Futures"
        );
        // A product the venue does not advertise falls back to the generic
        // name: `binance` advertises no futures at all.
        assert_eq!(
            exchange_product_label("binance", MarketType::Future),
            "Binance · Futures",
            "no catalog row means no venue-specific product label"
        );
        // A dedicated adapter outside the catalog keeps a capitalised name.
        assert_eq!(
            exchange_product_label("krakenfutures", MarketType::Swap),
            "Kraken Futures · Perpetual"
        );
        // A venue outside the catalog is capitalised, never left as a raw id.
        assert_eq!(
            exchange_product_label("kucoin", MarketType::Spot),
            "Kucoin · Spot"
        );
        // The venue's own name is used wherever a venue is displayed.
        assert_eq!(exchange_display_name("binance"), "Binance");
        assert_eq!(
            exchange_display_name("BINANCEUSDM"),
            "Binance USD-M Futures"
        );
        assert_eq!(
            exchange_display_name("binancecoinm"),
            "Binance COIN-M Futures"
        );
    }

    /// Derivative symbols are recognisable from their shape, because the
    /// compiled catalog types every symbol `spot`.
    #[test]
    fn derivative_symbols_are_recognised_by_shape() {
        assert!(is_derivative_symbol("BTC/USDT:USDT"));
        assert!(is_derivative_symbol("BTC/USD:BTC"));
        assert!(is_derivative_symbol("BTC/USD-250926"));
        assert!(!is_derivative_symbol("BTC/USDT"));
        assert!(!is_derivative_symbol("BTC-USD"));
    }

    /// Only the modules whose data depends on the product family get a `Type`
    /// section, and every one of them is a [`ModuleKind`].
    #[test]
    fn product_selection_covers_the_market_modules() {
        let selected: Vec<&str> = ModuleKind::ALL
            .iter()
            .filter(|kind| kind.needs_product_selection())
            .map(|kind| kind.as_str())
            .collect();
        assert_eq!(
            selected,
            vec![
                "chart",
                "orderbook",
                "trades",
                "ticker",
                "watchlist",
                "execution",
                "positions",
                "history"
            ]
        );
        for kind in ModuleKind::ALL {
            if kind.needs_product_selection() {
                assert!(
                    PANE_MODULES.contains(&PaneModule::Kind(kind)),
                    "{} must be listed",
                    kind.as_str()
                );
            }
        }
    }

    #[test]
    fn pane_module_aliases_resolve_to_the_listed_entry() {
        assert!(PANE_MODULES[0].matches("CHART"));
        assert!(PANE_MODULES[3].matches("tape"));
        assert!(PANE_MODULES[5].matches("tradedesk"));
        assert!(PANE_MODULES[7].matches("market_cap"));
        assert!(!PANE_MODULES[0].matches("ticker"));
        assert!(!PANE_MODULES[10].matches("feargreed"));
        assert!(PANE_MODULES[12].matches("Time"));
        assert!(!PANE_MODULES[12].matches("newsfeed"));
        assert!(PANE_MODULES[13].matches("agent"));
        assert!(!PANE_MODULES[13].matches("chart"));
        assert!(!PANE_MODULES[0].matches("agent"));
    }

    #[test]
    fn resolve_product_prefers_an_advertised_request() {
        assert_eq!(
            resolve_product("binance", MarketType::Spot),
            MarketType::Spot
        );
        assert_eq!(
            resolve_product("binance", MarketType::Future),
            MarketType::Spot,
            "a spot-only venue serves its first advertised product"
        );
        assert_eq!(
            resolve_product("kraken", MarketType::Future),
            MarketType::Spot,
            "a spot-only venue serves its first advertised product"
        );
        assert_eq!(
            resolve_product("binancecoinm", MarketType::Spot),
            MarketType::Future,
            "dedicated adapters keep their historical fallback"
        );
        assert_eq!(
            resolve_product("kucoin", MarketType::Future),
            MarketType::Future,
            "a venue with no product contract keeps the request"
        );
        // Whatever comes back is a product the venue advertises, or a venue
        // with no contract at all.
        for entry in EXCHANGE_CATALOG {
            for requested in MarketType::ALL {
                let resolved = resolve_product(entry.id, requested);
                assert!(
                    advertises(entry.id, resolved),
                    "{}/{} resolved to unadvertised {resolved}",
                    entry.id,
                    requested.as_str()
                );
            }
        }
    }

    #[test]
    fn module_support_helpers_are_consistent() {
        assert!(ModuleSupport::Supported.is_live());
        assert!(ModuleSupport::Supported.has_history());
        assert!(ModuleSupport::LiveOnly.is_live());
        assert!(!ModuleSupport::LiveOnly.has_history());
        assert!(!ModuleSupport::Unsupported.is_usable());
    }
}
