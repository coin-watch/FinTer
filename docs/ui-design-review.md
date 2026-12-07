# FinTer UI design review — proposal, not implemented

**Status:** design proposal only. Nothing described here is implemented; this is a
prioritised backlog, not a description of shipped behaviour.
**Reviewed at:** commit `a21f44e` on `test`, 2026-12-07. Every line reference is
valid at that commit; re-verify before acting if the tree has moved.
**Scope:** presentation only — `src/components/`, `src/data/theme.rs`, `assets/`.
No feed, persistence, auth, keyring, updater or wire-contract change is proposed.

**Verdict.** The shell architecture is right: a 48 px icon rail, a 38 px title bar,
and a pane grid giving every module one 33 px header is correct for hours-long use,
and aligning chart content to the title bar was the right correction. What is missing
is not decoration but **contracts** — panels each reinvent price formatting, column
widths, breakpoints and empty states; `theme.rs` carries 108 color roles (10 never
rendered); and the exchange × product control the taxonomy needs is still absent from
the UI, even though the taxonomy itself now exists.

---

## 1. Information architecture & density

**F1 — The per-pane chrome tax is three stacked bands.** Each pane renders 3 px padding
(`renderer.rs:1214`), a 33 px title bar (`renderer.rs:1262`, reserved again in the height
math at `renderer.rs:1143` as `- 6.0 - 33.0`), then a *second* "Toolbar" row
(`renderer.rs:1572`, `gap(px(2.0))`), then the panel's *own* header (orderbook column
header `orderbook_panel.rs:222`; market cap 32/26 px `market_cap_panel.rs:110-111`). In a
3×2 grid on a 900 px display a pane is ~280 px tall; ~80 px is chrome before the first
number. *Change:* collapse the Toolbar row into the title bar (it currently only holds a
credit badge) and let each panel's header be the only second band. *Benefit:* ~24 px ×
6 panes = a permanently free data row. **Effort M.**

**F2 — The type scale is inverted against usage.** The chart legend is clamped to 12–14 px
(`chart/layout.rs:51-54`) while the tables carrying the actual trading information run at
9–11.5 px: `text_size(px(9.0))` ×47, `px(10.0)` ×42, `px(10.5)` ×9, `px(8.5)` ×4, `px(8.0)`
×3, `px(7.5)` ×1 — **13 effective sizes**. The most-read text is the smallest. *Change:*
12 px floor for anything a user must read (symbol, price, size); 9–10 px reserved for
decorative metadata (badges, axis ticks). *Benefit:* legibility over a 6-hour session
without losing rows — density is currently bought by shrinking the wrong thing.
**Effort M.** See §3 for the proposed scale.

**F3 — The active pane is signalled by a full-width inverted bar.** `renderer.rs:1180-1185`:
active title bar gets `bg = primary`, `fg = primary_foreground`. In dark that is a
near-white block competing with every flash on screen. Keyboard users do need to know
which pane is focused; a 2 px accent underline or left rule does that without a light box.
*Benefit:* restores the rule that *color = signal*; today the loudest thing on screen is
static chrome. **Effort S.**

**Verification note (not a finding) — the sidebar is fine; the risk is a permanently-open
secondary.** 48 px rail + 256 px
secondary (`sidebar.rs:22-25`) = 304 px, 21 % of a 1440 px display. It is correctly an
`Option` toggled on demand (`mainview.rs:188, 1253`). Keep it; default to `None` when a
pane is maximised. **Effort S** (verify only).

---

## 2. Consistency audit — same concept, divergent implementations

| Concept | Divergent implementations today | One primitive |
|---|---|---|
| **Price formatting** | 7 hand-rolled formatters: `orderbook_panel.rs:103`, `tape_panel.rs:158`, `positions_panel.rs:157`, `market_cap_panel.rs:193`, `watchlist_panel.rs:362`, `alerts_panel.rs:2349`, `execution_panel.rs:292`. The canonical `data/price_format.rs:33` is used by only 2 files (`chart_panel.rs:67`, `agent_chart.rs:15`). For a price of 5,000 the orderbook, positions and alerts print `5000.00` but watchlist and market cap print 3 dp; for `0.001234` they emit 6, 6, 7, 7 and 8 dp — three renderings of one number, side by side. None consult tick size, so table prices can disagree with the exchange grid the chart snaps to. | `format_price(price, precision)` everywhere + a `NumberCell` reserving decimal width. **S per panel, M for the primitive** |
| **Percent / change** | `positions_panel.rs:179-181` (`{:.2}%` + manual `+`) vs `:618` and `:816` (`{:+.1}%` ROE) — **1 dp vs 2 dp inside one file**; `watchlist_panel.rs:777` and `market_cap_panel.rs:527, 829` use `"{}{:.2}%"` with a hand-built sign; `tape_panel.rs:436` prepends `Δ `. | One `fmt_pct(value, signed, dp)` + `fmt_delta`. **S** |
| **Panel header** | 7 panels implement `Panel::toolbar_buttons` (`chart_panel.rs:3268`, `orderbook_panel.rs:570`, `tape_panel.rs:790`, `positions_panel.rs:1645`, `market_cap_panel.rs:1021`, `watchlist_panel.rs:904`, `execution_panel.rs:2450`) and **all return `None`**; no `DockArea` exists in `src/`, so the trait's header machinery is unreachable. The real chrome is hand-built in `renderer.rs:1259-1572`. | Delete the 7 stubs; extract one `ModuleHeader` the renderer composes. **M** |
| **Column widths** | Header and body each re-declare the literals: tape `:455-460` vs `:690-749`; watchlist `:529-578` vs `:698-786`; orderbook `:343-345` vs `:516-517` (`qty_w` **and** `font_size`). Any edit to one drifts the columns silently. | A `ColumnSpec { id, width, align }` slice rendered by one row builder. **M** |
| **Responsive breakpoints** | tape/watchlist 340/270 (`:212-213`, `:412-413`); positions 500/340 (`:1475-1476`); orderbook 220 + font 10.5/11.5 (`:343-345`); execution 700/380/360/290 × 450/380/290 (`:1176-1183`); market cap 300/120 (`:110-121`); chart scale 0.75–1.35 (`chart/layout.rs:43`). Six incompatible schemes. | `Density::{Compact, Regular, Roomy}` from one `Breakpoints` module. **M** |
| **Loading / empty** | Exactly **one** `Spinner` in 40 k LOC (`alerts_panel.rs:1888`); `ThemeColors::skeleton` has **0 uses**; empty copy is 20 bespoke strings ("No data fetched" ×5, "Waiting for trades…", "No candles returned for this market."). | `PanelState::Loading/Empty/Stale/Error` + one `EmptyState` (glyph, one-line reason, one action). **M** |

**F4 — there is no shared primitive layer for any of the above.** The seven `fmt_price`
copies and the duplicated column literals plus six breakpoint schemes are the same
failure: a concept with no owner. `data/price_format.rs` and
`gpui-component-patched` already provide the right seams; the panels bypass them.

---

## 3. Type scale and color roles

**F5 — the token set is an accretion, with receipts.** 108 `Hsla` roles
(`theme.rs:14-122`) × 10 themes × 2 modes = **2,160 hand-written values**. Ten roles are
never referenced from `src/components/`: `skeleton`, `accordion`, `accordion_hover`,
`description_list_label`, `slider_bar`, `progress_bar`, `drag_border`, `drop_target`,
`selection`, `caret` — **200 dead values**. (`tiles` has exactly one use,
`empty_module.rs:127`, and is live.)

Two structural faults matter more than the dead names:

1. **`chart_1..5` is not categorical.** In `corporate` it is one hue at five lightness
   steps (`hsl(221.2,83.2%, 73.3→33.3%)`); in `gruvbox` it alternates two hues at two
   lightnesses. Five series are indistinguishable in grayscale or for deuteranopes.
   Worse, **seven of ten themes share a byte-identical copy-pasted chart palette**
   (`create_lover_theme` `theme.rs:864`, repeated at `:1095, 1326, 1557, 1788, 2019,
   2250`) — only `corporate`, `blueskies` and `gruvbox` define their own, and none of
   the three is categorical either.
2. **`bullish`/`bearish` are aliases of `success`/`danger`** in every theme, yet
   components use `bullish`/`bearish` 124 times. Two names, one value, no rule for which
   to reach for.

**Minimal token set a trading UI needs (proposal, ~40 roles):** `background`,
`surface_1`…`surface_3`, `foreground`, `muted_foreground`, `border`, `border_strong`,
`bullish`, `bearish`, `bullish_bg`, `bearish_bg`, `stale` (the missing one — "no data"
currently borrows `muted_foreground`), `warning`, `danger`, `info`, `focus_ring`,
`chart_1..5` (genuinely distinct hues), `series_grid`. Everything else derives. Keep the
shadcn map for library compatibility but stop growing it for FinTer-specific needs.
**Effort L** (mechanical, wide); deleting the dead roles alone is **S** and zero-risk.

**Type scale (proposal, 6 steps):** `11` micro-label/badge · `12` body & table numbers ·
`13` pane titles · `15` panel headline · `20` page headline · `28` hero figure. Today
there are 13 effective sizes. 12 px is already the de-facto body (`.text_xs()` =
`rems(0.75)` = 12 px, `gpui-patched/src/styled.rs:433-437`, used 217 times) — the
proposal mostly *deletes* sizes rather than adding. The whole UI is set in
JetBrainsMono, including prose (`theme.rs:2598-2599, 2709-2710`); that is defensible for
numbers, but prose surfaces (settings, newsfeed, agent) should get a proportional face
before the scale is frozen. **Effort M.**

---

## 4. Chart and order-entry ergonomics

**F6 — the two hot surfaces put their feedback in the wrong place.**

*Chart.* The 12 px alignment fixed the right thing, but three layout facts still fight
the user: (a) **the legend is an overlay sibling of the canvas, not a band** —
`chart_panel.rs:3228-3230` chains `.child(drawing_overlay).child(legend_ui)
.child(legend_vol_ui)`, and each sub-pane legend is positioned by a computed `y0` map
(`:1766-1956`), so at 12 px with indicator stacks the top-left of the plot is
permanently occluded; reserve a legend band above the plot, one row, collapsed to one
line in `Compact` (**L** — touches rendering internals, brief the `finter` agent).
(b) **symbol and exchange are three levels deep in the gear** — Module Type
`renderer.rs:1763` → Exchange `:1800` → Symbol `:1815`; render `EXCHANGE · SYMBOL` as a
clickable breadcrumb opening one searchable instrument menu (**M**). (c) **header
controls are unprioritised** — up to 5 inline timeframes plus a dropdown plus overflow,
each with a *different* selected-state rule depending on `is_active`; replace with one
`TF` dropdown and one cluster with a single selected-state rule (**M**).

*Order entry.* The problem is feedback channel, not layout: validity is reported by
transient toasts — `execution_panel.rs:838, 849, 871, 878, 890` push `toast::validation`
for "Limit price must be greater than 0", "Awaiting live market price feed", etc. — while
the user looks at the field. No inline field error exists anywhere in the panel. Also two
stacked segmented rows (market chips `:1400-1434`, then the execution-type row `:1437`)
burn two bands before the first input. *Change:* inline error text under the offending
field plus a disabled submit carrying the reason; move market/product chips into the
panel header; show notional (`margin × leverage`, already computed at `:753`) and est.
fee inline beside the size field. **Effort M.**

---

## 5. First-run and Guest Mode

**F7 — Guest Mode is a toast, not a state.** *Designed:* the empty pane.
`render_placeholder_selector` (`renderer.rs:746`) gives 11 modules with icon, name and a
one-line description, degrading to a "Select Module" dropdown in small panes
(`:1088`). This is genuinely good and already Guest-safe.

*Accidental:* everything after that. There is **no persistent Guest indicator**.
`mainview.rs:4716-4731` computes `show_guest` from *not authenticated* + (no API URL **or**
registry fetch failed), then fires a **one-time, dismissible** toast on Home/Dashboard
only. Dismiss it and the app looks identical to a connected session while every panel
shows `Waiting for trades…` / `No data fetched` indefinitely — indistinguishable from a
slow feed. A Guest cannot tell "no endpoint" from "quiet market", which is the one thing a
local-first terminal must never blur.

*Proposal:* (a) a persistent ~20 px session-status chip in the title bar —
`LOCAL · no endpoint` / `LIVE · binance` / `STALE 42s` — driven by the same predicate,
always visible, click to configure; (b) the shared `PanelState` from §2 with a distinct
**Stale/Disconnected** variant naming the cause and offering *Configure endpoint*;
(c) keep the toast for first-run only. *Benefit:* Guest Mode looks complete and honest
instead of populated-then-abandoned. **Effort M.**

---

## 6. How to surface exchange × product selection

**The taxonomy now exists; the UI has not caught up.** `src/data/products.rs` is the single
authoritative answer, modelling four orthogonal axes instead of one conflated enum:
`MarketType` = product `Spot | Swap | Future` (`products.rs:45`, mirroring `MARKET_TYPES`),
`AccountMode` = `Cash | Margin` (`products.rs:139`, a venue *account* capability, not a
product), `ModuleKind` (`products.rs:562`) with `ModuleSupport
{ Supported, LiveOnly, Unsupported }` (`products.rs:670`), and adapter resolution
`exchange_adapter_id` (`products.rs:241`) / `resolve_product` (`products.rs:275`).
Capability is queryable per module: `support_for` (`products.rs:708`), `module_support`
(`products.rs:719`), `supported_products` (`products.rs:730`). `trade_store::DeskMarket`
(`trade_store.rs:60-65`) is now an explicitly documented *UI projection* of product +
account mode, not a second taxonomy. This is a material improvement over the
`spot | margin | futures` conflation the contract caught.

**What remains, and why.** The product axis is now expressible but **not selectable**:

- **No product control in the pane.** The gear menu reads Module Type
  (`renderer.rs:1763`), Exchange (`:1800`, `:1830`), Symbol (`:1815`, `:1845`), Type
  (`:1859`) — and no Product. `market_type` is persisted in pane config and only ever
  *inferred*, then silently corrected: `resolve_market_type` (`renderer.rs:219-255`)
  reads the saved value, checks `desk_markets_for(exchange)` and `module_support`, and
  falls back to the first usable market — a **silent instrument substitution**.
- **Adapter ids still leak as peer venues.** `exchange_choices()` (`renderer.rs:411-426`)
  hardcodes `binance`, `binanceusdm`, `bitget`, `bybit`, `hyperliquid`, `kraken`,
  `krakenfutures`, `okx`. Per `exchangeAdapterId` (`exchanges.ts:117-122`), *binance +
  swap* **is** `binanceusdm`, so the user sees two exchanges that are one venue. And
  `binancecoinm` is absent from that list, so COIN-M is unreachable when the registry
  is empty — even though `EXCHANGE_MARKETS` (`exchanges.ts:66-99`) advertises it for
  Binance.
- **`DeskMarket` still flattens.** `Futures` covers perpetual *and* dated, so USD-M
  Perp, COIN-M and USD-M Dated remain one label; per-venue differences the catalog
  encodes (`kraken` spot only; `krakenfutures` swap + future; `bitget` spot + perpetual)
  are erased at the last mile.
- **Capability is computed but never rendered.** Nothing shows `LiveOnly` for Binance
  COIN-M (`products.rs:333-335` notes CHD publishes no COIN-M venue), so a missing
  replay/backfill degrades to an empty chart with no explanation.

**Proposal — one control, no fourth dropdown.**

1. **Collapse venue + product into one instrument picker.** The title bar shows
   `BINANCE · USD-M PERP` as one breadcrumb; clicking opens one searchable list whose
   rows are `SYMBOL` + a product chip. Venue and product are *facets of a row*, not two
   more dropdowns. Product chips come from `products_for(id)` / `advertised(id)`
   (`products.rs:466, 459`) — never a UI-local string table.
2. **Never show an adapter id to a user.** Display venue `binance` with products
   `Spot`, `USD-M Perp`, `COIN-M`, `USD-M Dated`; keep the adapter id from
   `exchange_adapter_id` in pane config only, since credentials are per catalog id
   (`products.rs:239-240`). This removes the duplicate-venue confusion and makes
   `binancecoinm` reachable. → **partially unblocked by `products.rs`**: the mapping and
   label sources now exist; only `exchange_choices()` and the picker remain.
3. **Drive module gating from `ModuleSupport`, and say why.** Disable products a module
   cannot serve, with the reason in a tooltip rather than silent absence:
   `module_support(exchange, product, ModuleKind::Chart)` returning `LiveOnly` renders the
   chart as *"COIN-M history is not available — switch to USD-M"* with a one-click switch
   instead of an empty canvas or an infinite spinner. Spot + Positions is already
   `Unsupported` (`products.rs:710-716`), so that panel gets an honest state too.
   → **enum half and capability half are both unblocked**; what is missing is rendering
   the result and offering the choice.
4. **Propagate per pane, visibly.** Keep the existing `market_type` config key (layout
   files are user state; `DeskMarket`'s lowercase names must not change,
   `trade_store.rs:56`). When a venue switch invalidates the product, land on
   `desk_markets_for(exchange)`'s first usable entry and show a one-line "switched to X"
   affordance — never substitute silently. **Effort M** for 2–4; **L** for the picker.

**Status after the minimal classification change.** The product axis is now selectable
without adopting the picker above: the existing gear menu gained a `Type` group
(`renderer.rs`, built from `src/data/product_menu.rs`) for chart, ticker, order book,
tape, trade desk, positions, watchlist and replay, filtered by `supported_products` /
`module_support`, using the catalog's labels. That closes "no product control in the
pane" and partially closes "capability is computed but never rendered" (`(live only)`
in the item text) and "`DeskMarket` still flattens" (a collapsed entry names every
product it covers). Still open: the instrument picker itself (items 1–2, including
adapter ids shown as peer venues and `binancecoinm` being unreachable from the
compiled list), the "switched to X" notice when `resolve_market_type` corrects a saved
value, and disabling rather than omitting products a module cannot serve.

---

## Top 10 by user impact ÷ effort

| # | Change | Impact | Effort | Ratio |
|---|---|---|---|---|
| 1 | Unify price/percent on `price_format::format_price` + `NumberCell` (§2) | Correct, stable, non-jittering numbers across panes | S–M | ★★★★★ |
| 2 | Show product as a chip; hide adapter ids; map via `exchange_adapter_id` (§6.2) | Removes duplicate venues; makes COIN-M reachable | S | ★★★★★ |
| 3 | Inline field errors + disabled submit in order entry (§4) | Errors read where they are made | S–M | ★★★★★ |
| 4 | Delete the 10 dead color roles; make `chart_1..5` distinct hues (§3) | 200 dead values gone; charts become legible | S | ★★★★★ |
| 5 | One `PanelState` (Loading/Empty/Stale/Error) primitive (§2, §5) | Kills 20 bespoke strings and the blank-rectangle failure | M | ★★★★☆ |
| 6 | Persistent session-status chip in title bar (§5) | Guest/degraded stops looking like a quiet market | S–M | ★★★★☆ |
| 7 | Collapse the second Toolbar row; one header band per pane (§1 F1) | One extra data row per pane | M | ★★★★☆ |
| 8 | 6-step type scale; 12 px floor for readable data (§3) | Legibility over long sessions | M | ★★★☆☆ |
| 9 | `ColumnSpec` shared by header+body; one breakpoint scale (§2) | Ends silent column drift and six responsive schemes | M | ★★★☆☆ |
| 10 | Legend band instead of canvas overlay (§4) — brief `finter` | Un-occludes plot; drops per-frame layout | L | ★★☆☆☆ |

**Sequencing.** 1–4 are independent, low-risk, and each removes duplication — do them
first. 5 and 6 are the Guest Mode story and should ship together. 7 and 9 touch
`renderer.rs` and want one owner. 10 is a rendering change and belongs to the `finter`
agent.

---

## What I could not assess (no app run)

I did not run FinTer; the following are **unverified by observation** and should be
confirmed visually before and after each change.

- **Real contrast in every theme × mode.** I verified *values*, not measured ratios.
  Seven of ten themes share one copy-pasted chart palette (`theme.rs:864`) and I never
  saw any theme rendered. A contrast pass on `muted_foreground` over `background`, and
  `bullish`/`bearish` over `surface_1`, is still owed — especially at the 9–10 px sizes in §1.
- **Actual pixel geometry.** The ~80 px chrome figure in F1 is derived from literals
  (33 px + intrinsic `xsmall` toolbar + a 26–32 px panel header); the toolbar row's
  rendered height is not asserted anywhere in code.
- **Whether the legend overlay visibly occludes data** at typical pane sizes. The
  stacking order is clear from `chart_panel.rs:3228-3230`; the severity is not.
- **Perceived cost of the inverted active-pane bar** across all ten themes — reasoned
  from the `corporate` pair only.
- **Focus-ring and keyboard traversal completeness.** There is no `focus_ring` token; I
  found no consistent ring treatment, but could not exercise tab order.
- **Feed latency, flash cadence, and whether updates cause reflow.** Fixed-width columns
  in tape/watchlist should keep numbers stable, and the seven `fmt_price` variants prove
  they disagree — not that they jitter.
- **Layout-file migration risk.** The `market_type` key is additive and `DeskMarket`'s
  persisted names are frozen on purpose, but I have not inspected existing user layout
  files to confirm older values round-trip through `desk_markets_for`.

Two behaviours I would want on screen first, because they decide whether this proposal is
right or merely reasonable: a **Guest session with no endpoint** (does §5's chip read as
honest or as an error?), and a **4-pane grid on a 900 px-tall display** (is removing the
Toolbar row enough, or must the panel header also fold into the title bar?).
