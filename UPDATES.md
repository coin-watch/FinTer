# FinTer Update Support

Automatic update checks and downloads are disabled unless `FINTER_VERSION_URL` is configured at runtime or build time. FinTer does not contact the former CoinWatch update service by default. If you operate a compatible update service, ensure its metadata and artifact hosting are under your control before enabling this feature.

Updates require explicit user action to download and install. Downloads are bounded, require a SHA-256 checksum from metadata, and are reverified before installation. Installation replaces the current executable; restart remains user-controlled. SHA-256 detects corruption but does not authenticate metadata or publishers. Treat the configured HTTPS update host as trusted code distribution infrastructure; consider adding signed metadata before enabling updates for public releases.

## Every pane field follows the source, and a feed can publish its own universe

The pane popup's `Source` and `Timeframe` sections were source-aware; `Exchange`, `Product`
and `Symbol` still came from the ccxt/gateway catalog of the pane's `exchange`, so a
Polygon-equity or Databento-futures feed was offered Binance `BTC/USDT`.

- **A declared feed publishes its universe, in `feeds.json`.** Four optional keys on an entry:
  `venue` (the venue it serves), `product` (the family it carries, in the catalog's own
  `spot`/`swap`/`future` vocabulary), `symbols` (the instruments it answers for) and
  `asset_class` (for a non-crypto vendor, so the popup can say `Equity · Spot`). `timeframe`
  already existed and is now the feed's interval vocabulary. **Absent keys keep today's
  behaviour exactly** — the pane's `exchange` is the identity, the venue's matrix picks the
  product, the venue's catalog picks the symbol — so nothing needs migrating. Validation
  follows the file's style: an unknown product, an unusable venue id, an empty symbol or a
  symbol declared twice refuses *that entry* with a reason and leaves the rest of the file
  alone; unknown keys still round-trip untouched.
- **One option provider per field.** `source_catalog` is now the only thing a section asks:
  `exchanges_for(source)`, `products_for(source, exchange, module)`,
  `symbols_for(source, exchange, product, current)` and `timeframes_for(source)`. The
  provider answers with the build's venues, the venue's product matrix and the catalogue
  (plus the not-yet-loaded bootstrap, so Guest Mode and a cold start stay configurable); a
  feed answers with what it declares, and falls back to the venue when it declares nothing.
  A feed that pins a field to exactly one value renders it **checked and disabled**, with a
  `Fixed by feed …` line, so a source decision is visible as one.
- **Changing the source reconciles the config.** `pane_config::reconcile_source` is a pure
  rule shared by the popup and the Agent path: a value the new source can serve is left
  alone; one it cannot is replaced by the feed's venue, then its product, then its first
  symbol, then its first `timeframe` key. The `Source` row says what will be adjusted before
  the click (`Desk · sets venue → databento-glbx, symbol → ES/USD`), so nothing is written
  silently, and the pane's unknown keys are never touched.
- **The runtime honours the declared venue.** `FeedSpec::venue_for(pane_exchange)` is the one
  accessor: `{exchange}` in `symbol` and `rest` templates, product inference for a pane with
  no saved `market_type`, and the pane header all read it. A feed that names
  `databento-glbx` is no longer described as Binance.
- **An honest empty state.** A pane whose symbol is not in its feed's list renders
  "Feed `…` does not carry `BTC/USDT`; it serves `ES/USD`, `NQ/USD`." instead of another
  instrument's prices.
- **The add-feed form** gains Venue (text), Product (chips: Any/spot/swap/future) and Symbols
  (comma or space separated) on the Custom preset's Advanced disclosure. `asset_class` stays
  file-only; a vendor preset writes none of the four.

Not verified on screen: no build was displayed. Worth a click-through: a feed with `venue`,
`product` and `symbols` set — the three sections pinned and disabled with their
`Fixed by feed` line; switching a Binance chart onto it — the row previewing the adjustment
and the pane landing on the feed's venue, family, first symbol and first interval; a pane
whose symbol is outside the list — the empty state naming the feed; and a feed with none of
the keys, which must look exactly as it did before.

## Source is a provider (`ccxt`), and there is no app-wide switch

Two corrections to the pane-source model shipped in the previous entry. The source vocabulary
was at the wrong level, and the global switch should never have existed.

- **`ccxt` is the source; the venue is not.** `source_catalog::sources()` used to list every
  exchange as its own source (`venue:binance`, `venue:bybit`, …) beside the declared feeds.
  The pane's `source` now reads `ccxt` (one built-in provider that reaches every exchange this
  build compiles, and the default for every pane) or `feed:<id>` — nothing else. `exchange`
  is the market's identity: the venue whose catalog, product matrix and symbol spelling the
  pane uses. Per-venue gaps are the venue's business, not the provider's, so `ccxt`'s
  capabilities are every channel, history and the whole product matrix.
- **`venue:<adapter>` still reads, and rewrites itself.** A layout written by the previous
  build is read as `ccxt` (the venue is already in `exchange`, so nothing is lost) and is
  rewritten as `ccxt` the next time that pane's source is written. A layout with only
  `exchange` reads as `ccxt` too. Reading never edits the file: an untouched layout keeps its
  bytes, unknown keys included.
- **The `Exchange` section is back for every market module.** A feed is a transport and still
  spells the pair through a venue (`FeedSpec::vendor_symbol`), so "Exchange only when the
  source is a venue" was wrong; it renders regardless of source.
- **No app-wide market source.** The `Use` buttons, the `in use` pill, the selection styling
  and the plumbing behind them are gone from `Settings → APIs Management`. The page keeps the
  add-feed form, remove, key-state badges and format badges; the built-in row is a read-only
  `ccxt` row carrying `built in`, and the status line is a static sentence describing the
  model (`Prices come from ccxt by default — each pane can pick a declared feed of its own.`).
  Two panes in one layout can read from different sources at the same time; nothing is
  selected globally, so nothing has to be.
- **`FINTER_MARKET_SOURCE` and `marketSource` are removed — breaking change.** The variable
  does nothing, and the settings record no longer has the field: an old file or a synced
  record that still carries it loads without error, is ignored, and is not written back. The
  *transport* preference is untouched (`FINTER_MARKET_TRANSPORT`, `ws`/`rest`, applied at
  startup before the first pane is built) — only the source preference was removed.
- **Every bridge takes the pane's source.** Chart, ticker, order book, trades, trade desk and
  the watchlist's per-symbol bridges all pass it; the watchlist was missed last time and its
  rows all followed ccxt.
- **A pane naming a removed feed falls back visibly.** It resolves to `ccxt` with a reason —
  a muted line above the pane's content and a disabled row in its `Source` section naming the
  missing feed — instead of opening an empty pane or failing quietly.

Not verified on screen: no build was displayed. Worth a click-through: the `Source` section
showing exactly one provider row plus the declared feeds, the `Exchange` section still present
on a pane pointed at a feed, the static status line on the settings page (and no `Use`
buttons anywhere), and a pane whose feed was deleted — the muted reason line above the content
and the disabled row naming it.

## The pane settings popup is data-driven, and every pane can pick its own source

The pane settings popup used to decide a pane's sections with a `match` on the pane's
`module_type`, copied into the renderer, and its `Exchange` list was a hardcoded set of venue
ids with a nine-entry literal behind it. A declared feed could not be selected per pane at
all, even though the bridge has always understood `feed:<id>`, and `positions`/`watchlist`
were reduced to a product picker.

- **One table, one popup.** `src/data/module_settings.rs` is the declarative table behind the
  popup: each market module names the channels it needs and the sections it gets — chart
  `[Module Type, Source, Exchange, Type, Symbol, Timeframe, Chart Type]` on `ohlcv`; ticker,
  order book, trades and trade desk `[.., Symbol]` on their own channel (`ticker` for the
  desk); watchlist `[Module Type, Source, Exchange, Type]`; positions `[Module Type, Exchange,
  Type]` on no channel at all, because positions read the position store and own no bridge.
  The popup walks that list; a module with no row gets no market section. Tests fail the
  build if a market module has no row, so `src/data/products.rs`'s `PANE_MODULES` and
  `pane_layout::is_market_module` cannot drift from the table.
- **One runtime source catalog.** `src/data/source_catalog.rs` registers every source: the
  venues this build can open (from the venue inventory, labelled by the product catalog — the
  hardcoded fallback list is gone) and every feed in `feeds.json`, read fresh so a feed added
  or removed on the settings page appears without a restart. Each source reports capabilities:
  channels, history, products, intervals, cadence and payload dialect.
- **A pane's source is stored, per pane.** `source` is `venue:<adapter_id>` or `feed:<id>`.
  A layout with only `exchange` loads and behaves exactly as before: the popup shows that
  `exchange` as its venue, and the pane's bridge keeps following the app-wide source until a
  source is picked for it, so an upgrade never starts ignoring a configured feed. Picking a
  venue also writes `exchange`; picking a feed keeps `exchange`, `symbol` and `market_type`,
  because a feed is a transport and still spells the pair through the venue. Unknown keys are
  never dropped from a layout.
- **Honest about what a source serves.** A source that does not declare a module's channel is
  listed **disabled** with the channels it does declare, and a pane already pointed at one
  renders the same sentence instead of a spinner. A feed-only `Source` row reads out its
  cadence (`poll_ms`, or the per-channel default it actually falls back to).
- **Timeframe, at last.** The popup has an interval section for chart panes: the venue list
  (shared with the chart toolbar, now defined once) or a feed's `timeframe` map keys. Writing
  one sets both `interval` and `timeframe`, so the file cannot say two different things.
- **One write path.** `src/data/pane_config.rs` is where `source` and the interval pair are
  written and validated. The popup, the Agent's `set_module`/`update_config`/`split`, the
  preset builder and `pane_layout::config_for`/`infer_base_config` all go through it: an
  undeclared feed id is refused (a receipt for the Agent, a dropped key plus a log line for a
  whole layout), never saved silently. `source` is part of the market context a preset
  inherits, and the Agent's prompt documents the key so its layouts and the popup agree.

Not verified on screen: no build was displayed, so the popup's pixels are unconfirmed (the
order of the two source groups, the disabled-row wording, the cadence line, the pane's empty
state). Worth a click-through: a feed declaring only `ticker`/`trades` against a chart pane
(row disabled, pane says which channels it declares), the same feed on a ticker pane (works),
picking a feed and then a venue from the same popup, and a chart's interval list under a feed
with a `timeframe` map.

## One connection screen, and a feed key in the credential store

The Network & Server page is deleted — page, nav entry, status block, transport control, and
the form's header and per-channel URL rows with it. APIs Management is now the only
connection screen, and it reads top to bottom as three questions: **Market data** (where
prices come from), your **exchange API keys** (the group that was already there), and one
last line for the **account backend origin**. Reaching a vendor needs a key anyway, so the
source and the credential that reaches it belong on one surface instead of two.

- **One place to connect.** Market data is one group: one status line (`Prices come from the
  venue through ccxt.`, or the selected feed's label and format), the built-in venue row
  (`built in`, with `Use`), one row per feed from `feeds.json` (label, `format`, and `key
  saved` or `needs a key`, with `Use` and `Remove`), then one tiny form under them. The form
  is provider chips — `Polygon`, `Databento`, `Custom` — and, for the two presets, a single
  `API key` field: the preset supplies the endpoint, channels, format and dataset. `Custom`
  keeps the per-feed fields, behind one `Advanced` disclosure. There is no page-wide prose,
  no origin badge, and no control whose only job is to explain another control.
- **One place a secret lives.** A feed's API key is no longer a plaintext header in
  `feeds.json`. It is an `ExchangeCredential` in the store the exchange keys already use,
  filed under the exchange name `feed:<feed id>`: AES-256-GCM, the 256-bit key in the OS
  keyring, `api_providers.json` at mode `0600`, the same atomic write and the same
  plaintext-file migration. `feed_keys::headers_for` is the only place that knows a vendor's
  wire shape — `apikey` for Polygon (which also feeds the in-band auth frame and `{apikey}`
  expansion), `Authorization: Basic <base64 key>` for Databento, `X-API-KEY` for everything
  else — so `feeds.json` needs no `headers` entry for a key and a format change cannot leave
  a stale header behind. A declared header still wins (so a plaintext `apikey` an older
  build wrote keeps working exactly as it did), an empty key sends no header at all, and the
  key is filled in by the form's one key field. The save path carries the step that lifts a
  plaintext `apikey` header into the store (`migrate_plaintext_key`); a feed that already
  exists is not re-saved by the page, so its header stays declared until the operator stores
  a key and removes it. Nothing here logs a key, and nothing writes one back to
  `feeds.json`.
- **The transport is honoured, not offered.** `FINTER_MARKET_TRANSPORT` still selects `ws`
  or `rest` and still overrides the stored `marketTransport`; `ws` is still the default. The
  control that set it is gone, because a feed names its own transport with its URL and the
  venue already prefers a socket.
- **New variable.** `FINTER_CREDENTIALS_FILE` overrides the credential file path, for tests
  and for keeping a checkout's credentials apart from the installed app's. Both kinds of key
  move with it, since they share one file.

What this entry replaces: the two-role split described below (a *Market Data* group holding
the status block and the transport, an *Account Backend* group beside it). The roles are
still separate — the backend still carries no market data — but they are no longer separate
configurations.

Not verified on screen: nothing in this entry was run in a display — no build, no click
through the page — so the pixels are unconfirmed (row order, pill alignment, the form's
spacing). The behaviour above is read from `src/components/pages/settings.rs`,
`src/data/feed_keys.rs` and `src/data/feed_stream.rs`. Worth a pass in Settings → APIs
Management in Guest Mode: one status line and the venue row with no feeds added; a Polygon
preset saved without a key (`needs a key`, the source unchanged); one saved with a key (`key
saved`, `Use` works); removing the selected feed (the source returns to the venue); and
`api_providers.json` holding ciphertext rather than the key.

## No CoinWatch in the market-data path, and one normalization layer for every vendor

FinTer reads market data from places it can name: a venue through ccxt, or a feed you
declared. The CoinWatch relay is out of that path for good — not deprioritised, removed —
and the settings page no longer offers a way to route prices through a backend. The
backend URL still exists, still syncs, and still serves account, cloud sync, credits,
alerts, news and market cap; it just never answers a pane.

- **The market-data source vocabulary is `local` and `feed:<id>`.** `auto` and `local`
  both mean the venue, `feed` means the file's default entry, and `feed:<id>` a named one.
  A stored or exported `gateway` from an older build is folded onto the venue once, with a
  log line, instead of leaving an empty pane on upgrade.
- **The settings page separates the two roles.** *Market Data* holds the status block, the
  transport and the feed list; *Account Backend* holds the API origin with `Edit URL` and
  `Forget`. There is no "use this for market data" control left to misread. (Both roles are
  now on one screen — see *One connection screen, and a feed key in the credential store*
  above — and the status block and transport control described here are gone.)
- **A feed names the dialect it speaks.** `feeds.json` gained `format` (`native`, `ccxt`,
  `polygon`, `databento`, `mapped`), `symbol` (vendor-symbol template such as `X:{symbol}`),
  `timeframe` (a map to the vendor's spelling), `mapping` (decoder paths, `mapped` only) and
  `dataset` (Databento's dataset). A feed written before this change has no `format`, is
  `native`, and behaves exactly as it did.
- **One layer owns the translation.** `src/data/normalize/` decodes every dialect into
  `UnifiedTick`, `OhlcvCandle`, `OrderBook` and `PriceLevel`, and is the only place that
  knows a vendor's field names, its units (ns/µs/ms/s epochs, ISO-8601, numeric strings) and
  its side spelling (`B`/`S`/`A`/`N`). Malformed items are dropped, never defaulted; a
  zero-size print never reaches the tape; a vendor's control frame is silence, not an
  error. `src/data/feed_stream.rs` keeps what it always owned — reconnection, sequencing,
  snapshot-versus-delta — so a new vendor cannot change transport behaviour and a transport
  change cannot change decoding.
- **A new vendor is config, not a build.** `format: "mapped"` describes the payload with dot
  paths (`envelope`, `rows`, `price`, `amount`, `side`, `timestamp`, `bids`, `asks`,
  `level_price`, `level_quantity`), so the next exchange or aggregator is a `feeds.json`
  edit. Polygon's `apikey` header authenticates its socket and expands `{apikey}` into
  templates while staying redacted in every log line and in `Debug`.
- **Not verified here:** no live Polygon or Databento account was used. Their decoders are
  covered by golden fixtures of the documented payloads; the wire behaviour (handshake,
  subscribe, reconnect) rides the transports that were already exercised against ccxt.

## The backend is one data source among the others, and any feed can name its own endpoints

> **Superseded.** The CoinWatch backend is not a market-data source and cannot be selected as one. The `CoinWatch backend` row, its `Use for market data` action and the backend option in the add form are gone; it serves account, cloud sync, credits, alerts, news and market cap only. Read the `No CoinWatch in the market-data path` entry above for the current behaviour.

Settings still had two places to configure where data comes from: a "Backend Service" group
holding the API Server URL, and a "Data sources" list holding feeds plus a hard-coded
"CoinWatch gateway" type that silently borrowed that URL. The owner asked for one
integrated list where every source — any URL, any number of them — is added explicitly.

- **One list, in the Market Data group.** The CoinWatch backend is one optional row while
  `serverUrl` is stored: URL in monospace with an in-place `Edit URL`, its non-market role
  (`Sign-in · credits · alerts · news`, plus "· serving market data" when selected),
  `Use for market data`, and `Forget backend`. Forgetting an origin that is also the active
  source resets the stored choice to the venue in the same write, so no pane is left
  pointing at a backend that is no longer there; a selected feed is not disturbed. The
  `Backend Service` group is gone — its URL is that row, and still `serverUrl`, so cloud
  sync and every account feature keep reading it unchanged.
- **Feeds are rows with `Use` / `Edit` / `Remove`**, showing label, transport badge, URL,
  id, channels, cadence and header *names* only (`Authorization: <redacted>`).
- **One add/edit form.** The type picker is `CoinWatch backend` · `WebSocket feed` ·
  `REST feed`; feeds add an **Advanced** disclosure with per-channel URL overrides. That is
  what makes "any source" real — a feed can now use a different host or path for ticker,
  trades, order book and candles, where the form previously wrote the single URL as every
  channel's template. Empty overrides keep the old behaviour exactly.
- **Editing is an in-place rewrite.** `feed_sources::update_feed` keeps the file's own id,
  preserves every key FinTer does not own (in that entry and in the rest of the document),
  and clears the fields the form emptied. Header values are never rendered: the form shows
  the names and carries the values over untouched unless one is removed.
- **One line under the list** states that a source must speak FinTer's documented frame
  contract, linking the README section, instead of repeating the rule per row.

Tests cover the backend row's presence, the "explicit choice" rule for both selecting and
forgetting, the form's validation messages, per-channel overrides surviving add → edit →
remove and expanding per channel, arbitrary hosts accepted with a wrong scheme refused, and
a hand-written entry's unknown keys surviving an edit. Not verified: the pixels — no
display in this environment.

## Settings → Network & Server reads as one page instead of a pile of paragraphs

> **Superseded.** The page described here no longer exists: connections are one screen under APIs Management, and a feed's key lives in the credential store. See *One connection screen, and a feed key in the credential store* above.

The page answered every question except the first one: *what is serving my market data
right now?* It opened with prose, spread the same explanation under several controls,
gave the source, the transport, the feed list, the add-form and the backend URL the same
weight, and put the "Add data source" form in its own card that competed with the list it
was adding to. The owner's verdict was "nhìn rất lộn xộn" — it looks like a mess.

Presentation only. Every persistence key (`marketSource`, `marketTransport`, `serverUrl`),
validator message, element id and write path is unchanged; nothing in `src/data/**` was
touched.

- **One status block, first.** The active source is a headline (`Local ccxt`,
  `CoinWatch gateway`, `Custom feed · <id>`) with a state badge — `Default`, `Settings` or
  `Forced` — the transport on the line beneath it (`WebSocket · venue via ccxt`), and one
  footnote sentence. The two override notes are the only other lines, and they are stated
  once here: `Forced by FINTER_MARKET_SOURCE=gateway — the stored source is ignored`.
  `override_note` gained a `setting` word so the line still names what lost; the tests
  cover both forms.
- **External sources is a list, not a card.** Its header carries a one-line
  description and the `Add data source` action; with nothing added it is one line
  ("No external sources — market data comes straight from the venue.") instead of a
  second invitation to act. The built-in source is no longer listed as if it were
  external: the way back from an external choice is `Use venue default` on the status
  block, which reuses the old local row's id and write path.
- **The add-form opens under the rows, in the same section,** so adding is an action on
  the list. Form rows share one 104 px label column, so every control starts at the same
  x; the channel checkboxes became four chips with a reserved tick slot (selection is
  never colour alone, and toggling never reflows the row); header rows are one line each;
  Save (primary) and Cancel (ghost) sit bottom-right, distinct from the outline Remove
  icon on a row. The text controls are `InputState` entities owned by `MarketUiState`,
  created and reset when the form opens, with a change subscription feeding the plain
  fields the validators already read.
- **Backend Service last and quieter:** the former inline paragraph is now the group's
  one-line description ("Sign-in, cloud sync and account features. Not a market-data
  source."), and the API Server URL row keeps its input and default value.
- **Typography and rhythm.** One spacing scale for the page (8/10/12/14 px), `text_lg`
  semibold for the source headline, `text_sm` for labels and the transport line, `text_xs`
  for footnotes and metadata, and theme tokens only (`muted`, `muted_foreground`,
  `border`, `primary`, `info`, `danger`, `background`) — no hard-coded colours, so all ten
  themes keep working in light and dark.

Not verified: I cannot run the app in this environment, so nothing was seen on screen.
The Rust side is verified by `cargo fmt`, `cargo clippy --workspace --all-targets` (same
188 pre-existing `finter` warnings as before this change, none from this page) and
`cargo test --lib components::pages::settings` (12 passing, including the rewritten
source-block test for the label, the badge words, the route line and both override
forms). A reviewer should open Settings → Network & Server in Guest Mode (default source,
empty list), with `FINTER_MARKET_SOURCE=gateway` / `FINTER_MARKET_TRANSPORT=rest` set (the
`Forced` badge and one note line each), with one feed added (row, `Active` badge, masked
header), and with the form open plus a validation error (label cleared → the danger line
above the footer).

## Panes on the same market share one stream again

The CoinWatch relay served every pane from one stream, so two panes on `binance
BTC/USDT` could not disagree. After the move to ccxt each pane ran its own upstream, and
that was not merely wasteful: `watch_*` resolves with the *next* update from a shared
client, so two panes consumed alternate ticks — measured on the previous build, pane A
saw one price and pane B another inside a 20 s window, with zero ticks in common. REST
panes each polled their own snapshot times, and the venue saw N× the request rate.

- **`src/data/stream_hub.rs`** is a process-wide registry keyed by
  (exchange, normalised symbol, product) — `BTC/USDT`, `btc/usdt` and `BTCUSDT` are one
  entry. An entry owns the four broadcast senders, the replay caches (`last_tick`,
  `last_book`, candle history) and one upstream task per channel, started through the
  existing providers (`pro_stream::serve`, which still chooses socket vs poller per
  channel). `Bridge` keeps its whole public surface; on the local route it is now a
  subscriber instead of an owner.
- **Channels are the union of what the panes asked for**, ref-counted per channel: a
  ticker-only pane never starts a book subscription, a later pane (or the same pane
  calling `subscribe_orderbook()`) adds that one channel without disturbing the others,
  and a channel stops at zero. The entry lingers briefly after its last pane so a layout
  rebuild does not re-handshake the venue; then it is removed and every channel is
  cancelled.
- **Chart bootstrap is shared**: `fetch_ohlcv_history` on the local route caches a page
  per (market, timeframe, limit, `until` bucket) for 20 s, so two charts of the same
  pair get the same bytes from one REST page.
- Gateway and declared-feed routes are untouched: each of those connections is one
  stream per bridge by design.

Measured through `Bridge::start` (temporary probe, two panes on `binance:BTC/USDT`, one
of them ticker-only and asking for the book half-way, 20 s):

| | before (ws) | after (ws) | after (`FINTER_MARKET_TRANSPORT=rest`) |
| --- | --- | --- | --- |
| pane A ticks | 1 | 3 | 3 |
| pane B ticks | 1 | 3 | 3 |
| same price at the same index | 0 | 3/3 | 3/3 |
| identical book mid/nonce | no (A had none) | yes | yes |
| pane A books after asking mid-run | 0 | 3 | 6 |
| venue upstreams (log lines) | two "streaming" lines | one entry, one line per channel | same |

Not verified: the GPUI panes (the probe is the subscription layer they use), and the
screens' own redraw cadence.

## The stored market source is applied at startup, not when Settings is opened

The setting page could persist a source and a transport, but nothing applied them on the
way up: `local_market`'s preference was seeded only by `SettingsPage::new_with_data` and
`apply_cloud_fields`, both of which run when the page is built or committed. A user who
added a feed, restarted and went straight to a chart got local ccxt until they opened
Settings.

- **One implementation.** `apply_market_preference_from_record(&SettingsData)` is now the
  only place a record's `marketSource`/`marketTransport` is normalised and pushed into
  `local_market::apply_settings`. `AppSettings::apply_market_preference` (used by
  `apply_cloud_fields` on every commit), `SettingsPage::new_with_data` and the startup
  loader all call it. An absent key stays absent so the market layer reports the
  built-in default rather than a stored `local`.
- **Applied before any pane exists.** `MainView::start_restore` applies the cached record
  immediately after parsing it and before `restore_local_workspace`, which is what builds
  the saved layout's panes and their bridges; `load_settings_then_modules` re-applies
  whatever record won (account record, or the local one when the request fails or is
  unauthenticated) before it restores the workspace; `load_guest_layout` does the same
  for the guest file. An account switch keeps the market keys alongside the API origin
  instead of dropping them.
- **No reset on account switch.** `reset_workspace_for_account_switch` used to rebuild
  `user_settings` from the API origin alone, which would have silently reset a stored
  feed before the new account's record arrived.

Verified by `the_startup_path_applies_the_stored_market_preference`: a `SettingsData`
with `gateway` + `rest`, and one with `feed:<id>` against a declared feed, applied
through the startup call only, change `local_market::source_preference`,
`transport_preference` and `route()`; a feed that the file no longer lists falls back to
the venue; a record without the keys means the defaults. Not verified: I cannot run the
app here, so "restart → the pane uses the stored feed" is proven at the level of the
loader call plus the preference, not by watching a window open a chart.

## Market data is a first-class setting, and the venue is the default

> **Superseded.** The `CoinWatch gateway` source and the gateway entry in the add form are gone: the backend is account-only and no setting, URL or account can point market data at it. The live vocabulary is `local` (built-in default) and `feed:<id>`; see the `No CoinWatch in the market-data path` entry above.

Settings → Network & Server used to be a single "API Server URL" field whose description
claimed it drove market-data streaming. After ccxt became the default source that was
simply false, and a user had no way to see which source was serving the panes or to add
one deliberately while in the app.

- **New "Market Data" group.** *Source* names what is serving the panes — `Local ccxt
  (default)`, `CoinWatch gateway`, or `Custom feed · <id>` — with the one-line
  explanation, and states plainly when `FINTER_MARKET_SOURCE` is overriding the stored
  choice. *Local transport* offers `WebSocket (default)` and `REST polling` and says when
  `FINTER_MARKET_TRANSPORT` is pinning one. *External sources* starts empty with a note
  that data already comes from the venues; each added source is one row with its URL,
  `Authorization: <redacted>` for any header, a *Use* action and *Remove*. *Add data
  source* is an inline form (the same show/hide pattern as the AI provider editor) for a
  CoinWatch gateway or a custom feed.
- **Backend Service** keeps the API Server URL but now says what it is for: sign-in,
  cloud sync and account features. It feeds market data only through the gateway source.
- **Precedence: env > settings file > default** (`local`, `ws`), documented in the page
  and the README. The choice is stored as `marketSource` / `marketTransport` in the
  shared settings record, which is where the web client can see it too.
- **No restart.** `local_market::configured_source()` and `pro_stream::Transport::configured()`
  were read-once `OnceLock`s. They now read a shared preference
  (`local_market::source_preference` / `transport_preference`) seeded from the settings
  record at load and updated on every commit, so the catalog, the empty-state predicates
  and the next bridge start follow a change immediately. `BridgeConfig::market_route`
  resolves `Auto` through that preference.
- **`feeds.json` is editable from the app.** `feed_sources` gained `add_feed`,
  `remove_feed` and `reload`; the registry is a swappable `Arc` snapshot, so a running
  feed keeps the list it started with while the next bridge sees the new one. Writes are
  read-modify-write of the whole document through a temp file (0600) and a rename: they
  preserve every feed and unknown key FinTer does not own, refuse to overwrite a file
  that does not parse, and validate with the same rules the registry applies so the form
  reports the registry's own reason. Header values are written but never logged or
  rendered. Removing the selected feed resets the source to `local` and says so.

Verified: pure unit tests (precedence matrix for source and transport, settings
normalisation and defaults, `feeds.json` add → reload → remove → reload through
`FINTER_FEEDS_FILE`, unknown-key preservation, rejected form leaves the file untouched,
header redaction, selected-feed removal). Not verified: the page was **not** visually
inspected — this environment has no display — so spacing, wrapping and the inline form's
focus behaviour are unproven, as is the commit → save round trip through the backend
record (only its serde shape is tested).

## A socket channel that cannot hold its data now degrades alone

Review of the socket path found two defects the unit tests could not see. Both are
fixed, and the fix is verified through `Bridge::start` rather than through an internal
helper.

- **Per-channel supervision.** `src/data/pro_stream.rs` used to carry one health
  counter for the pane: after three book failures the *whole* pane was handed to the
  REST pollers, so a bad book took a working tape and ticker down with it. Each of the
  four channels now runs in its own task with its own client, its own
  `ChannelHealth`, and its own route (`ChannelRoute::{Socket,Rest}`); only the failing
  channel is handed to `local_feed::poll_channel`, the other three keep streaming.
- **`ChecksumError` and `InvalidNonce` are resync signals, not failures.** ccxt
  documents both as "call `watchOrderBook` again". The channel drops *its* client and
  resubscribes without touching the failure streak. Because a channel can flap
  (publish one book per resubscribe, measured on OKX `SOL/USDT`: one cycle every six
  seconds, 2 books in 25 s), resubscribes are also budgeted over the channel's
  lifetime (`MAX_LIFETIME_RESYNCS = 8`), after which that channel is polled.
- **The REST handoff was poisoned by the socket provider.** ccxt fills its market map
  *before* `load_markets` finishes, so a task cancelled mid-load left a client whose
  next `load_markets(false)` returned that half-filled map instantly — every poller in
  the handoff failed with `BINANCE (spot) returned no markets` in microseconds for the
  rest of the process, while a fresh process worked. `local_market::ensure_markets`
  now forces one real reload when a load yields no markets and *evicts* the client if
  that also comes back empty, so the next request builds a fresh one.
- **The book is subscribed at the venue's default depth.** Venues accept a fixed depth
  menu (Bybit spot: 1/50/200/1000, Kraken: 10/25/100/500/1000) and `ccxt-pro` validates
  it by *panicking*, not by returning an error, so the requested depth killed the book
  task before it could fall back. The socket now always asks for the venue's own book
  and trims to `orderbook_depth` locally; the REST poller still honours the depth
  exactly.
- **Two smaller hardening steps.** A one-sided book is dropped instead of published
  (venues push a partial snapshot on subscribe), and a `watch_*` call that panics is
  converted into an ordinary channel failure, so a crate panic can never leave a pane
  with a socket that silently delivers nothing.

Measured through `Bridge::start`, 25 s per venue, default transport (`ws`), all four
channels subscribed:

| Venue | ticks | trades | books | candle batches | book route |
| --- | --- | --- | --- | --- | --- |
| binance `BTC/USDT` | 9 | 731 | 5 | 5 | REST poll (deliberate) |
| bybit `ETH/USDT` | 29 | 55 | 182 | 9 | socket |
| okx `SOL/USDT` | 72 | 3 | 2 | 3 | socket, flapping → REST after 75 s |
| kraken `BTC/USD` | 14 | 24 | 105 | 14 | socket |
| binanceusdm `BTC/USDT:USDT` | 10 | 857 | 11 | 34 | REST poll (deliberate) |

A 75 s run of the same probe on OKX `SOL/USDT` shows the budget working: six
resubscribes, then `polling orderbook over REST for OKX SOL/USDT (1m) only`, with
`ticks=314 trades=215 books=16 candles=26`. `FINTER_MARKET_TRANSPORT=rest`, 25 s per
venue, delivers on every channel too (binance 4/172/7/4, bybit 5/104/10/5, okx
5/272/10/5, kraken 4/117/5/3, binanceusdm 6/494/11/5).

Not verified: the other four catalog venues' sockets (krakenfutures, bitget,
hyperliquid, binancecoinm), and the GPUI panes themselves.

## Live market data is subscribed over the venue's socket, and ccxt is the default source

Two gaps in the previous change. Market data was only polled: the `ccxt` crate has no
`watch_*` surface at all, the socket venues live in a separate crate (`ccxt-pro`), and
the build never depended on it. And `auto` still preferred a configured CoinWatch
origin, so a signed-in build only reached ccxt after the relay refused.

- **`ccxt-pro 4.5.88`** is now a dependency, enabled per venue through the same
  `exchange-*` features (`exchange-binance` → `ccxt-pro/binance`). Both crates share
  `ccxt-base 4.5.90`, so the unified `Ticker` / `OrderBook` / `Trade` / `OHLCV` types
  used by the socket path are literally the same types the REST path maps — no
  conversion layer, no duplicate definitions.
- **`src/data/pro_stream.rs`** is the socket provider. Per channel it loops
  `watch_ticker` / `watch_order_book` / `watch_trades` / `watch_ohlcv` — each call
  resolves with the next update, so the loop *is* the stream — and fills the bridge's
  existing broadcast senders, replay caches and `TradeStore` mark price through the
  same publish helpers the custom-feed provider uses. Trades are de-duplicated by
  `trade_id` with the same bounded identity set the pollers use. One cached client per
  (venue, account type, channel): the typed `watch_*` methods take `&mut self` and wait
  for the next update, so sharing one client between four loops would serialise them.
  Cancellation is the bridge's existing token.
- **Falling back is normal.** A venue with no socket adapter in this build, a client
  that cannot be created, or a channel that fails three times in a row (bounded, with
  backoff, one warning) hands the whole pane to the REST pollers in
  `src/data/local_feed.rs`. There is no upgrade path back. `FINTER_MARKET_TRANSPORT=rest`
  forces polling; `ws` asks for the socket and keeps REST where the build has none.
- **`auto` is now the venue, always.** `MarketSource::resolve` no longer takes "is a
  backend configured?": `auto` and `local` both mean ccxt (socket when available, REST
  otherwise), whatever the backend settings say. `FINTER_MARKET_SOURCE=gateway` still
  selects the gateway, `feed:<id>` a declared feed, and the relay-cutoff handoff stays
  as a safety net for a forced gateway. One consequence: a signed-in build now builds
  its symbol catalog from `load_markets` instead of `/api/v1/symbols`, and its
  empty-state predicates treat the venue as the source.
- **Chart history and the catalog stay REST** (`fetch_ohlcv` paging, `load_markets`):
  a socket carries only the forming candle.

Two things the live probe changed in the code:

- **Worker stack size.** Tokio's default 2 MiB worker stack overflows inside the
  generated `watch_*` state machines — measured as an immediate abort of the worker on
  the first socket subscription. `client::tokio_runtime()` now builds its workers with
  8 MiB stacks.
- **Order-book depth is applied locally.** Asking Binance for a limited book subscribes
  to its truncated-depth stream, and ccxt validates a checksum computed over the full
  book against those few levels, so every subscription died with `ChecksumError`. The
  provider asks for the venue's default book and truncates to `orderbook_depth` before
  publishing.

Measured cost of the new crate (`cargo check`, 9 venues, warm `ccxt-base`): `ccxt`
alone recompiles in 41.9 s with an 861 MiB peak rustc RSS; `ccxt-pro` for the same nine
venues takes 61.9 s total (≈50 s of it `ccxt-pro`) with a 1206 MiB peak. Every catalog
venue therefore gets a socket; nothing was left on REST-only for memory reasons.

What a reviewer should know: the gateway, custom-feed and REST paths are untouched,
the wire structs are unchanged, and nothing on the socket path is metered or
authenticated. Verified live against Binance spot (`BTC/USDT`): the four channels
delivered 11 ticks, 60 trades, 7 books and 8 candle batches in 25 s over the socket,
and `FINTER_MARKET_TRANSPORT=rest` delivered 6 ticks, 301 trades, 12 books and 6 candle
batches over the same 25 s window. Not verified: every other venue's socket adapter,
a live 503 from the CoinWatch relay, and the GPUI panes themselves.


## A switched-off relay degrades to the venue instead of leaving the panes empty

CoinWatch can stop relaying realtime market data while the backend origin stays
configured. `BridgeConfig::market_route` picked the gateway whenever a pane had an
origin, so a signed-in build kept reconnecting to a relay that answers HTTP `503`
`{"error":"realtime_relay_disabled"}` and every market pane stayed empty.

The gateway transport now recognises the cutoff and degrades in place:

- **WebSocket:** a handshake refused with `503`, `410` or `404` is treated as "relay
  unavailable" whatever the body says (the status comes from tungstenite's stored
  handshake response).
- **REST:** `fetch_ohlcv_history` and `fetch_ticker_snapshot` treat those statuses, or a
  body carrying `"error":"realtime_relay_disabled"`, the same way and answer that one
  request from the venue, so the chart and ticker fill instead of erroring.
- **Sticky, process-wide:** the first detection sets an `AtomicBool` that only a
  restart clears. `market_route()` then returns `Local` for an `auto` source, so panes
  created later never touch the relay; an explicit `FINTER_MARKET_SOURCE=gateway` still
  means gateway, and a declared feed is untouched. A build with no origin already
  routed local and behaves exactly as before.
- **One warning, one handover:** the first pane to notice logs a single `warn` saying
  market data fell back to the venue through ccxt and why; the others log at `debug`.
  Each bridge hands its own broadcast senders and replay caches to
  `local_feed::supervise` once and never reconnects to the relay — nothing downstream
  can tell the source changed, because it is the same channels and the same caches.

What a reviewer should know: the gateway transport, the ccxt path and the wire shapes
are unchanged; only the route decision gained the flag. `CreditStore` is untouched on
the fallback, since the venue request is not a CoinWatch request.

Not verified: a real `503` from the deployed relay (CI has no network and the tests
are pure classification/routing checks), and the GPUI panes were not visually
inspected while the handover happens.

## A feed is a market-data source of its own, not a missing backend

Feed mode inherited two gateway-era assumptions. With no backend configured, the
exchange catalog's `fetch_exchanges` treated the empty API origin as a failure and
set `fetch_failed`, so Home and the Dashboard raised the guest toast "No data could
be fetched from the configured API service" while the feed was serving every pane.
And `fetch_symbols` only reached ccxt `load_markets` in local mode, so a feed-only
guest silently fell back to the compiled symbol lists and lost symbol search.

`src/data/local_market.rs` now answers two honest questions instead of reusing
`is_local()`, which conflated "ccxt" with "not the gateway": `backend_expected()` is
true only for the gateway route, and `venue_catalog_available()` is true for local
ccxt polling *and* a declared feed — both address venues directly, so both build the
catalog from `load_markets`. The gateway route is unchanged: `/api/v1/exchanges` and
`/api/v1/symbols` as before, and every real gateway error still sets `fetch_failed`.

The guest banner now fires for `market_data_problem(route, backend_configured,
gateway_failed)` — no source at all, or a backend that was expected and could not be
reached. A working local or feed source never nags; the two existing messages and
the one-time-per-session behaviour are unchanged. `is_local()` was removed so no
future caller can repeat the conflation.

Live feeds and venue catalogs are not exercised by CI; the new tests are pure
predicate matrices over `MarketSource`/`MarketRoute`, and the GPUI banner itself was
not visually verified.

## Market data comes from the venue, so Guest Mode no longer needs a backend

Every market pane used to read through the CoinWatch gateway even though the ccxt
adapter for every catalog venue was already compiled in. A build with no backend
therefore rendered "No API service URL configured" in the chart, ticker, tape and
order-book panes, and an empty symbol picker in the watchlist and trade desk.
Market data now comes straight from the venue through ccxt
(`src/data/local_market.rs`), with the gateway kept as a fully working, forceable
fallback (`src/data/bridge.rs` is still the single seam every pane subscribes
through).

`FINTER_MARKET_SOURCE` picks the source: `auto` (default) uses the gateway when the
pane has an API origin to talk to and ccxt otherwise, `local` always uses ccxt,
`gateway` always uses CoinWatch. `auto` reads the pane's own gateway URL rather
than process state, so an explicit endpoint always routes to that endpoint and no
test or tool can change the decision from the outside. New variables `FINTER_LOCAL_TICKER_MS`,
`FINTER_LOCAL_ORDERBOOK_MS`, `FINTER_LOCAL_TRADES_MS` and `FINTER_LOCAL_KLINE_MS`
override the local poll intervals (defaults 4 s / 2 s / 2 s / 4 s).

What a reviewer should know:

- **Local mode does not meter credits.** No CoinWatch request is made for candles,
  tickers, depth, trades or the symbol catalog, so `CreditStore` is never touched
  and no credits are spent on market data. News and market-cap panes still talk to
  the backend and keep their "configure an API endpoint" empty states.
- **It is REST polling, not a socket.** This ccxt release has no `watch_*` API, so
  freshness is bounded by the poll intervals above. Two panes on the same pair run
  two pollers (each pane owns its bridge) but share one cached ccxt client per
  venue account, and therefore one rate limiter.
- **The catalog comes from `load_markets`.** In local mode the watchlist and trade
  desk symbol lists are built from ccxt markets instead of `/api/v1/symbols`, with
  the built-in fallback lists kept for cold start and for a venue that cannot be
  reached.
- **The tape de-duplicates by trade id.** Polling re-reads the most recent fills on
  every interval; each fill is printed once.
- **Nothing changed on the wire.** `UnifiedTick`, `OrderBook`, `OhlcvCandle` and
  `SymbolInfo` keep their shapes, and the gateway path behaves exactly as before
  when it is selected.

Live venue requests are not exercised by CI: the tests are pure functions over
fabricated market data. During development the fetchers were run against Binance
spot / USDⓈ-M / COIN-M, Bybit, OKX, Kraken, Kraken Futures, Bitget and Hyperliquid
from a throwaway example (deleted before the commit), which is how the venue page
capping described above was found. The GPUI panes themselves were not visually
verified in that environment.

## Any endpoint that speaks FinTer's feed shape is now a market-data source

The market-data seam used to have two sources: the CoinWatch gateway and ccxt
polling. It now accepts a third — a declared *custom feed* that speaks FinTer's own
frame contract, so an aggregator, a strategy runner or a recorded replay can drive
every pane without FinTer knowing what is behind it. The ccxt and gateway paths are
unchanged.

Declare feeds in `~/.config/finter/feeds.json` (or `FINTER_FEEDS_FILE`) and select
one with `FINTER_MARKET_SOURCE=feed:<id>`; a bare `feed` uses the file's `default`.
`src/data/feed_sources.rs` validates the declaration (slug ids, unique, `ws`/`rest`
kind, matching URL scheme, non-empty channel subset, clamped `poll_ms`, REST
templates that may interpolate `{exchange}`, `{symbol}`, `{timeframe}` and
`{limit}`), skipping a bad entry with a logged reason instead of failing. A missing
or unparseable file means no feeds, logged once. Header values are secrets: they are
excluded from every log line and from `Debug` output.

`src/data/feed_stream.rs` runs the provider. A `ws` feed gets
`{"op":"hello","client":"finter","version":..}` and one
`{"op":"sub","channel":..,"exchange":..,"symbol":..,"timeframe":..,"limit":..}` per
channel the pane needs, reconnects with the local pollers' bounded backoff, warns
after 30 s of silence, and cancels through the bridge's existing `CancellationToken`.
A `rest` feed polls each configured channel template on its own cadence. Either way
the frames are the shapes the panes already consume — `UnifiedTick`, `OrderBook`,
`OhlcvCandle` — behind the documented envelope, and they fill the same broadcast
senders, so nothing downstream changed. Sequenced frames are gap-checked with the
gateway's rule: a gap drops deltas until the next snapshot and sends
`{"op":"resync","channel":..}`. Snapshots replace, deltas merge, trades de-duplicate
by `trade_id`, and a body that omits `exchange`/`symbol` is labelled from the pane's
subscription instead of being dropped.

What a reviewer should know:

- **Untrusted numbers.** Every price and size from a feed is validated: non-finite
  or non-positive prices, negative quantities and unparseable candles are dropped,
  books are capped at 1000 levels per side, frames above 1 MiB are refused, and
  unknown channels are ignored. A hostile feed can mislead you about prices; it
  cannot panic the terminal or allocate without bound.
- **Feeds are not metered.** Like the ccxt path, a feed makes no CoinWatch request,
  so `CreditStore` is never touched for market data.
- **History needs a template.** `fetch_ohlcv_history` uses the feed's `rest.ohlcv`;
  without one the chart shows *"feed &lt;id&gt; has no ohlcv history endpoint —
  configure rest.ohlcv or use FINTER_MARKET_SOURCE=local"* rather than a spinner.
- **The catalog still comes from the venue, not the feed.** A feed is a transport, not
  a market list, so the symbol pickers build their lists from ccxt `load_markets`
  (local *and* feed mode), from the gateway's `/api/v1/symbols` when a backend serves
  the catalog, and from the built-in fallback lists otherwise.

Live third-party feeds are not exercised by CI: the tests are pure functions over
literal frames and declarations, with `FINTER_FEEDS_FILE` pointed at a temporary
path so no test touches the real config directory. The GPUI panes were not visually
verified against a live feed.

## The crosshair tag covers rail labels instead of deleting them

With the crosshair active, price labels and badges on the right Y-axis rail
disappeared wherever the cursor's tag landed: the rail reserved vertical slots in
priority order and the crosshair claimed its band first, so any label or pill
that collided with it was skipped instead of drawn — leaving a hole exactly where
the pointer was. The crosshair is now an overlay
(`YAxisTagLayout::reserve_overlay`): it claims no slot, so the label under the
cursor is still painted and the tag simply covers it, the way a shadow would.
Moving the crosshair away no longer changes which labels exist.

Mutual avoidance among the other rail tags is unchanged: the live price and its
countdown, liquidation/position/order pills, alerts and axis price labels still
skip colliding neighbours. The tag itself is unchanged in size, colour and
position, and it still paints dead last so it wins whenever it covers the
live-price badge.

## The Market Cap header band is centred, not top-pinned

The Market Cap pane's global header (`MCap`, `24h Vol`, `BTC Dom` and the
`TREEMAP`/`TABLE` switcher) now sits on the vertical centre of its band instead
of hugging the top edge, where it left all of the band's slack below the text.
The band was a column wrapper with a fixed 32px (26px compact) height, 4px
vertical padding and no vertical justification, so its one row started at the
top padding edge. The wrapper is gone: the row itself is the band — fixed
height, `items_center()`, no vertical padding — so centring holds by
construction at both height modes. Everything else about the header is
unchanged: metrics left, switcher right, the narrow (280px) and `BTC Dom`
(470px) thresholds, the compact band trigger (below 300px wide or 120px tall),
colours, type sizes, the bottom border, the table, the heatmap and the empty
state.

## One catalog id is one venue: Binance is spot-only, COIN-M is its own venue, and the desk speaks BID/ASK

The product contract now treats a catalog id as a venue. Binance's families were
split into three catalog ids, so `binance` advertises **spot only** and never
futures; `binanceusdm` keeps USD-M Futures and USD-M Dated Futures, and the new
`binancecoinm` carries **COIN-M Perpetual** and **COIN-M Dated Futures** (both
live-only — CHD publishes no COIN-M replay venue, so replay keeps reporting
`unsupported`). `binancecoinm` is now in the default feature set, the default
venue registry and the fallback catalog, with COIN-M symbols
(`BTC/USD:BTC`, …) and the display name `Binance COIN-M Futures`; before this
change the binary could not open the venue at all. A product that has its own
catalog id is never advertised by a sibling venue: `binance` cannot resolve,
infer or select a futures product anywhere, and `exchangeAdapterId` is the id
itself again instead of multiplexing `binance` + USD-M/COIN-M.

The settings `Type` section follows the matrix, so `binance` lists exactly
`Spot` and `Spot (margin)` (positions gets no `Type` section there, because spot
has no positions), while `binanceusdm` and `binancecoinm` each list one
`Futures` entry naming their own product families. A pane saved as `binance` +
`futures` by an older build is no longer valid: it falls back to the venue's
first advertised product (spot) and the trade desk prints one line saying so
(`Type saved as futures; Binance does not offer it. Showing Spot.`) instead of
silently continuing on futures. **Your layout file is not rewritten** — pick a
`Type` the venue trades in the pane's module settings to clear the note. The
same fallback applies to any saved selection a venue stops advertising
(`binancecoinm` + `spot` → its futures desk). Sibling `binance` panes whose
catalog rows are derivative-shaped (`BTC/USDT:USDT`, `BTC/USD:BTC`) are still
classified as derivatives, so a spot desk is never handed one.

The trade desk lost its glyph icons: the order toast, the live/paper mode pill,
the price-direction marker and both action buttons are plain text plus colour.
The two action buttons are now **ASK** (left, bullish) and **BID** (right,
bearish) for every trade type and mode — spot, margin, futures, paper and live —
with no width-dependent labels. **ASK buys at the ask** (the existing
`Side::Long` path) and **BID sells into the bid** (the existing `Side::Short`
path); each button's hover text spells the mapping out (`Buy at ask`,
`Sell at bid`). Order placement is unchanged: the live/paper API-key check, the
spot-can-only-sell-a-holding guard (`can_execute_sell`), the disabled state and
the paper/live execution path are all untouched.

## Module names in text, and a desk that trades the pane's product

Module-type components no longer carry icons. The empty-pane selector, the
`Module Type` menu and the module list name modules in text only: the selector's
32px icon tile and the 13px icon in its compact list are gone, and the
hardcoded twelve-entry array that fed them is deleted. That array was a fourth
copy of the module list and had already drifted — it had no `agent`, `alerts` or
`history`, so those modules could not be added from an empty pane. The selector
now renders `products::PANE_MODULES`, and the one-line descriptions moved next
to the module list (`ModuleKind::description`, `PaneModule::description`) instead
of living in a parallel array. Every advertised module, AI Agent included, is
selectable from an empty pane; sidebar, title-bar and panel-toolbar icons are
unchanged.

Venues are named by the product contract, not by their adapter id. The pane
title, the settings `Exchange` list and the trade desk read `Binance` and
`Binance USD-M Futures` where they used to print `BINANCE` and `BINANCEUSDM`
(a venue outside the catalog keeps its own spelling, capitalised). The trade
desk's header names the venue **and** the product it is trading —
`Binance · USD-M Futures`, `Kraken · Spot` — from
`products::ExchangeProduct::label`, so a USD-M perpetual and a COIN-M contract
never read the same. `DeskMarket::label`'s generic `SPOT`/`MARGIN`/`FUTURES`
strings are gone; the persisted `spot`/`margin`/`futures` names are unchanged.

The desk's product is the **pane's** product: it is the `market_type` the
settings `Type` section writes, and the desk has no product switch of its own
any more. The old `MARKET` chip row built its chips from the exchange alone, so
a `binance` + `spot` pane rendered a `FUTURES` chip and could jump to a futures
symbol; it is now a read-only `VENUE` line. Symbol choice is filtered by product
(`trade_store::symbols_for_market` / `symbol_for_market` /
`desk_market_for_symbol`, the same rule the settings `Symbol` menu uses), so
switching venue or restoring a pane never resolves `BTC/USDT:USDT` for a spot
desk, and a saved symbol from another product is repaired rather than traded.
When the venue does not trade the pane's product, or its loaded catalog has no
symbol in it, the desk shows an empty state that says so instead of substituting
another product's market. The compiled symbol fallback types every symbol
`spot`, so derivative-shaped rows (`BTC/USDC:USDC`, `BTC/USD-250926`) are
classified by shape.

## The Agent is a pane module again

The workspace Agent is a normal pane module again, and the floating workspace
Agent is gone. The `agent` module is part of the single pane-module list
(`products::PANE_MODULES`), so it appears in the pane settings `Module Type`
section, in the empty-pane module grid and in the agent-facing `module_types`
inventory as **AI Agent**; there is no second hardcoded list. Saved layouts that
spell the module `ai` or `assistant` still load, and legacy layouts keep their
agent panes instead of migrating them to empty placeholders.

Each pane owns one conversation. The gear menu's **Conversations** section reads
and writes that pane only: **New conversation**, the saved conversations with the
current one checked, and loading a saved one happens without touching the other
agent panes on the dashboard. Conversations continue to persist through
`data::agent`.

The layout rules from before the removal apply again: a dashboard keeps at most
one agent pane, the agent cannot close, replace or swap the pane that is hosting
it while it is the only one, and `set_layout`/`apply_preset` re-attach the
caller's agent pane instead of dropping it. Presets stay market-only, so a new
dashboard does not gain an AI pane unless you add one.

Context delivery moved with the surface. Every agent pane now receives the same
workspace snapshot (the pane catalog, terminal state and per-dashboard market
data) on each refresh tick, and each dashboard's grid retains the latest snapshot
so a pane created between ticks starts with it. Panes also report the dashboard
and pane hosting the conversation, so a `ui` or `terminal` directive that omits
its target addresses the dashboard the conversation lives in rather than
whichever dashboard is under the cursor. Guest mode, layouts, feeds, the keyring
and the updater are unchanged.

## Product family in the pane settings menu

The pane settings menu (the gear in a pane title bar) used to offer only
`Exchange` and `Symbol`; which product family a pane ran on was inferred and
never visible or choosable. It now has a `Type` section between them for the
modules whose data depends on the product family — chart, ticker, order book,
trade tape, trade desk, positions, watchlist and replay. The menu structure,
order and styling are unchanged: the section reuses the same separators, labels
and checked items as every other group.

Entries are generated, not written down: `src/data/product_menu.rs` turns the
venue's advertised products into desk selections and drops everything the
module capability matrix reports `Unsupported`, so a spot-only venue shows no
`positions` type and a venue that advertises one product shows one entry. When
nothing is usable the section is omitted rather than faked. Selecting an entry
writes the existing `market_type` config key, so persisted `spot`, `margin` and
`futures` values keep round-tripping; a value FinTer does not recognise now
falls back to the pane's market inference instead of silently becoming spot.

Labels are the catalog's own product names. A `market_type` selection can cover
several advertised products (exchange × product is many-to-one for `futures`),
so a collapsed entry shows every product plus the selection it persists —
`USD-M Futures + COIN-M Futures (futures)`, `Spot (margin)`. Products the replay
path cannot serve stay selectable but are marked `(live only)` in the item text.

Asset class follows the contract's optional `assetClass` field: `products::AssetClass`
mirrors `ASSET_CLASSES` (`crypto`, `equity`, `commodity`, `fx`, `index`, crypto
when absent) and a family the catalog marks as TradFi is prefixed in the item
text — `Equity · Perpetual` — so it is distinguishable from a crypto family.
The class is never inferred from a ticker: `AAPLB`, `XAAPL`, `RAAPL` and `TSLAX`
are venue branding that changes. `EXCHANGE_MARKETS` currently marks no family
(it deliberately withholds the field where a family mixes crypto with tokenized
equities, since one family-level value cannot describe it), so today every entry
still reads as crypto; `MarketInfo` carries the wire field for when one does.
`product_menu::entry_label` is the single place the prefix is applied.

The module list itself is now one list,
`products::PANE_MODULES`: every `ModuleKind` (chart, ticker, order book, trades,
watchlist, positions, trade desk, market cap, alerts, history) plus the three
product-agnostic modules (newsfeed, fear and greed, time). The agent-facing
`module_types` inventory derives from it too, so adding a module is one entry
rather than two arrays. The chart's candle rendering group is now labelled
`Chart Type` so it is not confused with the new product `Type`.

Chart, ticker, order book, trade tape and trade-desk panes also rebuild their
feed when the selection changes; before, only exchange, symbol, timeframe or
size did, so a `market_type` change waited for an unrelated edit.

## One product taxonomy for exchanges

FinTer answered "which exchange provides which product" in three disagreeing
places: the CoinWatch contract, `MarketType::available_for_exchange`, and the
gateway registry's `DEFAULT_MARKETS_*` tables. `src/data/products.rs` is now the
single answer, and it separates four axes that used to be one enum:

| Axis | Type | Values |
| --- | --- | --- |
| Product / instrument | `products::MarketType` | `spot`, `swap` (perpetual), `future` (dated) |
| Account / margin mode | `products::AccountMode` | `cash`, `margin` |
| Execution mode | `trade_store::TradingMode` | paper, live |
| Venue adapter | `products::exchange_adapter_id` | ccxt class per product (`binance` + `swap` → `binanceusdm`) |

The product table mirrors `EXCHANGE_MARKETS` in
`realtime-ondemand/packages/contracts/src/exchanges.ts` exactly — eight ids, the
same products, labels and `history` flags — and `src/data/products.rs`'s tests
pin it to that contract fixture, including `exchangeAdapterId` parity for the
Binance family. `/api/v1/exchanges` stays the runtime source; the compiled table
is only the fallback, and it now converts into `MarketInfo` in one place.

The desk's market selector (`trade_store::DeskMarket`, formerly
`trade_store::MarketType`) is derived from that table: one selection per
advertised product plus `MARGIN` where the venue exposes a margin account. Its
persisted lowercase names are unchanged. A capability matrix
(`products::ModuleKind` / `ModuleSupport`) answers which pane modules can serve a
product — chart, order book, trade tape, ticker, watchlist, market cap,
execution, positions, alerts, history/replay — so panels query it instead of
guessing. Spot has no positions, and products the catalog marks `history: false`
report `LiveOnly`, so replay degrades honestly instead of replaying COIN-M as
USD-M.

**Removed inventions:**

- `MARGIN` as a catalog product everywhere. Margin remains an explicit account
  mode for order placement and balance lookups (`src/data/exchange_balance.rs`,
  `src/data/agent.rs`), offered only for the venues that expose a margin account
  (binance, bitget, bybit, kraken, okx) — the same set as before.
- `MARGIN` for venues outside the catalog. Third-party/extra builds (e.g.
  `kucoin`) previously got `[Spot, Margin]` from a catch-all arm; they now get
  `[Spot]`, the gateway's own default product, and nothing invented.
- `FUTURES` for venues the contract does not advertise as derivatives (bitget,
  kraken gained a phantom futures entry before). A venue's desk selections now
  come only from its advertised products.
- The duplicated per-venue tables: `MarketType::available_for_exchange`, the
  `DEFAULT_MARKETS_*` block and `display_label` in `src/data/gateway_registry.rs`,
  and the ad-hoc one-product inference in `ApiClient::list_markets`. Product
  inference (`inferMarketType`) now has one implementation, used by both the pane
  resolver and the bridge.

Market-data requests keep the same `type` value they produced before for every
product the catalog advertises; `DeskMarket::product` reproduces the old
`catalog_type` mapping (including keeping the desk's `FUTURES` selection on
`swap` unless the symbol names a dated or COIN-M contract). Two fallbacks that
the catalog never reaches changed shape: `binancecoinm` now reports its COIN-M
future (instead of a phantom spot market), and a venue with no product contract
reports `spot` with `history: false`.

## Embedded font subset and dead-code removal

The binary used to embed all 96 JetBrains Mono Nerd Font faces (223 MB of
assets). The app only ever selects the `JetBrainsMono Nerd Font` family, at the
Regular, Medium, SemiBold and Bold weights, so the embedded set is now those
eight faces — upright and italic — at about 20 MB. The other 88 files (the
`Mono`/`Propo` metrics variants, the no-ligature `NL` set, and the unused
ExtraLight/ExtraBold/Thin weights) were removed. `src/assets.rs` now lists each
embedded face explicitly, so adding one is a deliberate act rather than a side
effect of a folder glob. The italic faces are kept because the assistant panel
renders markdown emphasis and link URIs in italic. On-screen type is otherwise
unchanged, and `assets/JetBrainsMono/OFL.txt` plus its `README.md` stay in place
for attribution.

The unused `itertools` dependency was dropped. Dead code hidden behind
`#[allow(dead_code)]` was removed where nothing could reach it: two unreferenced
dashboard content helpers, an unused settings change callback, the sidebar's
never-read `label` field and its unused `OVERLAY_TOOLS` table, and the
watchlist's never-read `WatchlistFilter` state. Two suppressions remain, each
with a comment explaining why the item is kept.

## Chart type scale

Chart content now matches the pane title bar at 12 px. The OHLC legend, volume
and indicator legends, axis labels, crosshair price/time pills, and in-pane
chart settings read at 12 px on typical panes instead of 9.5-11 px, growing to
at most 14 px on large panes. The OHLC legend wraps at the pane edge rather than
clipping. The Y-axis gutter, pill heights, overlay badge widths, and X-axis tick
spacing scale with the text so price columns do not reflow on a tick.

## Unified toast notifications

Transient feedback now uses one notification pipeline mounted by the window root: price-alert triggers, order-desk results, validation errors, guest-session guidance, credit exhaustion, and update state. The old inline execution-desk toast and the dashboard credit, guest-session, and update banners were removed from the layout.

User settings gate the pipelines: `enableOrderNotifications`, `enableTradeNotifications`, and `enableSystemNotifications` default to enabled when absent. Per-alert `showToast` still gates alert toasts. Feedback that must not be silently lost — direct-action validation errors, sign-in failures, file/dashboard save errors, and credit exhaustion — is always shown regardless of those toggles. The update and credit notices are persistent singletons and reappear after the backing state changes or resets; the guest notice remains dismissible once per session.

## Bottom-right toasts and local notification history

Transient toasts now stack in the bottom-right corner and animate upward as new
ones arrive. The layer stays clear of right- and bottom-anchored sheets, and the
container sizes to its content (newest 10) instead of spanning the viewport.

Every toast is also appended to a local, newest-first notification history: up
to 500 entries, de-duplicated by an optional key, with the newest events kept.
The log is written atomically to
`<config>/finter/notification_history.json` and never leaves the device. Muted
categories still record to history so the log remains a complete audit trail.

The left nav's **Notifications** item opens the history sidebar (count, kind
icon/colour, local timestamp, category/kind tag, and a **Clear** button). The
old placeholder **Feeds** sidebar is gone; the Alerts panel keeps its alarm icon
and is now labelled **Alerts**. Opening either sidebar does not mark or clear
anything.

Installing an update now shows a persistent **Installing vX…** toast with
staged progress (verify → backup → replace, shown as a percentage), which is
replaced by the restart-required or failure toast when the install finishes
(the same applies to auto-install after a download). The Add actions on the AI
Agent and APIs Management settings pages are labelled buttons instead of
icon-only controls with hover-only tooltips, and their empty-state copy uses a
fixed-width column so the button no longer overlaps the last wrapped text line.

## Chart live-candle reconciliation

The candle feed no longer lets a late or partial gateway snapshot replace a bar that is already complete. OHLCV volume is cumulative within a bar, so an update with lower volume, or a flat zero-volume seed for a bar that already has a real range, is ignored; live volume now only grows. This fixes the case where a freshly loaded chart briefly showed correct history and then had its last bars flattened (or snapped back to a stale partial close), leaving a visible break between candles. The "latest" REST snapshot cache also dropped from five minutes to two seconds so it only coalesces panes that open together instead of replaying an in-progress bar long after it closed.

## Footprint chart style removed

The chart Type menu is back to seven candle styles: Solid, Stroke, Up Stroke, Down Stroke, Heikin-Ashi, OHLC, and Area. The footprint renderer, its bid × ask/delta/volume lanes, POC/value-area/imbalance/summary footer, ticks-per-row settings, and the `footprint` live feed and history client have been removed from the desktop app.

Existing layouts still load: `show_footprint` and `footprint` are ignored as unknown keys, and a saved `candle_type: "footprint"` falls back to Solid. The shared gateway `Requirement`/message names remain on the wire for other clients, but FinTer no longer subscribes to the footprint feed. The old footprint entries below are retained as history.

## Locked price scale and chart panning

The legacy chart's Y/price axis is **locked to auto-fit by default**: with no manual range saved, the scale re-fits the visible candles on every pan, zoom, and new candle. Dragging the right price rail scales the Y axis and switches it to manual, and that manual range is what gets saved. The chart body always pans time; only after a price-rail drag does it also pan price vertically. Double-clicking the price rail clears the manual range, re-locks the axis, and returns to auto-fit. A layout saved with `manual_price_range: Some(...)` loads as unlocked/manual; `None` loads locked/auto.

## Drawing move and endpoint drag

Drawings on the legacy chart move as whole objects on both axes once selected: the first drag over an unselected drawing selects it and pans the chart, then a second drag on the selected drawing moves it along time and price together. Horizontal lines follow the price axis, vertical lines follow the time axis, and trendlines, rays, segments, Fibonacci levels, channels, text notes, and long/short position tools translate both points together. While dragging, the chart viewport does not pan, and the moved geometry is persisted to the layout on release (including when the pointer leaves the window mid-drag).

Selecting a drawing reveals its endpoint handles; dragging a handle moves that single anchor point. Alerts, orders, and positions overlays remain read-only.

## Adaptive Y-axis tags

The legacy chart now reserves the right-axis column in priority order (crosshair, live price + countdown, liquidation/position/order pills, then active-before-paused alerts), paints only the pills that win a slot, skips price labels that would collide, caps off-screen alert badges at three per edge with a single `+N` summary, and sizes the axis from price labels only so the countdown never widens it.

## Footprint candle style (historical + live)

The chart Type menu now includes **Footprint**. It renders the restored bid × ask grid (bid volume left in red, ask volume right in green), per-row imbalance stripes, a POC border, VAH/VAL row lines, and a per-bar delta/volume/POC footer. Delta and total-volume-only modes are available, and the Type menu exposes ticks-per-row plus POC, value-area, imbalance, and summary toggles. Each bar lays out as bid lane | narrow candle | ask lane: the bid and ask lanes carry a volume-scaled tint and the candle keeps its wick and body, while POC/VAH/VAL and imbalance markings span the whole cluster; footprint density is now width-based so the three lanes stay readable.

History comes from CoinWatch's metered `GET /api/v1/orderflow/footprint` route for the visible bar range. Requests are debounced, cancelled when the viewport moves, and cached for 60 seconds; live `footprint` snapshots from the gateway overwrite the in-progress bar and are ignored once a bar is closed. When the first request for an uncovered window returns `queued` (and usually `partial`), FinTer renders the bars the response already contains and polls the same window while the server backfills CryptoHFTData trades (3 s, 5 s, 8 s, 12 s, 15 s, then 20 s, up to 10 attempts) instead of caching the transient response. Queued and partial responses are never cached, so history fills in automatically; after the final attempt the chart leaves a note and a viewport change starts a fresh request. Guest sessions, missing API origins, and HTTP 401/402 degrade to candles with a note instead of retrying. Weekly and monthly timeframes are rejected by the backend, so FinTer shows a note and keeps candles. Under `FINTER_CHART_V2` the footprint style falls back to the v2 candle path with a note.

Footprint row size is taken from the pane's exchange tick when available and otherwise falls back to a quantized full-buffer step, and the history key rounds it to six significant digits, so live ticker updates no longer abort and refetch the visible window.

Unknown-aggressor volume is counted in totals but excluded from delta. **Limitation:** historical footprint depth equals CoinWatch's persisted trade window (14 days); older ranges return a partial window, which the chart notes.

## Chart order flow removed

The old order-flow overlay stack was removed from the chart and data layers. The chart no longer renders Delta/CVD sub-panes, a volume profile, L1 best-bid/ask step lines, or a resting-liquidity heatmap, and the **Order flow** toolbar menu and its `V`/`D`/`P`/`H`/`B` shortcuts are gone. The derived `delta`/`profile` gateway subscriptions, the historical L2/L1 book routes, and the raw-trade history replay used only by those overlays were removed with their modules. The footprint candle style above is the restored exception and uses its own history route and live feed.

Existing layout files still load: removed overlay fields are ignored on read, while `show_footprint` and `footprint` are restored with `#[serde(default)]` so layouts written without them keep their defaults. The `schema_version` and price-scale fields are unchanged, so no migration is required.

The standalone **Depth of Market** (order book) and **Time & Sales** (trade tape) panes are unaffected and continue to stream from the gateway's `orderbook` and `trades` subscriptions. The backend `GET /api/v1/trades/history` contract is unchanged; the desktop client no longer calls it.

## Chart controls moved to the pane title bar

Chart features no longer use the 34 px in-chart toolbar or the old in-chart indicator/color popovers. Each chart pane now shows four separate controls next to the timeframe buttons: **Type**, **Indicators**, **Drawings**, and **View**. The Type, Drawings, and View controls are dropdown menus; **Indicators** and **Drawing color** open transient floating OS windows bound to that pane.

The indicator window manages active studies, parameter editing with inline validation, visibility, removal, and adding new studies. The drawing-colour window owns the HSV square, hue strip, hex preview, and a single compact palette grid; the chosen colour applies to new drawings and updates the Drawings menu swatch. `I` opens the indicator window, and the existing `G`/`F`/`L` chart shortcuts continue to work, including on the opt-in `FINTER_CHART_V2` path.

The four title-bar triggers keep their full names in the tooltip and menu but use short labels on the bar (for example `Solid`, `Heikin`), and indicator category tags are neutral chips: colour stays reserved for market direction, armed tools and alerts.

Every chart-pane dropdown — Type, Drawings, View, the compact timeframe selector, and the extra-timeframe menu — opens directly below the button that triggered it, right-aligned to that button and drawing leftwards. The menu overlays the chart body inside the pane instead of flipping up over the title bar, out of the module, or spilling over the pane actions on the right.

Existing chart layout files still load unchanged. `library_geometry` remains in the layout model for compatibility but is no longer written or used by the chart panel.

## Blank-time axis labels and crosshair

The legacy chart now keeps drawing time-axis labels across the blank past/future regions of the plot, using the selected timeframe (`1M` steps calendar months). Labels keep the existing tick style and are clamped inside the plot, so the axis does not stop at the first or last loaded candle; no synthetic candles are drawn.

The crosshair also travels across the whole plot into candle slots that have not been formed or loaded yet. In blank space it keeps drawing the hairlines and price badge and shows the slot's extrapolated timestamp in the existing X-axis timestamp pill. The OHLC legend continues to fall back to the newest candle, and the candle series itself is unchanged: panning still stops with two candles visible at the oldest/newest edge. The v2 engine already behaved this way.

## Chart axis drag (legacy renderer)

The default legacy `CandlestickChart` now supports the same axis-rail interaction as the opt-in v2 engine. Hovering the price rail shows a row-resize cursor and dragging it scales the Y range around the price under the pointer (up shrinks, down expands); hovering the time rail shows a column-resize cursor and dragging it widens or narrows the visible span around the time under the pointer (right widens, left narrows). Both drags use a 2 px dead-zone.

The price range is stored in the existing `ChartLayout.manual_price_range` field and restored on load, so a manual scale survives restarts. Double-clicking the price rail returns the chart to auto-fit and persists that reset; double-clicking the time rail restores the default zoom and pins the view to the newest candles. Wheel zoom and trackpad pan are unchanged.

## Chart core (experimental, opt-in)

A scene-based chart engine now lives in `gpui-component-patched/src/chart/{core,scene,charts,elements,theme}.rs` and is selected with `FINTER_CHART_V2` (unset by default). The legacy `CandlestickChart` path remains the default and keeps drawings, alerts, positions/orders, indicators, volume, and history paging. The v2 path currently renders candles, volume, axes, grid, price scale and crosshair only. Layouts persist both the v1 and v2 price-scale fields, and the patch rationale is recorded in `gpui-component-patched/FINTER-PATCHES.md`.

## Release workflow

The included GitHub Actions workflow builds and tests platform binaries. On pushes to `alpha`, `beta`, or matching version tags (`v*`), it runs the `release` job to publish verified binaries to public Backblaze B2 using `scripts/publish_updates.py`.

Alpha/beta builds stage under `<channel>/<sha>/` and update `<channel>/version.json`, pruning obsolete builds. Tagged releases stage under `releases/v<version>/` and update `latest/version.json`. When the optional Linux GPG signing secrets are configured, detached `.asc` signatures are published next to the raw binaries and listed in the `signatures` map of `version.json`.

Publishing is idempotent and self-checking: each file is uploaded with a single `PutObject` (falling back to multipart above 5 GB), then confirmed in the bucket before metadata is written; a file that is already present with the expected size is skipped, and transient storage errors are retried with backoff. The workflow pins the AWS CLI's classic S3 transfer client with reduced concurrency because the CRT transfer client is unreliable against B2. If a publish fails after the build succeeded, re-run it without rebuilding through the **Publish** workflow (`workflow_dispatch`): supply the build run ID, the publishing ref (`refs/heads/alpha`, `refs/heads/beta`, or `refs/tags/v<version>`), and the build commit SHA for branch publishes.

`data.coinwat.ch` must be routed to the B2 bucket. The zone also has a `*.coinwat.ch/*` Mailflare route, which catches every subdomain without a more specific route and makes release paths return the Mailflare 404 page. `infra/releases-redirect` owns the specific `data.coinwat.ch/*` route and redirects release paths to `https://f003.backblazeb2.com/file/coinwatch/`. Check the route if public verification starts returning 404 while `head-object` succeeds.

CI embeds the matching metadata endpoint in each binary automatically from the same public B2 origin used to publish it: `alpha` → `<B2_PUBLIC_BASE_URL>/alpha/version.json`, `beta` → `<B2_PUBLIC_BASE_URL>/beta/version.json`, and `v*` tags → `<B2_PUBLIC_BASE_URL>/latest/version.json`. The host must be the public origin of the bucket, not a domain that has been repurposed for another site. Pull-request builds leave update checks disabled. Local builds can opt in at build or run time with `FINTER_VERSION_URL`.

A `404`/`410` from the metadata URL means that channel has no published build yet. FinTer treats it as "no update" rather than a failed check. Set `FINTER_VERSION_URL` to a URL that serves `version.json` to test a custom update service.

Required GitHub Actions secrets:
- `B2_KEY_ID`: Application key ID.
- `B2_APPLICATION_KEY`: Application key secret.
- `B2_ENDPOINT`: S3 endpoint URL (e.g. `https://s3.us-west-004.backblazeb2.com`).
- `B2_REGION`: Bucket region (e.g. `us-west-004`).
- `B2_BUCKET`: Target B2 bucket name.
- `B2_PUBLIC_BASE_URL`: Public HTTPS origin serving the bucket files.

## Limits

- Supported targets in CI: macOS arm64/x86_64, Windows x86_64, Linux x86_64.
- macOS releases are signed with a Developer ID, hardened at runtime, notarized, and stapled. The `.app`/`.dmg` are distribution artifacts; the standalone `finter` binary remains the updater artifact. Replacing the binary inside a signed `.app` would invalidate its signature, so `.app` users should update by downloading the new signed `.dmg`.
- Windows releases are Authenticode-signed and timestamped. An EV certificate is recommended for immediate SmartScreen reputation.
- Linux AppImage artifacts are not self-updating; the updater replaces the raw `finter` binary, so use the published Linux binary rather than the AppImage. A `.tar.gz` fallback is produced for systems that restrict AppImage/FUSE.
- Updating an executable in a read-only/system install location may fail.
- SHA-256 is not a digital signature and does not protect against a compromised metadata host. Add signed update metadata before enabling public updates at scale.
- Release signing requires the repository secrets documented in [`docs/PLATFORM-SECURITY.md`](docs/PLATFORM-SECURITY.md). Missing credentials produce a warning by default; set the `REQUIRE_SIGNING` repository variable to `true` to make them a hard failure.

## Configuration

- `FINTER_VERSION_URL`: HTTPS URL to compatible `version.json` metadata; unset disables update checking. An explicit value always wins over the user-selected channel.
- `FINTER_BUILD_ID`: optional build identifier used to detect same-version channel updates. Read at compile time, so it is baked into the binary.
- `FINTER_API_URL`: backend API origin for account/API features. Guest mode stays unconfigured; authenticated sessions default to the hosted staging origin.
- `FINTER_REST_URL`: optional origin used instead of `FINTER_API_URL` for the backend's content calls — credits, market cap and news. It is not a market-data gateway and is never read for prices, candles, depth or the tape.
- `FINTER_NEWS_API_URL`: optional news origin; `/api/newsfeed/articles?limit=50` is appended.
- `FINTER_NEWS_WS_URL`: optional news WebSocket URL.
- `FINTER_CAP_URL`: optional market-cap snapshot URL; defaults to `<api-origin>/api/market-caps?limit=50`.
- `FINTER_CAP_WS_URL`: optional market-cap stream URL; defaults to `wss://<api-origin>/ws/market-caps`.
- `FINTER_AI_BASE_URL`, `FINTER_AI_API_KEY`, `FINTER_AI_MODEL`: OpenAI-compatible endpoint, credential and model for the AI Agent pane, used when `~/.config/finter/agent_config.json` sets none.
- `RUST_LOG`: log filter, default `finter=info`; `RUST_LOG=finter=debug` prints why a feed payload was dropped.

There is no WebSocket market-data URL. `FINTER_WS_URL` is gone: nothing reads it, and market data is subscribed from the venue (`ccxt-pro`) or from a feed in `feeds.json`.

### Update channels

Users choose their release channel under **Settings → Updates** using the Stable, Beta, and Alpha buttons. Selecting a channel applies it immediately, checks that channel, and downloads and installs its current build. Switching channels may upgrade or downgrade the application; restart remains user-controlled. The selection is stored as `updateChannel` in the synced settings record and mirrored to `~/.config/finter/update_channel` (the per-user config directory from `dirs::config_dir()`) so it applies before sign-in.

When the baked endpoint uses the official `<channel>/version.json` layout, FinTer rewrites the channel segment at runtime. Custom endpoints without an `alpha`, `beta`, or `latest` segment keep their configured URL. Explicit channel selection accepts the channel's current version even when it is older than the running build, while automatic checks continue to install only newer builds unless the selected channel differs from the binary's build channel.

Never commit credentials, tokens, or private deployment keys. Configure secrets through the hosting provider's secret store.

Content licenses for product name, logos, fonts, and bundled dependencies must be reviewed before redistribution.

**License:** This project's source license is MIT; bundled components and assets may have separate license terms.
