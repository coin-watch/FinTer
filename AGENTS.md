# FinTer

Native desktop market terminal in Rust on GPUI. Local-first: Guest Mode works
without an account or backend; layouts are user-owned files in a chosen folder;
cloud sync is optional. Live crypto OHLCV, order books, trade tape, tickers,
watchlists, market cap, Fear & Greed, and news.

The backend is account-only: sign-in, settings sync, credits, alerts, news and
market cap. Guest mode is the default (`DEFAULT_FINTER_API_URL` is empty); a
signed-in session with no configured origin falls back to the hosted CoinWatch
staging origin (`https://staging.coinwat.ch`). Override it with `FINTER_API_URL`,
or `FINTER_REST_URL` for the content endpoints (credits, market cap, news).
There is no market-data gateway URL to configure: market data comes from a venue
through ccxt or from a feed declared in `feeds.json`. A feed's API key is not in
that file either: it lives in the credential store the exchange keys use
(`src/data/feed_keys.rs`).

## Layout

- `src/main.rs`, `src/lib.rs` — bootstrap and module wiring.
- `src/chart` — chart engine: types, drawings, indicators, interaction, layout,
  model, persistence.
- `src/data` — async feeds and services: candles, order book, trade tape,
  tickers, alerts, credits, auth, layouts, settings, keyring, updater.
  `src/data/normalize/` is the only place that knows a vendor's payload dialect
  (`native`, `ccxt`, `polygon`, `databento`, `mapped`); market data never goes
  through the backend.
- `src/components` — GPUI views; `pages/` has dashboard, home, settings, login,
  profile, API management. `pages/settings.rs` is the one connection screen
  (APIs Management: market data, exchange keys, the backend origin line) — there
  is no separate page for market-data sources or transports.
- `gpui-patched/`, `gpui-component-patched/` — vendored patched dependencies.
- `.worktrees/` — parallel feature worktrees (chart types, drawings, indicators,
  interaction, perf, review). Check before editing chart/feed code.
- `tests/` — chart perf and updater tests. `README.md`, `UPDATES.md`, `docs/`.

## Commands

```bash
cargo run --release
cargo test --workspace
cargo fmt --check
cargo clippy -- -D warnings
```

Default exchanges: Binance spot, COIN-M and USD-M (three catalog ids — a venue
advertises only products that have no id of their own), Bitget, Bybit,
Hyperliquid, Kraken spot and futures, OKX. This matches CoinWatch's advertised
catalog. Enable extras explicitly (`--features exchange-kucoin,...`); `minimal`
builds Binance spot and USD-M only.

## Rules

- Rust 2024. Prefer small focused modules.
- Never block the UI thread; network and heavy compute use tokio tasks and the
  existing feed/channel patterns.
- Feeds must handle reconnect, staleness, and empty/guest states. A missing backend
  degrades to a clear empty state, never a panic or endless spinner.
- Chart rendering is hot: avoid per-frame allocation, needless clones, and O(n²)
  work on visible bars.
- Layouts are user files: preserve unknown fields, never upload contents.
- Tokens belong in the OS keyring; never log or persist secrets in plaintext.
- Feed keys live in the credential store, not in `feeds.json`: save and forget them
  through `src/data/feed_keys.rs` (an `ExchangeCredential` under `feed:<id>`), and
  let `feed_keys::headers_for` compose the vendor's header. A declared `headers`
  entry still wins, so never write a key into the file from new code.
- Patched GPUI crates are forks. Edit only when required, keep it minimal, and
  document it in the matching patches file.
- Updater must keep: opt-in metadata URL, bounded download, required SHA-256,
  user-controlled install and restart.

## Verify and hand off

Push to `test` and let CI verify: `.github/workflows/ci.yml` runs `cargo clippy`
and `cargo test --workspace` on every push. Do not run the full suite locally; a
targeted `cargo test <name>` is fine while iterating. Run `cargo fmt` on the files
you touch; the repo's pre-existing clippy warnings are reported but not fatal.
For UI-only changes, state what was visually verified and what was not. Update
`README.md` / `UPDATES.md` when behavior, configuration, or release requirements
change.

## Agent

Full role and working style: `.opencode/agents/finter.md`. For visual design —
layout, panes, theming, spacing, type, and component polish — use
`.opencode/agents/finter-designer.md`.
