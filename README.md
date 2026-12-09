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

The **Depth of Market** pane renders the live order book, and the **Time & Sales** pane streams executed trades. Both are standalone panes backed by the gateway's `orderbook` and `trades` subscriptions, with reconnect and staleness handling; neither depends on the chart.

### Exchanges and products

The exchange catalog comes from the backend's `/api/v1/exchanges`, which
advertises a product matrix per venue: `spot`, `swap` (perpetual) and `future`
(dated). FinTer mirrors that matrix in `src/data/products.rs` so it can offer the
right products before the catalog loads and pin them in tests. Two things that
look like products are not: **margin** is an account mode a spot selection can be
traded under, and **paper/live** is an execution mode. The same module
also answers which pane modules can serve a product, so a venue that publishes no
COIN-M replay history reports its COIN-M markets as live-only instead of
replaying them as USD-M.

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

FinTer runs in **Guest Mode** without a backend: it persists your layouts and settings locally and shows clear empty states when market data is unavailable. Once you sign in, the native client defaults to the hosted CoinWatch staging backend (`https://staging.coinwat.ch`) for account, profile, and settings data. Layouts are always local files.

**Market data does not need a backend.** Tickers, the trade tape, order-book depth and chart candles are subscribed straight from the venue over its WebSocket through `ccxt-pro` (`src/data/pro_stream.rs`), with no account and no API key. Nine venues ship with a socket adapter: Binance spot, Binance USDⓈ-M, Binance COIN-M, Bybit, OKX, Kraken, Kraken Futures, Bitget and Hyperliquid. Chart *history* and the symbol *catalog* stay REST (`fetch_ohlcv` paging and `load_markets`) because a socket carries only the forming candle and symbol lists were never pushed — the chart bootstrap is a REST request even when every later update arrives on the socket. Venues without a socket adapter, or a build that has none compiled, poll REST instead at the cadences in `src/data/local_feed.rs`: ticker 4 s, order book 2 s, trades 2 s, forming candle 4 s. Nothing here is authenticated and **nothing is metered** — no CoinWatch credits are spent on market data. News and market-cap panes still require the backend.

**One upstream per market, every pane a subscriber.** All panes on the same exchange, symbol and product share a single realtime stream (`src/data/stream_hub.rs`): one socket subscription or one REST poll per channel, one broadcast, identical frames to every pane, and one writer of the mark price. A pane that asks for a channel later joins the running stream, and a channel stops when its last pane leaves (after a short linger, so a layout rebuild does not reconnect). Candle streams are per timeframe — a 1m chart and a 5m chart are different data — and the chart's REST history page is fetched once and reused for identical requests.

Each of the four channels is supervised on its own. If a socket cannot be created, or one channel fails three times in a row, *that channel* moves to its REST poller — one warning, then data keeps flowing — while the other three keep streaming; the pane never hands the whole thing over and a channel never upgrades back to a socket. A `ChecksumError` (Binance) or `InvalidNonce` (OKX) means the cached book skipped an update: that is ccxt's "subscribe again" signal, so the channel drops its client and resubscribes without counting a failure. A channel that keeps *needing* that is not healthy either — measured on OKX `SOL/USDT`, which published one book per resubscribe every six seconds — so resubscribes are also budgeted over a channel's whole life, and past that budget the channel is polled. Two deliberate limits, both per venue and documented in `src/data/pro_stream.rs`: the book is always subscribed at the venue's own default depth and trimmed to the pane's depth locally (venues accept a fixed depth menu and `ccxt-pro` panics outside it), and the Binance family's book is polled from the start instead of subscribed, because its diff stream drops a sequence on a busy pair within seconds and a book that silently freezes is worse than one two seconds old. Ticker, tape and candles on Binance still stream.

`FINTER_MARKET_SOURCE` selects the source:

| Value | Behaviour |
| --- | --- |
| `auto` (default) | Read market data from the venue through ccxt: WebSocket where this build has a socket adapter for the venue, REST polling otherwise. A configured backend does **not** change this — CoinWatch stopped relaying realtime market data, so the gateway is no longer preferred. |
| `local` | The same venue source as `auto`, spelled explicitly. |
| `gateway` | Always use the CoinWatch gateway (`/ws` + `/api/v1/ohlcv`, `/api/v1/ticker`, `/api/v1/symbols`), the historical behaviour. This is the only source for news and market-cap data. |
| `feed` / `feed:<id>` | Read market data from a custom feed declared in `feeds.json` — see [Custom data feeds](#custom-data-feeds). A bare `feed` uses the file's `default` entry. |

Unknown values fall back to `auto`, so a typo cannot disable market data. `FINTER_MARKET_TRANSPORT=rest` forces the pollers on a venue that has a socket adapter; `ws` asks for the socket and keeps REST where the build has none.

### Market data in Settings → Network & Server

The same choices are available in the app, and **local ccxt is the out-of-the-box default**: a fresh install reads market data from the venues with no backend, no account and no API key.

- **The status block** answers "what is serving my market data right now?" in one glance: the active source as a headline (`Local ccxt`, `CoinWatch gateway`, `Custom feed · <id>`), a badge for where that choice came from (`Default`, `Settings`, `Forced`), the transport on the line under it (`WebSocket · venue via ccxt`), and one footnote. An environment override adds one line here — `Forced by FINTER_MARKET_SOURCE=gateway — the stored source is ignored` — instead of repeating itself under every control. When the stored choice is an external source, the same block offers **Use venue default**, so going back to local ccxt never requires deleting anything.
- **Transport** offers `WebSocket` and `REST polling` for local ccxt; a custom feed declares its own. `FINTER_MARKET_TRANSPORT` pinning one is stated in the status block.
- **Data sources** is one list holding the CoinWatch backend and any number of custom feeds side by side — everything in it was added by you, and the venue source is the default behind it. With nothing added it shows one line saying market data already comes from the venue, and the same section states once, under the list, that a source must speak FinTer's [documented frame contract](#custom-data-feeds).
- **The CoinWatch backend** is one optional row, shown while an API Server URL is stored. It names the URL in monospace (editable in place with *Edit URL*), its non-market role (`Sign-in · credits · alerts · news`), and — when it is also the active market source — that it is serving market data too. **Use for market data** selects it; **Forget backend** clears the stored URL, and when the backend was the source serving market data, the choice moves back to `Local ccxt` in the same write and says so. The origin is stored in the existing `serverUrl` setting, so it still syncs with the web settings record and every account feature keeps reading it.
- **Feeds** come from `feeds.json`, one row each: label, transport badge, URL in monospace, id, channels, cadence, and any header names as `Authorization: <redacted>` — a header value is never rendered. Each row has **Use**, **Edit** and **Remove**. Removing the feed that is currently selected puts the source back on `Local ccxt` and says so.
- **Add data source** is an action in that section's header, and the form opens under the rows, inside the same section: a fixed label column, a type choice (`CoinWatch backend`, `WebSocket feed`, `REST feed`), then the fields for that type. The backend takes a URL (absolute `http(s)`) and a "read market data through it" toggle. A feed takes a label, URL, channel chips, an optional poll interval and optional header rows, plus an **Advanced** section with per-channel URL overrides (`ticker`, `trades`, `orderbook`, `ohlcv`) — leave a field empty and the single URL is the template for that channel, exactly as before. Any absolute `ws`/`wss`/`http`/`https` URL is accepted, several feeds may share a host, and nothing assumes a vendor.
- **Editing** a feed reopens the same form prefilled. The transport is fixed while editing (a different transport is a different source), header values stay `<redacted>` and are carried over untouched unless you remove one, and the save rewrites that entry in place: the id never changes, other feeds are untouched, and keys FinTer does not own survive. Every write is validated with the same rules the registry applies, so a bad form reports its first error inline instead of writing a bad file.
- **Backend Service** is gone as a separate group: the API Server URL is the backend row, and it is still for sign-in, cloud sync, credits, alerts and news. Market data only comes through it when the row is added and selected.

The precedence is **environment variable → settings file → built-in default** (`local` and `ws`) for both source and transport. The stored choice is applied **at startup, before the first pane is built** — a saved feed or gateway is what the chart subscribes to on the next launch, not only after the Settings page has been opened — and a change in the page is applied immediately, so the catalog, the empty-state predicates and the next bridge start follow it without restarting FinTer. The values are stored in the shared settings record as `marketSource` (`local` | `gateway` | `feed:<id>`) and `marketTransport` (`ws` | `rest`); feeds themselves stay in `feeds.json`, which FinTer edits atomically and never rewrites beyond the entries it owns.

If a *forced* gateway answers that its realtime relay is switched off — HTTP `503` (body `{"error":"realtime_relay_disabled"}`), `410` or `404` on `/ws` or on `/api/v1/ohlcv` and `/api/v1/ticker` — that pane falls back to the venue for the rest of the session and logs why once, whether or not it can use a socket. Panes created later route to the venue from the start. A declared feed is unaffected.

Point it at a different backend in **Settings → Network & Server**, or set the environment variable before launch:

```sh
FINTER_API_URL="http://localhost:5173" cargo run
```

A locally configured endpoint is preserved across restarts and is not cleared by a null `serverUrl` in the shared server-side settings record. Legacy builds that saved `https://coinwat.ch` (the marketing site) as the API origin are migrated automatically to the hosted API origin, so sign-in behaves the same on Linux, macOS, and Windows.

| Variable | Purpose |
| --- | --- |
| `FINTER_API_URL` | Backend API origin for account features and defaults. |
| `FINTER_REST_URL` | REST market gateway; defaults to the API origin. |
| `FINTER_WS_URL` | Optional WebSocket override; defaults to `wss://<api-origin>/ws`. |
| `FINTER_MARKET_SOURCE` | Market-data source: `auto` (default, the venue through ccxt), `local` (the same, spelled out), `gateway` (CoinWatch) or `feed:<id>` (a custom feed). Overrides the same setting in the app. See above. |
| `FINTER_MARKET_TRANSPORT` | `ws` (default where the venue has a socket adapter) or `rest`. Forced REST still polls the venue, it just does not subscribe. Overrides the same setting in the app. |
| `FINTER_FEEDS_FILE` | Path to the custom-feed declaration file. Defaults to `<config>/finter/feeds.json`. |
| `FINTER_LOCAL_TICKER_MS` | Local ticker poll interval in ms (default 4000, clamped to 250–300000). |
| `FINTER_LOCAL_ORDERBOOK_MS` | Local order-book poll interval in ms (default 2000). |
| `FINTER_LOCAL_TRADES_MS` | Local trade-tape poll interval in ms (default 2000). |
| `FINTER_LOCAL_KLINE_MS` | Local forming-candle poll interval in ms (default 4000). |
| `FINTER_OAUTH_URL` | Browser origin used for Google/Discord sign-in. Defaults to the API origin and refuses loopback/non-HTTPS origins; set this explicitly for local web sign-in. |
| `FINTER_NEWS_API_URL` | News article API. |
| `FINTER_NEWS_WS_URL` | News WebSocket stream. |
| `FINTER_CAP_URL` | Market-cap snapshot URL; defaults to `<api-origin>/api/market-caps`. |
| `FINTER_CAP_WS_URL` | Market-cap WebSocket; defaults to `wss://<api-origin>/ws/market-caps`. |
| `FINTER_VERSION_URL` | HTTPS update metadata; unset disables update checks. CI sets it per channel, and users can switch channels in Settings → Updates. |
| `FINTER_BUILD_ID` | Build identifier used to detect same-version channel updates. |
| `FINTER_CHART_V2` | Set (any value) to render the experimental scene-based chart engine. Unset by default; the legacy renderer keeps drawings, alerts, positions, orders, and indicators. |

## Custom data feeds

FinTer can take market data from **any** endpoint that speaks FinTer's own feed shape — an aggregator, a strategy runner, a recorded replay, a bridge to a venue the ccxt build does not cover. The ccxt and CoinWatch paths are untouched: a feed is a third source behind the same seam (`src/data/bridge.rs` → `src/data/feed_stream.rs`), so the chart, ticker, tape, order book and watchlist work without knowing where the numbers came from.

A feed is a transport, not a market list: the symbol catalog still comes from the venue's `load_markets` (as in `local` mode) or from the gateway when one is configured, with the built-in fallback lists only when a venue cannot be reached. Nothing is metered and no gateway request is made while a feed serves the panes.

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

| Field | Meaning |
| --- | --- |
| `id` | Slug (`a–z`, `0–9`, `-`), unique, non-empty. Selected with `FINTER_MARKET_SOURCE=feed:<id>`. |
| `label` | Optional display name; defaults to the id. |
| `kind` | `ws` (a socket) or `rest` (polled HTTP). |
| `url` | `ws`/`wss` for a `ws` feed, `http`/`https` for a `rest` feed. Anything else is refused. |
| `channels` | Non-empty subset of `ticker`, `trades`, `orderbook`, `ohlcv`. Unknown names are logged and dropped. A pane only subscribes to the channels it needs. |
| `headers` | Optional request/handshake headers. **Values are secrets**: they are never logged and never appear in `Debug` output. |
| `poll_ms` | Optional cadence for every channel, clamped to 250–300000 ms. Unset keeps the local cadences (ticker 4 s, trades 2 s, order book 2 s, forming candle 4 s). |
| `rest` | Optional HTTP endpoints per channel (`ticker`, `trades`, `orderbook`, `ohlcv`), used by `rest` feeds and by the chart's history bootstrap on any feed. Templates may interpolate `{exchange}`, `{symbol}`, `{timeframe}` and `{limit}` (URL-encoded). |

The settings page writes this same file: **Add data source → REST feed** with the **Advanced** section open is the `rest` block below, one endpoint per channel, and editing a feed updates that entry in place. A file edited by hand stays readable to the app, and the app keeps every key it does not own.

A missing or unparseable file yields no feeds and logs once; a bad entry is logged (with the reason) and skipped, never fatal. `FINTER_MARKET_SOURCE=feed` (no id) uses the file's `default`; an id that the file does not declare leaves the panes empty with a warning instead of falling back to a venue, because the operator asked for that feed.

### Transport

A `ws` feed receives a handshake and then one subscription per channel the pane needs:

```json
{"op":"hello","client":"finter","version":"0.2.0"}
{"op":"sub","channel":"orderbook","exchange":"binance","symbol":"BTC/USDT","timeframe":"1m","limit":20}
```

It may answer `{"op":"hello"}`, `{"op":"ack"}` and `{"op":"pong"}`, or `{"op":"error","message":"..."}`. If a sequenced stream skips a number, FinTer drops deltas until the next snapshot and asks for `{"op":"resync","channel":"orderbook"}`. A socket that never answers is reported as a warning after 30 s, and reconnects use the same bounded backoff as the local pollers.

A `rest` feed polled on its cadence. The response may be the envelope below or the bare body for that channel. `fetch_ohlcv_history` uses `rest.ohlcv`; when a feed has no such template the chart shows *"feed &lt;id&gt; has no ohlcv history endpoint — configure rest.ohlcv or use FINTER_MARKET_SOURCE=local"*.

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

// ohlcv / kline — OhlcvCandle, timestamp in ms or ISO-8601, object or array
{"timestamp":1796739000000,"open":46900.0,"high":47100.0,"low":46850.0,"close":47000.5,"volume":12.5}
```

Only `exchange`, `symbol`, `price`, `amount`, `side`, `timestamp_ms` are required on a tick; `side` is `buy|sell|unknown`; the 24 h fields and `trade_id` are optional. A body that omits `exchange`/`symbol` is labelled from the pane's own subscription instead of being dropped, and a body for another pair on a multiplexed feed is ignored.

- `snapshot` (or the default for an unqualified body) **replaces** state, `delta` **merges** it: order-book levels upsert by price and a quantity of `0` deletes the level.
- Trades are de-duplicated by `trade_id`, so re-reading an overlapping window never reprints a fill.
- Numbers are untrusted: non-finite or non-positive prices, negative quantities and unparseable candles are dropped, books are capped at 1000 levels per side, and a frame above 1 MiB is refused.

### Minimal working example

Any socket that emits the three shapes will drive every pane. With Python's `websockets` package:

```python
# python3 feed.py  (pip install websockets)  ->  FINTER_MARKET_SOURCE=feed:demo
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

```
FINTER_MARKET_SOURCE=feed:demo cargo run
```

A `rest` feed needs nothing but an HTTP server: answer `GET /ticker` with the tick body (or the envelope) and point `rest.ticker` at it.

### Security notes

- **Header values are secrets.** They are not logged, not shown in `Debug`, and not sent anywhere except the feed they are declared for. Prefer a token file or a short-lived credential over a long-lived one.
- **A feed is trusted input, untrusted data.** Anything on the socket or the endpoint is validated and clamped before it reaches a pane: finite positive prices, non-negative sizes, capped books, capped frame sizes, and unknown channels dropped. A malicious feed can therefore mislead you about prices but cannot crash the terminal, allocate without bound, or write anything to disk.
- **Feeds are not proxied.** FinTer connects straight to the URL you declare; nothing about the feed is uploaded, and no feed is contacted unless it is the selected source.
- Layouts, sessions and API keys are unaffected: a feed only produces market data.

<details>
<summary><strong>Authentication, storage &amp; data separation</strong></summary>

**Transport.** FinTer communicates over TLS (HTTPS/WSS) or local loopback (`http://localhost:*`) only.

**Credentials.** JWTs are stored in the operating system's credential vault through `keyring-rs` — Windows Credential Manager, macOS Keychain, or Linux Secret Service. Plaintext passwords are never persisted to disk.

**Exchange API keys.** API keys, secrets, and passphrases are encrypted with AES-256-GCM before being written to `~/.config/finter/api_providers.json` (mode `0600`). The 256-bit key is generated on first use, stored in the OS keyring under `finter/api-credentials-key`, and only held in process memory while FinTer is running. Legacy plaintext credential files are encrypted in place on first load.

**Layouts are local files. Settings can still sync per account.**

| | Local / guest | Cloud account |
| --- | --- | --- |
| Layouts | Any folder you choose; default `<config>/finter/dashboards/` | Same local folder; layouts are never uploaded |
| Layout workspace state | `<config>/finter/workspace.json` | `<config>/finter/workspace.json` |
| Settings | `~/.config/finter/guest_settings.json` | Cached in `~/.config/finter/cloud_settings.json` and synced with the backend |
| Session credentials | — | OS keyring (`finter/session`) |
| Exchange API keys | AES-256-GCM in `api_providers.json`; key in OS keyring (`finter/api-credentials-key`) | AES-256-GCM in `api_providers.json`; key in OS keyring (`finter/api-credentials-key`) |

Use **Layouts → right-click → Open Folder…** to choose the workspace root. Every file and subfolder in that folder is shown. Layouts are `<name>.finter.json` files and open as trading layouts; other text files open in the built-in editor as tabs alongside layouts (`Ctrl/Cmd+S` saves), images are previewed, and binary files show their size. Use **New File** to create any file name or extension, or **New Layout** for a `.finter.json` trading layout. Right-click a file or folder for open, rename, duplicate, move, reveal, copy-path, and delete actions. Logging out does not move or delete local files.

Tab preferences (which layouts open on startup) are local-only and stored in `~/.config/finter/guest_tab_settings.json` and `~/.config/finter/cloud_tab_settings.json`; they are never synced.

</details>

## Privacy & security

FinTer does not ship API keys, application credentials, user data, session tokens, database dumps, compiled artifacts, or vendored dependency build directories. Authentication tokens are obtained at runtime and stored through the OS keyring where available. When a keyring is unavailable, the fallback session file lives in the per-user configuration directory and is restricted to the current user on Unix systems.

Exchange API credentials are never stored in plaintext. They are encrypted with AES-256-GCM and written to `~/.config/finter/api_providers.json` with owner-only permissions; the key is kept in the OS keyring. If the OS keyring is unavailable, FinTer cannot encrypt new credentials or decrypt existing ones, and it reports the failure instead of silently downgrading to an unprotected key file.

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
