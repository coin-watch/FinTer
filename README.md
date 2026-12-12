<div align="center">

<img src="assets/readme-icon.png" width="128" alt="FinTer application icon" />

<h1>FinTer</h1>

<p><strong>A native market terminal for people who read charts for a living.</strong></p>

<p>Live crypto markets, a real charting engine, and a workspace that remembers where you left it — built in Rust on GPUI.</p>

<p>
  <img alt="Rust 2024" src="https://img.shields.io/badge/Rust-2024-039952?style=flat-square&logo=rust&logoColor=white">
  <img alt="GPUI" src="https://img.shields.io/badge/UI-GPUI-171717?style=flat-square">
  <img alt="MIT License" src="https://img.shields.io/badge/license-MIT-039952?style=flat-square">
  <img alt="Linux, macOS, Windows" src="https://img.shields.io/badge/platform-Linux%20%7C%20macOS%20%7C%20Windows-171717?style=flat-square">
</p>

</div>

> **Early development.** APIs, storage formats, and UI behavior may change. Guest Mode is fully usable offline; cloud features are optional and require a compatible backend.

## The workspace

<div align="center">
  <img src="assets/Screenshot.png" alt="FinTer desktop workspace showing a live candlestick chart and market data panels">
  <br />
  <sub><em>Live charting, market panels, and watchlists arranged in a resizable pane grid.</em></sub>
</div>

## Why FinTer

Most market tools ask you to choose between a browser tab that eats your RAM and a terminal that eats your afternoon. FinTer is a native desktop application: it starts fast, renders smoothly, and keeps your layout, symbols, and indicators on disk.

- **Local-first by default** — Guest Mode runs without an account or a backend; layouts and settings persist locally.
- **Layouts are files** — choose a folder, organize layouts into subfolders, and manage them with a right-click explorer menu. Layout files never leave your machine.
- **Optional account sync** — sign in when you want account, profile, and settings data across machines. Layouts stay local.
- **Yours to inspect** — MIT-licensed Rust, from the chart engine to the keyring integration.

## What's inside

| **Charting** | **Market data** |
| --- | --- |
| Candlesticks and Heikin Ashi, pan, zoom, price/time axis drag, crosshair, volume, exchange-aware price formatting, timezone-aware axes, resizable indicator sub-panes, and a built-in study library. | Live OHLCV over WebSocket with history and reconnect handling, a Depth of Market order book pane, a Time & Sales trade tape pane, tickers, watchlists, market cap, Fear & Greed, and a news feed. |

| **Workspace** | **Account & updates** |
| --- | --- |
| A resizable pane grid with saved layouts, an AI Agent pane that analyses the workspace and can rearrange layouts, a filesystem-style explorer for every file in your chosen folder, and a built-in text/image viewer for non-layout files. | Optional sign-in with tokens in the OS keyring, profile/settings sync, and verified HTTPS updates with SHA-256 metadata checks. |

### Indicators

Studies route to the main chart or to their own resizable sub-pane.

| Trend | Momentum | Volatility | Volume |
| --- | --- | --- | --- |
| MA, EMA, SMA, BBI, SAR, TRIX | MACD, KDJ, RSI, WR, CCI, ROC, MTM, BIAS, PSY | BOLL, AVP | VOL, OBV, PVT |

### Order book & trade tape

The **Depth of Market** pane renders the live order book, and the **Time & Sales** pane streams executed trades. Both are standalone panes backed by the active market source's `orderbook` and `trades` channels — the venue's own stream, or a [declared feed](#custom-data-feeds) — with reconnect and staleness handling; neither depends on the chart.

### Exchanges and products

The exchange catalog is compiled in. `src/data/products.rs` holds the product
matrix per venue — `spot`, `swap` (perpetual) and `future` (dated) — and it is
the answer a running build uses: the registry offers the entries this binary
compiled, and no request fetches the list from a backend. Symbol lists are the
other half and do come from the venue: `load_markets` through ccxt, with the
built-in lists in `src/data/gateway_registry.rs` as a cold-start fallback and as
the answer when a venue cannot be reached. Two things that look like products are
not: **margin** is an account mode a spot selection can be traded under, and
**paper/live** is an execution mode. The same module also answers which pane
modules can serve a product, so a venue that publishes no COIN-M replay history
reports its COIN-M markets as live-only instead of replaying them as USD-M.

**One catalog id is one venue.** A venue advertises only the products that do not
have a dedicated catalog id of their own, so Binance is three entries: `binance`
(spot and margin only, no futures), `binanceusdm` (USD-M Futures and USD-M Dated
Futures) and `binancecoinm` (COIN-M Perpetual and COIN-M Dated Futures, both
live-only). A pane saved as `binance` + `futures` from an older build falls back
to the venue's first advertised product — spot — and the trade desk says so in a
one-line note; the layout file is never rewritten, so picking a `Type` the venue
trades fixes the pane. `binancecoinm` is part of the default build.

Each pane's settings menu shows that classification as a `Type` group next to
`Exchange` and `Symbol`, for the modules whose data depends on the product
family (chart, ticker, order book, trade tape, trade desk, positions, watchlist
and replay). The entries are generated from the same matrix and filtered by the
module capability matrix, so a product a pane cannot serve is never listed, and
the item text uses the venue's own product labels (`Spot`, `USD-M Futures`,
`COIN-M Perpetual`, `USD-M Dated Futures`) with `(live only)` where replay is unavailable
and the asset class prefixed when the catalog marks a family as non-crypto. The
class always comes from the catalog's optional `assetClass`, never from a
symbol convention.

A pane's `Type` is the product it trades, and every module follows it: the trade
desk has no product switch of its own, names what it actually trades from the
catalog (`Binance · USD-M Futures`, `Kraken · Spot`), and only ever lists or
selects symbols from that product. When the venue does not trade the pane's
product it says so instead of showing another product's market. Venues are
displayed with the catalog's name (`Binance USD-M Futures`) rather than their
adapter id (`BINANCEUSDM`).

Module-type components name modules in text: the empty-pane selector renders the
single module list (`products::PANE_MODULES`) with each module's label and
one-line description, so every module — including AI Agent — can be added from an
empty pane.

## Quick start

**Requirements:** a stable Rust toolchain with Cargo, plus the platform libraries GPUI needs.

<details>
<summary><strong>Ubuntu / Debian dependencies</strong></summary>

```sh
sudo apt-get update
sudo apt-get install -y \
  libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev libvulkan-dev \
  libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
  libssl-dev libdbus-1-dev pkg-config
```

</details>

```sh
git clone https://github.com/coin-watch/FinTer.git
cd FinTer
cargo run --release
```

Verify a checkout before sending a change:

```sh
cargo test --workspace
cargo fmt --check
cargo clippy -- -D warnings
```

## Connect a backend (optional)

FinTer runs in **Guest Mode** without a backend: it persists your layouts and settings locally and shows clear empty states when market data is unavailable. Once you sign in, the native client defaults to the hosted CoinWatch staging backend (`https://staging.coinwat.ch`) for account, profile, settings sync, credits, alerts, news and market cap. Layouts are always local files and are never uploaded.

**That backend serves no market data, by design.** Prices, candles, depth and the tape come from a venue through ccxt or from a feed you declare — never through a CoinWatch relay, and never through a proxy that meters you. The backend URL cannot become a market-data source in the settings page either: it has no such control.

**The backend is not a market-data source, and never was one after the relay was retired.** It serves the *account* side only: sign-in, cloud sync of account and settings, credits, alerts, news and market cap. Market data — candles, tickers, order books, trade tape, the symbol catalog — comes from the venue or from a [custom feed you declare](#custom-data-feeds), and no setting, URL or account ever points it at the backend. Signing out, deleting the URL or running a build with no backend at all changes nothing about the price of `BTC/USDT`.

**Market data never touches the backend.** Tickers, the trade tape, order-book depth and chart candles are subscribed straight from the venue over its WebSocket through `ccxt-pro` (`src/data/pro_stream.rs`), with no account and no API key. Nine venues ship with a socket adapter: Binance spot, Binance USDⓈ-M, Binance COIN-M, Bybit, OKX, Kraken, Kraken Futures, Bitget and Hyperliquid. Chart *history* and the symbol *catalog* stay REST (`fetch_ohlcv` paging and `load_markets`) because a socket carries only the forming candle and symbol lists were never pushed — the chart bootstrap is a REST request even when every later update arrives on the socket. Venues without a socket adapter, or a build that has none compiled, poll REST instead at the cadences in `src/data/local_feed.rs`: ticker 4 s, order book 2 s, trades 2 s, forming candle 4 s. Nothing here is authenticated and **nothing is metered**: no credits are spent, because no backend is in the path. News and market-cap panes are the exception — they are content, not market data, and still require the backend.

**One upstream per market, every pane a subscriber.** All panes on the same exchange, symbol and product share a single realtime stream (`src/data/stream_hub.rs`): one socket subscription or one REST poll per channel, one broadcast, identical frames to every pane, and one writer of the mark price. A pane that asks for a channel later joins the running stream, and a channel stops when its last pane leaves (after a short linger, so a layout rebuild does not reconnect). Candle streams are per timeframe — a 1m chart and a 5m chart are different data — and the chart's REST history page is fetched once and reused for identical requests.

Each of the four channels is supervised on its own. If a socket cannot be created, or one channel fails three times in a row, *that channel* moves to its REST poller — one warning, then data keeps flowing — while the other three keep streaming; the pane never hands the whole thing over and a channel never upgrades back to a socket. A `ChecksumError` (Binance) or `InvalidNonce` (OKX) means the cached book skipped an update: that is ccxt's "subscribe again" signal, so the channel drops its client and resubscribes without counting a failure. A channel that keeps *needing* that is not healthy either — measured on OKX `SOL/USDT`, which published one book per resubscribe every six seconds — so resubscribes are also budgeted over a channel's whole life, and past that budget the channel is polled. Two deliberate limits, both per venue and documented in `src/data/pro_stream.rs`: the book is always subscribed at the venue's own default depth and trimmed to the pane's depth locally (venues accept a fixed depth menu and `ccxt-pro` panics outside it), and the Binance family's book is polled from the start instead of subscribed, because its diff stream drops a sequence on a busy pair within seconds and a book that silently freezes is worse than one two seconds old. Ticker, tape and candles on Binance still stream.

**The market-data source is a provider, not a venue.** `ccxt` is the built-in provider and the default for every pane: one source that reaches every exchange this build compiles. A [custom feed](#custom-data-feeds) you declare is one more source, beside it. Which exchange a pane reads is the pane's `exchange` key — the venue whose catalog, product matrix and symbol spelling it uses — and that key stays set whichever source is chosen, because a feed still spells `BTC/USDT` through a venue.

**There is no app-wide source.** Every pane carries its own `source`: `ccxt` (the default when the key is absent) or `feed:<id>`. Two panes in one layout can read different sources at the same time — a chart on `ccxt` beside a tape on `feed:desk` — and neither changes the other. Pick it in a pane's settings popup, under **Source**; nothing in Settings → APIs Management selects a source for the whole terminal.

**`FINTER_MARKET_SOURCE` is gone (breaking change).** The variable and the `marketSource` settings field are retired: a record that still carries `marketSource` from an older build loads without error, is ignored, and stops being written. There is no replacement variable — the source lives in the layout file, per pane. `FINTER_MARKET_TRANSPORT` is unchanged: `rest` forces the pollers on a venue that has a socket adapter, `ws` asks for the socket and keeps REST where the build has none.

**A pane that names a feed the file no longer declares** falls back to `ccxt` and says so — a muted line above the pane and a disabled row in its Source section naming the missing feed — so a stale layout never opens an empty pane and never fails silently.

### Market data in Settings → APIs Management

`Settings → APIs Management` is the **only** connection screen — one page, one nav entry, and nothing anywhere else in the app declares a feed or a transport. The page reads top to bottom in the order the questions get asked — **Market data** (where prices come from), your **exchange API keys**, and one line for the **account backend** — because reaching a vendor needs a key and this is where keys live, so a source and its credential are set up in one place. **local ccxt is the out-of-the-box default**: a fresh install reads market data from the venues with no backend, no account and no API key.

**Market data** is one group holding one decision:

- **One status line**, one static sentence: `Prices come from ccxt by default — each pane can pick a declared feed of its own.` It explains the model rather than reporting a selection, because there is no app-wide one to report.
- **One read-only provider row, then a row per declared feed.** `ccxt` carries the `built in` badge and no actions: it is the default behind every pane and cannot be removed. Under it, one row per feed declared in `feeds.json`: the label, the `feed:<id>` value a pane stores, the `format` (`native`, `ccxt`, `polygon`, `databento`, `mapped`) and, for the two vendors that refuse an unauthenticated connection, either `key saved` or `needs a key`. A public endpoint carries no key state, because it has none to report. There is **no `Use` button and no `in use` pill** — no row is selected, because the selection belongs to each pane. `Remove` deletes the feed and its key; a pane still naming it falls back to `ccxt` and says so.
- **One tiny form.** `Add feed` opens it under the rows: provider chips first — `Polygon`, `Databento`, `Custom`. A preset answers the rest itself (endpoint, channels, format, dataset), so the only field left is `API key`, followed by one note naming the endpoint and the channels it filled in. `Custom` asks for the per-feed fields instead, behind one **Advanced** disclosure: label, URL, format chips with the format's one-line description, channel chips, a **Vendor symbol** template, a **Dataset** row on `databento`, and a **Mapping** document on `mapped`. The URL's scheme decides the transport — `ws`/`wss` is a socket, `http`/`https` is polled — and a `rest` feed reuses that one URL for every channel it ticked. Any absolute `ws`/`wss`/`http`/`https` URL is accepted, several feeds may share a host, and nothing assumes a vendor.
- **The key is saved in the store, not in `feeds.json`.** A feed's API key is an encrypted credential in the same AES-256-GCM store your exchange keys use, filed as `feed:<feed id>`; the header its vendor wants is composed when the feed connects. Every type of feed can be given a key, `Custom` included — a self-hosted endpoint may sit behind one. Adding a feed selects nothing: the row says the feed can be picked in a pane's settings, and a vendor preset saved without a key additionally says it will not serve data until one is stored.
- **What the form leaves alone:** poll cadence (`poll_ms`), per-channel URL overrides (the `rest` block), the `timeframe` map and any custom `headers`. Those are `feeds.json` keys — set them in the file (see [the field table](#custom-data-feeds)).
- **Then your exchange API keys**, the group that was already on this page and has not moved: the `Add key` form and the vault card, same encryption, same file. Feed keys share that store but not that list: a vendor key is not a tradable exchange account, so it is shown on its feed row instead.
- **The account backend is the last line of the page**, not a market source: the API origin (`serverUrl`) with `Edit URL`, `Forget` when an origin is stored, and `Save`/`Cancel` while it is being edited, described in one muted line as sign-in, credits, alerts, news — no market data. It has no "use for market data" choice to make and no effect on a pane.

The transport still has a precedence — **environment variable → settings file → built-in default** (`ws`) — and it is applied **at startup, before the first pane is built**, so a stored `marketTransport` is in force when the first bridge opens without opening Settings. It is stored in the shared settings record as `marketTransport` (`ws` | `rest`); there is no source field beside it any more. The source has no precedence to resolve: it is the pane's `source`, read from the layout, defaulting to `ccxt`. Feeds themselves stay in `feeds.json`, which FinTer edits atomically and never rewrites beyond the entries it owns. The transport has no control on the page: a feed names its own transport with its URL, the venue prefers a socket, and `marketTransport` or `FINTER_MARKET_TRANSPORT` is the only way to ask for the REST pollers.

Point it at a different backend in **Settings → APIs Management** (the last line of the page, `Edit URL`), or set the environment variable before launch:

```sh
FINTER_API_URL="http://localhost:5173" cargo run
```

A locally configured endpoint is preserved across restarts and is not cleared by a null `serverUrl` in the shared server-side settings record. Legacy builds that saved `https://coinwat.ch` (the marketing site) as the API origin are migrated automatically to the hosted API origin, so sign-in behaves the same on Linux, macOS, and Windows.

| Variable | Purpose |
| --- | --- |
| `FINTER_API_URL` | Backend API origin for account features and defaults. Unset means guest mode; a signed-in session with no explicit origin falls back to the hosted staging origin. |
| `FINTER_REST_URL` | Origin used instead of `FINTER_API_URL` for the backend's REST content calls — credits, market cap and news. It is never read for market data, and there is no market-data gateway URL to set. |
| ~~`FINTER_MARKET_SOURCE`~~ | **Removed.** There is no app-wide market-data source: `ccxt` is every pane's default and a pane may name a declared feed in its own `source` key. Setting this variable now does nothing. |
| `FINTER_MARKET_TRANSPORT` | `ws` (default where the venue has a socket adapter) or `rest`, which polls the venue instead of subscribing. Overrides the stored `marketTransport`; the settings page has no control that sets one. |
| `FINTER_FEEDS_FILE` | Path to the custom-feed declaration file. Defaults to `<config>/finter/feeds.json`. |
| `FINTER_CREDENTIALS_FILE` | Path to the encrypted credential file. Defaults to `<config>/finter/api_providers.json`. Exchange keys and feed keys live in that one file, so this keeps a checkout's credentials apart from the installed app's; the tests use it too. |
| `FINTER_LOCAL_TICKER_MS` | Venue ticker poll interval in ms (default 4000, clamped to 250–300000). Ignored by a declared feed, which has its own cadence. |
| `FINTER_LOCAL_ORDERBOOK_MS` | Venue order-book poll interval in ms (default 2000). Feed pollers are not affected. |
| `FINTER_LOCAL_TRADES_MS` | Venue trade-tape poll interval in ms (default 2000). Feed pollers are not affected. |
| `FINTER_LOCAL_KLINE_MS` | Venue forming-candle poll interval in ms (default 4000). Feed pollers are not affected. |
| `FINTER_OAUTH_URL` | Browser origin used for Google/Discord sign-in. Defaults to the API origin when that is public HTTPS, and otherwise to the hosted staging origin; refuses loopback/non-HTTPS origins. Set it explicitly for local web sign-in. |
| `FINTER_NEWS_API_URL` | News origin. It is an origin, not a full URL: `/api/newsfeed/articles?limit=50` is appended (`/api/articles?limit=50` on the newsfeed host). |
| `FINTER_NEWS_WS_URL` | News WebSocket stream; defaults to `wss://<api-origin>/ws`. |
| `FINTER_CAP_URL` | Market-cap snapshot URL; defaults to `<api-origin>/api/market-caps?limit=50`. |
| `FINTER_CAP_WS_URL` | Market-cap WebSocket; defaults to `wss://<api-origin>/ws/market-caps`. |
| `FINTER_AI_BASE_URL` | OpenAI-compatible base URL for the AI Agent pane, used when the Agent's saved provider config (`<config>/finter/agent_config.json`) sets none; the built-in default is `https://api.openai.com/v1`. |
| `FINTER_AI_API_KEY` | The Agent's credential, used when that saved config holds none. Keeping it in the environment avoids writing a key to disk. |
| `FINTER_AI_MODEL` | Model the Agent asks for, used when the saved config names none; the built-in default is `gpt-4o-mini`. |
| `FINTER_VERSION_URL` | HTTPS update metadata; unset disables update checks. CI sets it per channel, and users can switch channels in Settings → Updates. |
| `FINTER_BUILD_ID` | Build identifier used to detect same-version channel updates. Read at compile time (`option_env!`), so it is baked into the binary and cannot be set at run time. |
| `FINTER_CHART_V2` | Set (any value) to render the experimental scene-based chart engine. Unset by default; the legacy renderer keeps drawings, alerts, positions, orders, and indicators. |
| `RUST_LOG` | Log filter, default `finter=info`. The decoders drop a payload that does not decode and log the reason at debug, so `RUST_LOG=finter=debug` is how an operator sees why a pane is empty. |

## Custom data feeds

FinTer can take market data from **any** endpoint: one that emits FinTer's own frames, or a Polygon, Databento or ccxt-compatible endpoint that emits its vendor's payloads. A normalization layer (`src/data/normalize/`) turns every payload into the four canonical shapes the panes consume, so a feed is a source behind the same seam as the venue (`src/data/bridge.rs` → `src/data/feed_stream.rs`) and the chart, ticker, tape, order book and watchlist never learn which vendor answered.

A feed is a transport, not a market list: the symbol catalog still comes from the venue's `load_markets`, with the built-in fallback lists only when a venue cannot be reached. Nothing is metered and no backend request is made while a feed serves the panes. Nothing outside `src/data/normalize/` reads a vendor's field names: the transports own reconnection, sequencing and snapshot-versus-delta, and the decoders own units, validation and symbol/timeframe translation.

Declare feeds in `feeds.json` — `~/.config/finter/feeds.json`, or the path in `FINTER_FEEDS_FILE`:

```json
{
  "default": "my-feed",
  "feeds": [
    {
      "id": "my-feed",
      "label": "My Aggregator",
      "kind": "ws",
      "url": "wss://feed.example/stream",
      "channels": ["ticker", "trades", "orderbook", "ohlcv"],
      "headers": { "Authorization": "Bearer ..." },
      "poll_ms": 2000,
      "rest": {
        "ticker": "https://feed.example/ticker?ex={exchange}&sym={symbol}",
        "ohlcv": "https://feed.example/candles?ex={exchange}&sym={symbol}&tf={timeframe}&n={limit}"
      }
    }
  ]
}
```

That `headers` line is a token of your own — a `Bearer` in front of a proxy. A vendor **API key** is not declared there any more: save it for the feed in `Settings → APIs Management`, which keeps it in the encrypted credential store and adds the header the format wants (see [the field table](#custom-data-feeds)).

| Field | Meaning |
| --- | --- |
| `id` | Slug (`a–z`, `0–9`, `-`), unique, non-empty. A pane selects it with `source: "feed:<id>"`. |
| `label` | Optional display name; defaults to the id. |
| `kind` | `ws` (a socket) or `rest` (polled HTTP). |
| `url` | On a `ws` feed: the socket FinTer connects to, for every channel. On a `rest` feed: not requested at all — every channel is read from its `rest.<channel>` template, and the add form writes this URL as the template for each channel it ticked, so a `rest` feed needs no `rest` block in the file. The scheme must match the kind (`ws`/`wss`, `http`/`https`); anything else is refused. |
| `channels` | Non-empty subset of `ticker`, `trades`, `orderbook`, `ohlcv`. Unknown names are logged and dropped. A pane only subscribes to the channels it needs. |
| `headers` | Optional request/handshake headers. **Values are secrets**: they are never logged and never appear in `Debug` output. A vendor API key does not belong here any more — save it in the app and FinTer adds the header the feed's format wants. A header declared here still wins: a non-empty `apikey` or `Authorization` means the stored key is not consulted at all. |
| `poll_ms` | Optional cadence for every channel, clamped to 250–300000 ms. Unset keeps the per-channel defaults (ticker 4 s, trades 2 s, order book 2 s, forming candle 4 s). |
| `rest` | Per-channel HTTP endpoints (`ticker`, `trades`, `orderbook`, `ohlcv`). **Required on a `kind: "rest"` feed** — with no template the entry is skipped as *feed `<id>` is a `rest` feed with no `rest` templates*, because a `rest` feed is only ever polled through these. Optional on a `ws` feed, where the socket carries the channels and only `rest.ohlcv` is read, for chart history; a `rest` block that is present but yields no usable `http(s)` template is still refused. Templates may interpolate `{exchange}`, `{symbol}`, `{timeframe}`, `{limit}` and `{apikey}` (URL-encoded); `{symbol}` here is the pane's own pair, not the vendor symbol. |
| `format` | Payload dialect: `native` (default), `ccxt`, `polygon`, `databento` or `mapped`. An unknown value skips that entry with the reason in the log — a typo never silently becomes `native`. |
| `symbol` | The vendor's spelling of the pair, e.g. `{exchange}-{symbol}`. Only `{symbol}` (the pane's pair) and `{exchange}` are substituted; it does not rewrite `rest.*` templates, which interpolate the pane's pair themselves. Unset keeps the pane's pair, except on `polygon`, which implies its own crypto ticker — `X:BTC-USD`, with the slash rewritten to a dash. |
| `timeframe` | Optional map from FinTer's timeframe to the vendor's (`{"1m":"1min","1h":"1hour"}`). Unset passes it through unchanged. Set it in `feeds.json`: the form has no field for it and never writes one. |
| `mapping` | Decoder paths for `format:"mapped"` only: `envelope`, `rows`, `open`/`high`/`low`/`close`/`volume`, `timestamp`, `price`/`amount`/`side`/`trade_id`, `bids`/`asks`, `level_price`/`level_quantity`. Dot paths, array indexes allowed (`"data.1.bids"`). Ignored with a warning on any other format; the form writes one only on a `mapped` feed (it is the **Mapping** field behind **Advanced**). |
| `dataset` | Optional vendor dataset a subscribe frame must name (Databento's `GLBX.MDP3`) — it is written into the live subscribe frame, and only a `databento` feed reads one. The form offers a **Dataset** field on that format alone and leaves the key out when the field is empty; on any other format it writes none. |
| `venue` | Optional venue this feed serves, e.g. `binance` or a vendor venue such as `databento-glbx`. **Absent** keeps the older behaviour: the pane's `exchange` stays the market's identity and the feed is only a transport. **Declared** and it becomes the identity — the pane header, `{exchange}` in `symbol`/`rest` templates, the popup's Exchange row (checked and disabled) and product inference all read it. Must be a venue id (`[a-z0-9._-]`, starting and ending alphanumeric); anything else is refused with the reason. |
| `product` | Optional product family the feed carries, from the catalog's own vocabulary: `spot`, `swap` or `future`. **Absent** keeps the venue's matrix. **Declared** and the popup offers that family alone (checked and disabled), the pane's saved family is reconciled to it, and product inference for a pane with no saved `market_type` uses it. An unknown value is refused and names the three it accepts. |
| `symbols` | Optional list of the instruments the feed can serve, as written (`["ES/USD", "NQ/USD"]`). **Absent** keeps the venue's catalog. **Declared** and the popup offers exactly these, in this order; a pane whose symbol is not among them renders an honest empty state naming the feed instead of showing another instrument's data. A symbol written twice (case-insensitively) or an empty entry is refused. The `symbol` template still decides the vendor spelling. |
| `asset_class` | Optional asset class of that family for a non-crypto vendor: `crypto` (default), `equity`, `commodity`, `fx`, `index`. It only changes the popup's `Type` label (`Equity · Spot`), never the data. File-only: the add form has no control for it. |
| `apikey` (header) | The hand-edited slot for a key, still honoured: a header named `apikey` authenticates in-band vendors (Polygon's `auth` frame), expands `{apikey}` in templates, and is never logged or printed. A key saved in the app never appears here — it is an encrypted credential (`feed:<id>`), and the header is composed at connect time. |

The add form writes a new entry: an `id` from the label (suffixed if taken), then label, kind, url, channels, and whichever of `format`, `symbol`, `dataset`, `venue`, `product` and `symbols` it asked for (plus `mapping` on a `mapped` feed). The three universe fields are on the **Custom** preset's Advanced disclosure; a vendor preset writes none of them. It never writes `headers`, `poll_ms`, `rest`, `timeframe` or `asset_class` — those keys are yours to set in the file — and it never writes a key. A file edited by hand stays readable to the app, and the app keeps every key it does not own. If you insist on a header in the file, declare it (or `apikey`) as in the field list above; a non-empty `apikey` or `Authorization` declared there wins over the key stored in the app.

A feed that already exists is not editable in the app — its row offers `Remove` — so change its entry here (or remove it and add it again). The file is read at startup and after the app itself adds or removes a feed; nothing watches it, so restart FinTer to pick up a hand edit.

A missing or unparseable file yields no feeds and logs once; a bad entry is logged (with the reason) and skipped, never fatal. A pane whose `source` names an id the file no longer declares resolves to `ccxt` with a visible reason — a muted line above the pane and a disabled row in its Source section naming the missing feed — so a stale `feed:<id>` never leaves a pane empty and never fails silently. The file's `default` is only used by tools that ask for it; a pane always names a concrete `feed:<id>`.

### Choosing a source per pane

Every market pane carries its own source, set from the pane's settings popup (⚙ in the pane title bar) — this is the **only** place a source is chosen, and it is per pane. The `Source` section lists the one provider, `ccxt`, then one row per feed declared in `feeds.json`; picking one writes the pane's `source` key:

| `source` | Meaning |
| --- | --- |
| `ccxt` (default) | The built-in provider: the pane's `exchange` through ccxt — WebSocket where this build has a socket adapter for the venue, REST polling otherwise. |
| `feed:<feed_id>` | A declared feed. `exchange`, `symbol` and `market_type` are kept: a feed is a transport, so it still spells the pair through the venue (`vendor_symbol`), and the product family still classifies the pane. |

A layout with no `source` key reads as `ccxt` and behaves exactly as it did — an upgrade changes nothing. A layout written by the build that spelled the source `venue:<adapter_id>` is read as `ccxt` too (the venue is already in `exchange`) and is rewritten as `ccxt` on the next write. `source` is part of the market context a preset inherits, so an Agent-built layout on a feed stays on that feed.

The `Exchange` section is offered for **every** market module whatever the source is: a feed is a transport, and the venue is still what spells the pair, supplies the catalog and classifies the product. `positions` has no `Source` section because it reads the position store and owns no bridge.

**A feed can publish its own universe, and then it decides every field.** With `venue`, `product`, `symbols` and/or `timeframe` declared in `feeds.json`, the popup's `Exchange`, `Type`, `Symbol` and `Timeframe` sections show the feed's values instead of the venue's — checked and disabled, with a `Fixed by feed …` line, because a source decision must look like one rather than like a one-item menu. Changing a pane's source **reconciles** the config at the same time (`src/data/pane_config.rs`): a value the new source can serve is left alone, and only one it cannot is replaced — the feed's venue, then its product, then its first symbol, and its first `timeframe` key. Each replacement is reported on the `Source` row before the click (`Desk · sets venue → databento-glbx, symbol → ES/USD`) and applied by the same pure function the Agent path calls, so nothing is rewritten silently. A pane whose symbol is outside its feed's list renders an empty state naming the feed; it never shows another instrument's data. Keys you do not declare keep the old behaviour exactly: the pane's `exchange`, the venue's product matrix and its symbol catalog.

The popup offers only what a source can actually serve. A module declares the channels it needs — chart `ohlcv`, ticker and trade desk `ticker`, order book `orderbook`, trades `trades`; the watchlist and positions own no bridge — and a *declared feed* that does not declare them is shown **disabled**, labelled with the channels it does declare (`Desk feed · declares ticker, trades`). A pane already pointed at such a feed renders the same sentence instead of an empty spinner. `ccxt` is never gated by channel: a per-venue gap is the venue's own business, and the pane's own empty state covers it. A feed that declares a `timeframe` map offers those intervals; `ccxt` offers the same list as the chart toolbar.

The Agent's `ui` actions accept the same `source` value and validate it the same way: an undeclared feed id is refused with a receipt naming it rather than written into the layout.

### Feed formats

`format` says what the endpoint emits. Every format is decoded into the same canonical shapes, so every pane reads the same types whoever answered.

| Format | Payloads it reads |
| --- | --- |
| `native` (default) | FinTer's own envelope and bodies — the [frame contract](#frame-contract) below. Every `feeds.json` written before formats existed keeps this behaviour. |
| `ccxt` | ccxt unified JSON: OHLCV rows `[[ts,o,h,l,c,v], ...]`, `{bids:[[price,size]], asks:[...]}`, ticker and trade objects. |
| `polygon` | Polygon.io: REST aggregates and snapshots, and `XT` (crypto trade), `T` (trade), `A`/`AM` (aggregate) and `Q` (quote) socket messages. |
| `databento` | DBN-JSON records: `ohlcv-1m` (and any other `ohlcv-*` bar), `trades` (`side` `A`/`B`/`N`), `mbp-10` (ten book levels). |
| `mapped` | Anything else, described by the `mapping` document — a new vendor is an edit to `feeds.json`, not a build. |

The contract every format is held to, because the panes are:

- **timestamps are epoch milliseconds.** Nanoseconds, microseconds, seconds and ISO-8601 are accepted where a vendor sends them and converted once, at the edge.
- **prices and sizes are `f64`**, parsed from JSON numbers *or* numeric strings (Databento's `pretty_px`, any vendor that quotes in strings). A price must be finite and positive, a size finite and non-negative, and a trade with size `0` is not a print and never reaches the tape.
- **sides** are `buy` / `sell` / `unknown`. A `native` frame spells the word — a bare letter there is not a `side`, and that tick is dropped. Single letters are format-specific in the vendor decoders: `databento` reads `A` as buy and `B` as sell (its `side` is the book side the aggressor took), while `ccxt`, `polygon` and `mapped` read `B` as buy and `A`/`S` as sell. A `mapped` feed should emit `buy`/`sell` rather than a letter it would have to guess about.
- **a book is best-first on both sides**, capped at 1000 levels per side; a level with quantity `0` deletes the level in a delta. Depth is the one thing that differs by format, because it is what the vendor sends: Polygon `Q` quotes give a single level per side, Databento `mbp-10` gives ten, and `native`, `ccxt` and `mapped` carry as many levels as the endpoint does, up to the same 1000. Per frame, 500 tick items and 5000 candles are accepted; the rest is dropped.
- **a malformed item is dropped, never defaulted**: one bad record cannot move a price, and a frame above 1 MiB is refused.
- **a vendor's control frame is silence, not an error**: a Polygon `status`, an `LULD`/`NOI` message or a subscription ack carries no data and is not reported as a failure, while a data frame that decodes to nothing is logged as a feed problem.
- **subscription frames come from the format**: a `native` feed receives `hello` and `{"op":"sub",...}`, a `polygon` feed its `{"action":"auth"}` then `{"action":"subscribe"}`, a `databento` feed its `subscribe` with the `dataset`, and a `ccxt`/`mapped` feed nothing it did not ask for.

Polygon crypto over the socket — the key you saved in the app travels as the `apikey` header, authenticates the socket and expands `{apikey}` into REST templates. The example leaves `symbol` out on purpose: the `polygon` format already implies its own crypto ticker, `X:BTC-USD`, and writing `X:{symbol}` here would produce `X:BTC/USDT`, which no Polygon endpoint knows:

```json
{
  "default": "polygon",
  "feeds": [
    {
      "id": "polygon",
      "label": "Polygon crypto",
      "kind": "ws",
      "format": "polygon",
      "url": "wss://socket.polygon.io/crypto",
      "channels": ["ticker", "trades", "orderbook", "ohlcv"]
    }
  ]
}
```

A key for a feed the app created with the `Polygon` preset is kept in the credential store and arrives as the `apikey` header: `feed_keys::headers_for` turns it into the header this format wants, so no `headers` entry is needed and the key never reaches `feeds.json`. A feed declared here by hand has no row action that attaches a key — add the feed through the preset, or declare the `apikey` header yourself.

Databento live records — the `dataset` names what the subscribe frame asks for, and a key saved for the feed rides the handshake as `Authorization: Basic <base64 of the key>`. `symbol` is a substitute-and-send template only: whatever it expands to is sent as the dataset's raw symbol, so the pane's pair has to be spelled the way that dataset spells it.

```json
{
  "default": "dbn",
  "feeds": [
    {
      "id": "dbn",
      "kind": "ws",
      "format": "databento",
      "url": "wss://live.databento.com",
      "dataset": "GLBX.MDP3",
      "symbol": "{symbol}",
      "channels": ["ohlcv", "trades", "orderbook"]
    }
  ]
}
```

A ccxt-compatible endpoint, and a vendor nobody has written a decoder for. Both are `rest` feeds, so both carry a `rest` block — without one the entry is refused:

```json
{
  "default": "ccxt-proxy",
  "feeds": [
    {
      "id": "ccxt-proxy",
      "kind": "rest",
      "format": "ccxt",
      "url": "https://proxy.example",
      "channels": ["ohlcv", "orderbook"],
      "poll_ms": 2000,
      "rest": {
        "ohlcv": "https://proxy.example/ohlcv?symbol={symbol}&tf={timeframe}&n={limit}",
        "orderbook": "https://proxy.example/book?symbol={symbol}&n={limit}"
      }
    },
    {
      "id": "venue-x",
      "kind": "rest",
      "format": "mapped",
      "url": "https://venue-x.example",
      "channels": ["orderbook"],
      "rest": {
        "orderbook": "https://venue-x.example/depth?pair={symbol}"
      },
      "mapping": {
        "envelope": "result",
        "bids": "buy",
        "asks": "sell",
        "level_price": "p",
        "level_quantity": "q"
      }
    }
  ]
}
```

Four vendor details that are easy to get wrong, and are handled for you:

- Polygon sends **batches**: every socket message is a JSON array of events (`[{"ev":"XT",...}]`), including its control frames, so the decoder unwraps the batch and treats a status event as silence.
- Polygon's **crypto channels carry an `X` prefix** (`XT` trades, `XQ` quotes, `XA` aggregates) while equities use `T`/`Q`/`A`. The namespace follows the vendor symbol: a feed without a `symbol` template gets `X:BTC-USD`, and a template that spells a stock (`AAPL`) gets the bare classes.
- A Databento **`side`** letter names the book side the aggression consumed, so `A` is a buyer lifting an ask (a buy) and `B` a seller hitting a bid — the opposite of the generic letters, which is why each decoder owns its own mapping. A cancelled trade (`action:"C"`) is never printed to the tape, and a `ticker` channel reads the `trades` schema, because Databento publishes no ticker.
- DBN-JSON prices are **scaled integers** unless `pretty_px` is requested. FinTer reads the price fields it is given, so ask the vendor for pretty prices (or send real prices) — a scaled integer is finite and positive and cannot be told apart from a price.

Two limits worth knowing. Chart *history* always comes from `rest.ohlcv`, whatever the transport — a socket carries only the forming candle — so a socket-only feed opens an empty chart with *"feed &lt;id&gt; has no ohlcv history endpoint — configure rest.ohlcv or use FINTER_MARKET_SOURCE=local"* and nothing else. Give a feed that should open a chart a `rest.ohlcv` template. On Polygon that means naming the window yourself: its REST range endpoint wants absolute `from`/`to` dates that the template variables do not carry. The other limit is the mapping: a `mapped` feed is only as good as its paths, and an empty mapping is refused by the registry rather than silently decoded into an empty pane.

### Transport

A `native` `ws` feed receives a handshake and then one subscription per channel the pane needs (any other format sends its own frames — see [Feed formats](#feed-formats)):

```json
{"op":"hello","client":"finter","version":"0.2.0"}
{"op":"sub","channel":"orderbook","exchange":"binance","symbol":"BTC/USDT","timeframe":"1m","limit":20}
```

It may answer `{"op":"hello"}`, `{"op":"ack"}` and `{"op":"pong"}`, or `{"op":"error","message":"..."}`. If a sequenced stream skips a number, FinTer drops deltas until the next snapshot and asks for `{"op":"resync","channel":"orderbook"}`. A socket that never answers is reported as a warning after 30 s, and reconnects use the same bounded backoff as the local pollers.

A `rest` feed polls one `rest.<channel>` template per channel on its cadence, and never requests `url`. The response may be the envelope below or the bare body for that channel.

### Frame contract

Envelope — `type` is accepted for `op`, and `snapshot`/`delta` for `data`:

```json
{"op":"data","channel":"ticker|trades|orderbook|kline","data":<body or [bodies]>}
```

A body is one of the shapes the panes already consume:

```json
// ticker / trades — UnifiedTick
{"exchange":"binance","symbol":"BTC/USDT","price":47000.5,"amount":0.12,"side":"buy",
 "timestamp_ms":1796739000000,"trade_id":"12345","change_24h_percent":1.2,
 "quote_volume_24h":500000.0,"open_24h":46500.0,"high_24h":47200.0,"low_24h":46100.0}

// orderbook — OrderBook
{"exchange":"binance","symbol":"BTC/USDT",
 "bids":[{"price":47000.0,"quantity":1.5}],"asks":[{"price":47001.0,"quantity":2.0}],
 "timestamp_ms":1796739000000,"nonce":42}

// ohlcv / kline — OhlcvCandle: one object, or an array of them; timestamp in ms or ISO-8601
{"timestamp":1796739000000,"open":46900.0,"high":47100.0,"low":46850.0,"close":47000.5,"volume":12.5}
```

On a tick only `price` and `amount` are required. A body that omits `exchange`/`symbol` is labelled from the pane's own subscription instead of being dropped, a missing `side` becomes `unknown`, and a missing `timestamp_ms` becomes the arrival time. `side` is `buy|sell|unknown` — spelled out, not a letter — the 24 h fields and `trade_id` are optional, and a body for another pair on a multiplexed feed is ignored. Candle `data` is one candle object or an array of them; bare `[ts,o,h,l,c,v]` rows are the `ccxt` format, not this one.

- `snapshot` (or the default for an unqualified body) **replaces** state, `delta` **merges** it: order-book levels upsert by price and a quantity of `0` deletes the level.
- Trades are de-duplicated by `trade_id`, so re-reading an overlapping window never reprints a fill.
- Numbers are untrusted: non-finite or non-positive prices, negative quantities and unparseable candles are dropped, books are capped at 1000 levels per side, and a frame above 1 MiB is refused.

### Minimal working example

Any socket that emits the three shapes will drive every pane. With Python's `websockets` package:

```python
# python3 feed.py  (pip install websockets)  ->  pick feed:demo in a pane's Source section
import asyncio, json, time, websockets

async def feed(ws):
    # Drain the handshake and the subscriptions, then push every shape once a second.
    await ws.recv()
    trade = 0
    while True:
        now = int(time.time() * 1000)
        trade += 1
        await ws.send(json.dumps({"op": "data", "channel": "ticker", "data": {
            "price": 47000.5, "amount": 0.0, "side": "unknown",
            "change_24h_percent": 1.2, "quote_volume_24h": 500000.0,
            "open_24h": 46500.0, "high_24h": 47200.0, "low_24h": 46100.0}}))
        await ws.send(json.dumps({"op": "data", "channel": "trades", "data": [
            {"price": 47000.5, "amount": 0.12, "side": "buy",
             "timestamp_ms": now, "trade_id": str(trade)}]}))
        await ws.send(json.dumps({"op": "snapshot", "channel": "orderbook", "data": {
            "bids": [{"price": 47000.0, "quantity": 1.5}],
            "asks": [{"price": 47001.0, "quantity": 2.0}]}}))
        await ws.send(json.dumps({"op": "data", "channel": "ohlcv", "data": {
            "timestamp": now - now % 60000, "open": 46900.0, "high": 47100.0,
            "low": 46850.0, "close": 47000.5, "volume": 12.5}}))
        await asyncio.sleep(1)

async def main():
    async with websockets.serve(feed, "127.0.0.1", 8765):
        await asyncio.Future()

asyncio.run(main())
```

```json
{"default":"demo","feeds":[{"id":"demo","kind":"ws","url":"ws://127.0.0.1:8765",
  "channels":["ticker","trades","orderbook","ohlcv"]}]}
```

Then declare the feed above in `feeds.json`, start FinTer, and pick `feed:demo` in a pane's
settings popup (**Source**). The pane keeps its `exchange` — the feed only carries the
transport.

That feed streams, but it has no history: the chart starts with the note that `demo` has no `ohlcv` history endpoint and fills only the live candle. Add a `rest.ohlcv` template when you want a populated chart.

A `rest` feed needs nothing but an HTTP server: answer `GET /ticker` with the tick body (or the envelope), declare `"kind": "rest"`, and point `rest.ticker` at it — the `url` alone does not poll anything.

### Security notes

- **A saved key is a secret; a declared header is too.** A feed's API key is not written to `feeds.json`: it is an encrypted credential (`feed:<id>`) in the same store as your exchange keys, and the header it travels in is composed when the feed connects. Header values you declare yourself are secrets as well — not logged, not shown in `Debug`, and not sent anywhere except the feed they are declared for. Prefer a token file or a short-lived credential over a long-lived one.
- **A feed is trusted input, untrusted data.** Anything on the socket or the endpoint is validated and clamped before it reaches a pane: finite positive prices, non-negative sizes, capped books, capped frame sizes, and unknown channels dropped. A malicious feed can therefore mislead you about prices but cannot crash the terminal, allocate without bound, or write anything to disk.
- **Feeds are not proxied.** FinTer connects straight to the URL you declare; nothing about the feed is uploaded, and no feed is contacted unless it is the selected source.
- Layouts, sessions and API keys are unaffected: a feed only produces market data.

<details>
<summary><strong>Authentication, storage &amp; data separation</strong></summary>

**Transport.** FinTer communicates over TLS (HTTPS/WSS) or local loopback (`http://localhost:*`) only.

**Credentials.** JWTs are stored in the operating system's credential vault through `keyring-rs` — Windows Credential Manager, macOS Keychain, or Linux Secret Service. Plaintext passwords are never persisted to disk.

**Exchange API keys.** API keys, secrets, and passphrases are encrypted with AES-256-GCM before being written to `~/.config/finter/api_providers.json` (mode `0600`). The 256-bit key is generated on first use, stored in the OS keyring under `finter/api-credentials-key`, and only held in process memory while FinTer is running. Legacy plaintext credential files are encrypted in place on first load.

**Feed API keys** use that same store, that same file and that same key: a declared feed's vendor key is filed as an `ExchangeCredential` under the exchange name `feed:<feed id>`, with the feed's label and nothing else. Nothing about the encryption, the mode or the atomic write is different, so a feed key cannot drift into a second, weaker store. Point the file elsewhere with `FINTER_CREDENTIALS_FILE`.

**Layouts are local files. Settings can still sync per account.**

| | Local / guest | Cloud account |
| --- | --- | --- |
| Layouts | Any folder you choose; default `<config>/finter/dashboards/` | Same local folder; layouts are never uploaded |
| Layout workspace state | `<config>/finter/workspace.json` | `<config>/finter/workspace.json` |
| Settings | `~/.config/finter/guest_settings.json` | Cached in `~/.config/finter/cloud_settings.json` and synced with the backend |
| Session credentials | — | OS keyring (`finter/session`) |
| Exchange API keys | AES-256-GCM in `api_providers.json`; key in OS keyring (`finter/api-credentials-key`) | AES-256-GCM in `api_providers.json`; key in OS keyring (`finter/api-credentials-key`) |
| Feed API keys (`feed:<id>`) | Same file and same key, filed under the feed's id | Same file and same key; never synced |

Use **Layouts → right-click → Open Folder…** to choose the workspace root. Every file and subfolder in that folder is shown. Layouts are `<name>.finter.json` files and open as trading layouts; other text files open in the built-in editor as tabs alongside layouts (`Ctrl/Cmd+S` saves), images are previewed, and binary files show their size. Use **New File** to create any file name or extension, or **New Layout** for a `.finter.json` trading layout. Right-click a file or folder for open, rename, duplicate, move, reveal, copy-path, and delete actions. Logging out does not move or delete local files.

Tab preferences (which layouts open on startup) are local-only and stored in `~/.config/finter/guest_tab_settings.json` and `~/.config/finter/cloud_tab_settings.json`; they are never synced.

</details>

## Privacy & security

FinTer does not ship API keys, application credentials, user data, session tokens, database dumps, compiled artifacts, or vendored dependency build directories. Authentication tokens are obtained at runtime and stored through the OS keyring where available. When a keyring is unavailable, the fallback session file lives in the per-user configuration directory and is restricted to the current user on Unix systems.

Exchange API credentials are never stored in plaintext, and a feed's key is an exchange credential: both are encrypted with AES-256-GCM and written to `~/.config/finter/api_providers.json` (or the path in `FINTER_CREDENTIALS_FILE`) with owner-only permissions, while the 256-bit encryption key stays in the OS keyring. If the OS keyring is unavailable, FinTer cannot encrypt new credentials or decrypt existing ones, and it reports the failure instead of silently downgrading to an unprotected key file.

Release builds are signed for each platform so operating-system security gates do not block them: macOS builds are signed with a Developer ID, hardened at runtime, notarized, and stapled; Windows builds are Authenticode-signed and timestamped; Linux AppImages ship AppStream metadata and an optional GPG signature. See [Platform security and release signing](docs/PLATFORM-SECURITY.md) for the required secrets, verification commands, and the release signing policy.

Do not commit `.env` files, credentials, private keys, local session files, or generated build output. See [`.gitignore`](.gitignore).

## Project layout

| Path | Contents |
| --- | --- |
| `src/` | Application, chart, UI, networking, authentication, and persistence code. |
| `assets/` | Application icons, fonts, and UI assets. Only the font faces listed in `src/assets.rs` are embedded in the binary. |
| `gpui-component-patched/` | Patched GPUI component dependency used by the application. |
| `tests/updater/` | Isolated updater verification tests. |
| `scripts/` | Release and publishing helpers. |
| `docs/` | Product and engineering documentation. |

## Release builds

Release automation lives in [`.github/workflows`](.github/workflows). It builds platform binaries, signs them for the target platform, and produces SHA-256 checksums. Publishing update artifacts requires repository-hosted deployment secrets; those values belong in GitHub Actions secrets and must never be committed.

Missing macOS or Windows signing secrets produce a warning and an unsigned build, so forks and staging environments are not blocked. Set the `REQUIRE_SIGNING` repository variable to `true` to make missing credentials a hard failure once production secrets are configured. See [Platform security and release signing](docs/PLATFORM-SECURITY.md) for the full secret list and verification commands.

Before publishing, review the workflow endpoints, artifact names, update metadata URL, and repository permissions for your deployment environment. Update downloads require explicit user action, are size-bounded, and are re-verified against SHA-256 metadata before installation. SHA-256 detects corruption but does not authenticate publishers — treat the configured HTTPS update host as trusted code distribution infrastructure.

## License

FinTer is released under the [MIT License](LICENSE).

<div align="center">
<sub>Built with Rust and GPUI · <a href="https://github.com/coin-watch/FinTer">github.com/coin-watch/FinTer</a></sub>
</div>
