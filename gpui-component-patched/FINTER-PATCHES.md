# FinTer GPUI Component patches

This directory vendors the published `gpui-component` 0.5.1 crate
(Apache-2.0). The root `Cargo.toml` selects it through `[patch.crates-io]`.

Keep changes minimal and re-check them when upgrading the dependency.

## `src/chart/{core,scene,charts,elements,theme}.rs` — pure chart engine (opt-in)

The scene-based chart engine currently lives in this vendored crate because the
`ChartView` element must be an `gpui_component` element: it consumes the crate's
theme, text cache, and element lifecycle, and the fork already owns the chart
widget surface. Moving it to `src/chart/engine` would require either exposing
those internals or reimplementing them in FinTer, so it is kept here for now.

- `core/` holds pure geometry, time, scale, viewport, layout, series, hit-test
  and gesture logic with no GPUI dependency.
- `scene/` holds renderer-agnostic primitives, layers, painter accumulation and
  the text cache.
- `charts/` holds the axes, grid, candle and volume painters built on `scene`.
- `elements/chart_view.rs` is the GPUI element that owns a `ChartSnapshot` and
  options and emits `ChartEvent`s.
- `theme.rs` maps the active `gpui_component` theme colours to a `ChartPalette`.

FinTer opts in with `FINTER_CHART_V2=1`. When unset, the legacy
`CandlestickChart` path runs unchanged, including its viewport clamping. The v2
path is experimental and does not yet render drawings, alerts, or position and
order overlays; those remain on the legacy path.

Promotion to a first-party `src/chart/engine` module is a follow-up. Until then,
changes to these files are fork patches and should be listed here.

## `src/chart/chart_state.rs`

Legacy viewport state used by `CandlestickChart`. The pure-core merge brought a
change that reserved three empty slots to the right of the newest candle and
removed the left blank margin. That alters the legacy (non-v2) viewport, so the
change was reverted in the merge commit; `clamp_offset` keeps its original
`total - 2` / `2 - visible_count` bounds. Re-landing it is a separate UX change.

Axis-drag additions:

- `chart_bounds` is now a shared `Rc<Cell<Option<Bounds<Pixels>>>>` captured
  during paint, so `ChartPanel` can hit-test the price and time rails against
  the rendered geometry (the chart receives a clone of `ChartState`).
- `resize_span(new_visible, total, cursor_frac)` sets an absolute visible span
  using the same cursor-anchor math as `zoom`, then clamps the offset and clears
  `pinned_to_latest`. The legacy time-axis drag uses it.
- `MIN_VISIBLE` / `MAX_VISIBLE` are re-exported from `src/chart/mod.rs` so
  `ChartPanel` can pass the same limits to `drag_time_span`.

## `src/chart/core/time.rs`

Pure additions: `timeframe_interval_ms()` maps a selected timeframe to an exact
uniform interval, and `timestamp_at_buffer_index()` resolves an in-range or
out-of-buffer candle slot to a timestamp. Past/future slots step the selected
timeframe (calendar months for `1M` via `chrono`), and unknown timeframes fall
back to a supplied median interval. Both the legacy X-axis labels and the
crosshair use these helpers for blank past/future slots; no synthetic candles
are drawn.

## `src/chart/candlestick_chart.rs`

- **Blank-time X labels.** The X-axis walks continuous candle-slot indices
  across the viewport, including slots before the first and after the last
  loaded candle. Labels use the existing formatter/colour, are clamped inside
  the plot, and replace the previous tick when a synthetic blank-future edge
  label would overlap it. No placeholder candles are drawn.
- **Crosshair into unformed time.** The crosshair snaps to the candle-slot cell
  under the cursor even when that slot has no loaded candle. In blank past or
  future space it keeps painting the hairlines, price badge, and X-axis
  timestamp pill using `timestamp_at_buffer_index`; `crosshair_index` stays
  `None` so the OHLC legend keeps falling back to the newest candle. The candle
  series itself still clamps to two candles at the buffer edges.
- **Subpane zero line.** `draw_lines` paints a faint zero baseline for any pane
  whose auto-scaled domain includes zero (for example histogram indicator
  panes). This is otherwise unchanged chart behaviour.
- **Optional manual price range.** A valid finite `manual_price_range` with
  `max > min` replaces the auto 5%-padded Y domain for ticks, the price scale,
  and `candle_price_range`; `None` or an invalid range keeps auto-fit. Paint
  also writes the shared `chart_bounds` cell so `ChartPanel` can hit-test the
  axis rails.
- **Adaptive Y-axis tags.** The right rail reserves tag slots in priority order
  (live price + countdown, liquidation/position/order, then active-before-paused
  alerts) through `YAxisTagLayout`, so overlapping pills and price labels are
  skipped instead of overpainted. Off-screen alert badges cap at three per edge
  with a `+N` summary, and the axis width is measured from price labels only so
  the countdown never widens it.
- **The crosshair rail tag is an overlay.** `YAxisTagLayout::reserve_overlay`
  was added for it: unlike `reserve`, it records no interval and always
  succeeds, because an overlay tag paints on top of the rail and must never
  cause a lower tag to be skipped. The crosshair price badge (already painted
  dead last) is therefore always emitted when a crosshair exists, and it
  occludes—rather than deletes—the price label or pill under the cursor. Moving
  the crosshair no longer changes which labels exist. Mutual avoidance among the
  remaining, non-overlay tags is unchanged.
- **12 px chart text.** `TIP_FONT` is 12 px to match the pane title bar, with
  `CHAR_WIDTH_EST` / `CHAR_WIDTH_BOLD_EST` scaled to 7.2 / 7.8, `Y_AXIS_MIN_W`
  raised to 60 px, and `AXIS_PILL_H` to 16 px. X-axis label spacing grows to
  96 px, and overlay badge widths, period-marker labels, and pill heights follow
  the larger text. The chart must stay legible rather than shrink below the
  surrounding chrome.

This crate is not a workspace member, so `cargo test --workspace` never
compiles the unit tests in this file (`YAxisTagLayout`, price range, …). Run
them from the fork itself, against the patched `gpui`:

```bash
cargo test --manifest-path gpui-component-patched/Cargo.toml --lib \
  --config 'patch.crates-io.gpui.path="gpui-patched"'
```

Pin `libc` to 0.2.175 first if the fork's own lockfile resolves a newer one
(`xattr` no longer compiles against `libc >= 0.2.176` on Linux).

## `src/chart/charts/axes.rs`, `src/chart/elements/chart_view.rs` — v2 text scale

`AXIS_FONT_SIZE` and `TIME_FONT_SIZE` are both 12 px. The OHLC readout box,
crosshair price/time pills, and their character-width estimates grow to match,
so the opt-in `FINTER_CHART_V2` path uses the same type scale as the legacy
chart and the pane title bar.

Manual checks on desktop where possible:

- Add a histogram indicator (for example MACD): its subpane draws a faint zero
  baseline and independently scaled bars.
- Pan, zoom, and toggle candle types; drawings, alerts, and position/order
  overlays still render.

## `src/root.rs` — mount the notification layer

The upstream `Root` render only painted the app view, sheet, and dialogs;
`Root::render_notification_layer` existed but was never called, so
`WindowExt::push_notification` queued toasts that were never drawn. The render
now mounts `self.notification` as an absolute **bottom-right** overlay after the
dialog layer (topmost). When a sheet is placed `Right` or `Bottom`, the layer is
offset by `sheet_size` on the matching margin (right / bottom) so it stays clear
of the sheet; `Top` and `Left` need no offset. Exactly one notification layer is
mounted per window.

`NotificationList::render` is anchored `.bottom_4().right_4()`. The container no
longer spans the viewport height: it sizes to its content (the newest 10
notifications), so the stack grows upward and the oldest entries run off the top
edge on short windows instead of shrinking the newest toast. New entries animate
up from `+45px` (bottom-anchored) rather than down from `-45px`; closing still
slides right/down and fades out.

Also adds `NotificationList::contains::<T>` and
`WindowExt::has_notification::<T>` so FinTer can detect a singleton toast that
the user dismissed with the built-in close button (used for the guest-session
toast's one-time dismissal).

## `src/notification.rs` — local responsive-width edits (pre-existing)

These were already in the fork and are documented here for completeness:

- `Notification::render` measures `window.viewport_size().width`, clamps the
  toast to `448px`, and shrinks to `viewport_width - 32px` with a `160px` floor.
- `NotificationList::render` clamps its max width to the viewport, anchors the
  stack bottom-right, and caps its height at `window_height - 8px` without
  filling the viewport.

Only the mount in `root.rs` and the read-only `contains` helper above are new.
