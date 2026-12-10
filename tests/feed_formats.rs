//! The format seam, end to end: a payload on a socket and a payload over REST.
//!
//! The per-format decoder tests live next to the decoders. What they cannot show is
//! that a *real* transport — handshake, subscribe frames, HTTP polling, reconnection
//! bookkeeping — delivers a vendor's payload into the canonical types a pane
//! subscribes to. That is what this file does, and it does it without any network:
//!
//! - a loopback WebSocket endpoint (`tokio-tungstenite`'s server handshake, from the
//!   crate the transport itself uses) on an ephemeral port, which records every frame
//!   FinTer sends and answers in either FinTer's own protocol or Polygon's;
//! - a loopback HTTP endpoint (`tiny_http`, already a dependency) on an ephemeral port,
//!   serving vendor bodies for the `rest` provider's templates;
//! - the real [`Bridge`], started with `MarketSource::Feed(id)` against a feeds.json
//!   written to a temp file, so the code under test is the production path:
//!   registry → dispatch → transport → `normalize` → the four broadcast channels.
//!
//! Three regressions this change was meant to prevent get a wire-level assertion:
//!
//! 1. a Polygon feed must never receive FinTer's `{"op":"sub"}` (checked against the
//!    bytes the endpoint actually received);
//! 2. a legacy feeds.json with no `format` key must still speak `native`, handshake
//!    included, and decode exactly as before;
//! 3. a vendor's dialect must be decoded once, at the edge, so what a pane receives is
//!    `UnifiedTick` / `OrderBook` / `OhlcvCandle` with the pane's own identity.
//!
//! Everything a test waits for is bounded ([`EVENT_TIMEOUT`]): a hung feed fails the
//! test in seconds instead of parking CI.

// The serial guard is a `std::sync::MutexGuard`, and it is held across `await` on
// purpose: it is what keeps two tests from pointing `FINTER_FEEDS_FILE` at different
// files, and every await in a test is part of that test.
#![allow(clippy::await_holding_lock)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use finter::data::bridge::{Bridge, BridgeConfig};
use finter::data::feed_sources::{self, FeedRegistry};
use finter::data::local_market::MarketSource;
use finter::data::models::OhlcvCandle;
use finter::data::normalize::PayloadFormat;
use finter::data::normalize::units;
use finter::data::orderbook::OrderBook;
use finter::data::tick::{TradeSide, UnifiedTick};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message;

/// Longest a single assertion may wait. Nothing here needs a second of wall clock, and
/// a feed that never answers must fail rather than hang.
const EVENT_TIMEOUT: Duration = Duration::from_secs(20);

/// How often the never-arrives checks look at a receiver.
const POLL: Duration = Duration::from_millis(5);

// ---------------------------------------------------------------------------
// Process-global state: the feed file, one test at a time
// ---------------------------------------------------------------------------

/// One test at a time: `FINTER_FEEDS_FILE` and the in-memory registry are
/// process-wide, so two tests pointing them at different files would race.
fn serial() -> MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL.lock().unwrap_or_else(|err| err.into_inner())
}

/// A throwaway feeds.json the process registry is pointed at, restored on drop.
///
/// This is the same knob the settings tests use (`FINTER_FEEDS_FILE`), reached from
/// outside the crate because their helper is `#[cfg(test)]`.
struct FeedsFile {
    previous: Option<String>,
    dir: PathBuf,
    text: String,
}

impl FeedsFile {
    fn new(text: &str) -> Self {
        use std::sync::atomic::AtomicU64;
        static COUNTER: AtomicU64 = AtomicU64::new(0);

        let unique = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "finter-feed-formats-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("feeds.json");
        std::fs::write(&path, text).expect("write feeds.json");

        let previous = std::env::var(feed_sources::FEEDS_FILE_ENV).ok();
        // SAFETY: every test that touches this variable holds `serial()`, and `Drop`
        // restores it before releasing that lock.
        unsafe { std::env::set_var(feed_sources::FEEDS_FILE_ENV, &path) };
        // The registry is read once per process; point the cached snapshot at the file
        // the bridge is about to resolve against.
        let _ = feed_sources::reload();

        Self {
            previous,
            dir,
            text: text.to_string(),
        }
    }

    /// The registry this file parses to, for asserting what the file declares.
    fn declared(&self) -> FeedRegistry {
        feed_sources::parse_registry(&self.text)
    }
}

impl Drop for FeedsFile {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(value) => unsafe { std::env::set_var(feed_sources::FEEDS_FILE_ENV, value) },
            None => unsafe { std::env::remove_var(feed_sources::FEEDS_FILE_ENV) },
        }
        let _ = feed_sources::reload();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ---------------------------------------------------------------------------
// A loopback WebSocket endpoint
// ---------------------------------------------------------------------------

/// A socket that speaks whichever handshake the client was configured for.
///
/// The frames it sends are released by the test, not by a timeout: the test subscribes
/// to the bridge's channels first, then releases, so no assertion depends on how fast
/// the transport connected.
struct WsEndpoint {
    url: String,
    received: Arc<Mutex<Vec<Value>>>,
    release: Option<tokio::sync::oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
}

impl WsEndpoint {
    /// Bind on an ephemeral port and serve `payload` once released.
    async fn start(payload: Vec<Value>) -> Self {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind a loopback socket");
        let addr = listener.local_addr().expect("ephemeral port");
        let received = Arc::new(Mutex::new(Vec::new()));
        let (release, released) = tokio::sync::oneshot::channel();
        let recorded = Arc::clone(&received);

        let task = tokio::spawn(async move {
            let Ok((stream, _peer)) = listener.accept().await else {
                return;
            };
            let Ok(mut socket) = tokio_tungstenite::accept_async(stream).await else {
                return;
            };
            let mut released = released;
            let mut sent = false;
            loop {
                tokio::select! {
                    _ = &mut released, if !sent => {
                        for frame in &payload {
                            if socket.send(Message::Text(frame.to_string())).await.is_err() {
                                return;
                            }
                        }
                        sent = true;
                    }
                    message = socket.next() => match message {
                        Some(Ok(Message::Text(text))) => {
                            if let Ok(value) = serde_json::from_str::<Value>(&text) {
                                recorded.lock().unwrap().push(value);
                            }
                        }
                        // The pane drops the bridge at the end of the test; keep the
                        // connection open until then so no frame is replayed by a
                        // reconnect.
                        Some(Ok(Message::Close(_))) | None => return,
                        Some(Ok(_)) => {}
                        Some(Err(_)) => return,
                    },
                }
            }
        });

        Self {
            url: format!("ws://{addr}"),
            received,
            release: Some(release),
            task,
        }
    }

    /// Start sending the scripted frames.
    fn release(&mut self) {
        if let Some(release) = self.release.take() {
            let _ = release.send(());
        }
    }

    /// Every frame the client sent so far, in order.
    fn received(&self) -> Vec<Value> {
        self.received.lock().unwrap().clone()
    }

    /// Wait for `needed` frames from the client, or fail with what did arrive.
    async fn expect_frames(&self, needed: usize) {
        wait_until(
            || {
                format!(
                    "the feed sent {} of {needed} expected frames; it sent {:?}",
                    self.received.lock().unwrap().len(),
                    self.received()
                )
            },
            || self.received.lock().unwrap().len() >= needed,
        )
        .await;
    }
}

impl Drop for WsEndpoint {
    fn drop(&mut self) {
        self.task.abort();
    }
}

// ---------------------------------------------------------------------------
// A loopback HTTP endpoint
// ---------------------------------------------------------------------------

/// Path → the bodies that path answers, in order (the last one repeats).
type Routes = HashMap<String, Vec<String>>;

/// A loopback HTTP endpoint for the `rest` provider's templates.
///
/// Tiny and synchronous on purpose: an HTTP response is not the thing under test, the
/// decoding of it is.
struct HttpEndpoint {
    base: String,
    hits: Arc<Mutex<HashMap<String, usize>>>,
    server: Arc<tiny_http::Server>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl HttpEndpoint {
    fn start(routes: Routes) -> Self {
        let server = Arc::new(
            tiny_http::Server::http("127.0.0.1:0").expect("bind a loopback http endpoint"),
        );
        let addr = server
            .server_addr()
            .to_ip()
            .expect("a tcp listener address");
        let hits: Arc<Mutex<HashMap<String, usize>>> = Arc::new(Mutex::new(HashMap::new()));
        let stop = Arc::new(AtomicBool::new(false));

        let served_hits = Arc::clone(&hits);
        let should_stop = Arc::clone(&stop);
        let serving = Arc::clone(&server);
        let thread = std::thread::spawn(move || {
            while !should_stop.load(Ordering::SeqCst) {
                let request = match serving.recv_timeout(Duration::from_millis(20)) {
                    Ok(Some(request)) => request,
                    Ok(None) => continue,
                    Err(_) => break,
                };
                let path = request
                    .url()
                    .split('?')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                let counted = {
                    let mut counts = served_hits.lock().unwrap();
                    let _ = &counts;
                    let count = counts.entry(path.clone()).or_insert(0);
                    *count += 1;
                    *count
                };
                eprintln!("[http] {} #{counted}", path);
                let body = match routes.get(&path) {
                    Some(bodies) if !bodies.is_empty() => {
                        bodies[(counted - 1).min(bodies.len() - 1)].clone()
                    }
                    _ => {
                        let _ = request.respond(tiny_http::Response::empty(404));
                        continue;
                    }
                };
                let header =
                    tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
                        .expect("a valid header");
                let _ = request.respond(tiny_http::Response::from_string(body).with_header(header));
            }
        });

        Self {
            base: format!("http://{addr}"),
            hits,
            server,
            stop,
            thread: Some(thread),
        }
    }

    /// How many times `path` has been requested.
    fn hits(&self, path: &str) -> usize {
        self.hits.lock().unwrap().get(path).copied().unwrap_or(0)
    }
}

impl Drop for HttpEndpoint {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the thread out of `recv_timeout` so the join cannot wait out the poll
        // interval.
        self.server.unblock();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// ---------------------------------------------------------------------------
// Waiting, without sleeps that hide a race
// ---------------------------------------------------------------------------

/// Poll `check` until it holds, describing the current state if it never does.
async fn wait_until(describe: impl Fn() -> String, mut check: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
    while !check() {
        if tokio::time::Instant::now() >= deadline {
            panic!("{} (waited {EVENT_TIMEOUT:?})", describe());
        }
        tokio::time::sleep(POLL).await;
    }
}

async fn next_tick(rx: &mut broadcast::Receiver<Arc<UnifiedTick>>, what: &str) -> Arc<UnifiedTick> {
    match tokio::time::timeout(EVENT_TIMEOUT, rx.recv()).await {
        Ok(Ok(tick)) => tick,
        Ok(Err(err)) => panic!("{what}: the tick channel closed: {err}"),
        Err(_) => panic!("{what}: no tick within {EVENT_TIMEOUT:?}"),
    }
}

async fn next_book(rx: &mut broadcast::Receiver<Arc<OrderBook>>, what: &str) -> Arc<OrderBook> {
    match tokio::time::timeout(EVENT_TIMEOUT, rx.recv()).await {
        Ok(Ok(book)) => book,
        Ok(Err(err)) => panic!("{what}: the depth channel closed: {err}"),
        Err(_) => panic!("{what}: no book within {EVENT_TIMEOUT:?}"),
    }
}

async fn next_candles(
    rx: &mut broadcast::Receiver<Arc<Vec<OhlcvCandle>>>,
    what: &str,
) -> Arc<Vec<OhlcvCandle>> {
    match tokio::time::timeout(EVENT_TIMEOUT, rx.recv()).await {
        Ok(Ok(candles)) => candles,
        Ok(Err(err)) => panic!("{what}: the candle channel closed: {err}"),
        Err(_) => panic!("{what}: no candles within {EVENT_TIMEOUT:?}"),
    }
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

fn config(exchange: &str, symbol: &str) -> BridgeConfig {
    let mut config = BridgeConfig::default_dev(exchange, symbol);
    config.source = MarketSource::Feed(String::new());
    config
}

/// One pane's bridge on a declared feed.
fn bridge_for(feed: &str, mut config: BridgeConfig) -> Bridge {
    config.source = MarketSource::Feed(feed.to_string());
    Bridge::start(config).expect("the bridge starts")
}

/// A minute-aligned bar and two trade clocks, all in the past so the decoders' clock
/// clamp does not rewrite them.
fn clocks() -> (i64, i64, i64) {
    let now = units::now_ms();
    let bar = now - now.rem_euclid(60_000);
    (bar, bar + 1_000, bar + 2_000)
}

// ---------------------------------------------------------------------------
// 1. Native over the socket — a legacy feeds.json, unchanged
// ---------------------------------------------------------------------------

/// A feed file written before `format` existed: no `format` key, FinTer's own protocol.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_legacy_feeds_file_still_speaks_native_and_reaches_every_pane() {
    let _serial = serial();
    let (bar, trade_ts, ticker_ts) = clocks();

    let mut socket = WsEndpoint::start(vec![
        json!({"op": "hello", "client": "demo-feed"}),
        // A ticker that spells the market the vendor's way: the pane's identity wins.
        json!({"op": "data", "channel": "ticker", "data": {
            "exchange": "BINANCE", "symbol": "BTCUSDT", "price": 47000.5, "amount": 0.0,
            "side": "unknown", "timestamp_ms": ticker_ts, "change_24h_percent": 1.2
        }}),
        json!({"op": "delta", "channel": "trades", "seq": 1, "data": [
            {"price": 47001.0, "amount": 0.5, "side": "buy", "trade_id": "t-1", "timestamp_ms": trade_ts},
            {"price": 47002.0, "amount": 0.25, "side": "sell", "trade_id": "t-2", "timestamp_ms": trade_ts}
        ]}),
        // The same window again: one fill is one row, so this must print nothing.
        json!({"op": "delta", "channel": "trades", "seq": 2, "data": [
            {"price": 47001.0, "amount": 0.5, "side": "buy", "trade_id": "t-1", "timestamp_ms": trade_ts}
        ]}),
        json!({"op": "snapshot", "channel": "orderbook", "data": {
            "bids": [{"price": 47000.0, "quantity": 1.5}],
            "asks": [{"price": 47001.0, "quantity": 2.0}],
            "nonce": 42
        }}),
        json!({"op": "delta", "channel": "orderbook", "data": {
            "bids": [{"price": 47000.0, "quantity": 4.0}, {"price": 46990.0, "quantity": 1.0}],
            "asks": [{"price": 47001.0, "quantity": 0.0}]
        }}),
        json!({"op": "data", "channel": "ohlcv", "data": {
            "timestamp": bar, "open": 46900.0, "high": 47100.0, "low": 46850.0,
            "close": 47000.5, "volume": 12.5
        }}),
    ])
    .await;

    let file = FeedsFile::new(&format!(
        r#"{{"default":"legacy","feeds":[{{"id":"legacy","label":"Written before formats",
             "kind":"ws","url":"{}","channels":["ticker","trades","orderbook","ohlcv"]}}]}}"#,
        socket.url
    ));

    // The regression: no `format` key is `native`, not "unrecognised, skip the feed".
    let declared = file.declared();
    let spec = declared.get("legacy").expect("the feed validates");
    assert_eq!(
        spec.format,
        PayloadFormat::Native,
        "absent format is native"
    );
    assert_eq!(spec.channels.len(), 4);

    let bridge = bridge_for("legacy", config("binance", "BTC/USDT"));
    let mut ticker = bridge.subscribe();
    let mut tape = bridge.subscribe_trades();
    let mut depth = bridge.subscribe_orderbook();
    let mut candles_rx = bridge.subscribe_ohlcv();
    socket.release();

    // -- what FinTer sent: the documented handshake and one subscription per channel --
    socket.expect_frames(5).await;
    let sent = socket.received();
    assert_eq!(
        sent[0]["op"], "hello",
        "a native feed is greeted: {:?}",
        sent[0]
    );
    assert_eq!(sent[0]["client"], "finter");
    let channels: Vec<&str> = sent[1..]
        .iter()
        .map(|frame| frame["channel"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(channels, ["ticker", "trades", "orderbook", "ohlcv"]);
    assert!(sent[1..].iter().all(|frame| frame["op"] == "sub"));
    assert!(
        sent[1..]
            .iter()
            .all(|frame| frame["exchange"] == "binance" && frame["symbol"] == "BTC/USDT")
    );
    let limits: Vec<u64> = sent[1..]
        .iter()
        .map(|frame| frame["limit"].as_u64().unwrap_or_default())
        .collect();
    assert_eq!(limits, [1, 100, 20, 500]);

    // -- ticker: canonical, and relabelled to the pane's own spelling --
    let tick = next_tick(&mut ticker, "native ticker").await;
    assert_eq!(tick.exchange, "binance");
    assert_eq!(tick.symbol, "BTC/USDT");
    assert_eq!(tick.price, 47000.5);
    assert_eq!(tick.timestamp_ms, ticker_ts);
    assert_eq!(tick.change_24h_percent, Some(1.2));

    // -- tape: both fills, in order, with their ids --
    let first = next_tick(&mut tape, "native tape #1").await;
    assert_eq!(first.trade_id.as_deref(), Some("t-1"));
    assert_eq!(first.price, 47001.0);
    assert_eq!(first.side, TradeSide::Buy);
    assert_eq!(first.exchange, "binance");
    assert_eq!(first.symbol, "BTC/USDT");
    let second = next_tick(&mut tape, "native tape #2").await;
    assert_eq!(second.trade_id.as_deref(), Some("t-2"));
    assert_eq!(second.price, 47002.0);
    assert_eq!(second.side, TradeSide::Sell);

    // -- depth: the snapshot, then the delta merged into it --
    let snapshot = next_book(&mut depth, "native book snapshot").await;
    assert_eq!(snapshot.best_bid(), Some(47000.0));
    assert_eq!(snapshot.best_ask(), Some(47001.0));
    assert_eq!(snapshot.nonce, Some(42));
    assert_eq!(snapshot.exchange, "binance");
    assert_eq!(snapshot.symbol, "BTC/USDT");

    let merged = next_book(&mut depth, "native book delta").await;
    assert_eq!(merged.best_bid(), Some(47000.0));
    assert_eq!(merged.bids[0].quantity, 4.0, "the delta replaced the level");
    assert_eq!(merged.bids.len(), 2, "46990.0 was added");
    assert!(
        merged.asks.is_empty(),
        "a zero quantity deletes the ask level"
    );

    // -- candles: one bar, oldest first --
    let batch = next_candles(&mut candles_rx, "native candles").await;
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].timestamp, bar);
    assert_eq!(batch[0].close, 47000.5);
    assert_eq!(batch[0].volume, 12.5);

    // The re-read window was sent before the book and candle frames, and the transport
    // handles frames in order, so their arrival proves the duplicate was suppressed.
    assert!(
        tape.try_recv().is_err(),
        "a re-read fill must not print twice"
    );
}

// ---------------------------------------------------------------------------
// 2. Polygon over the socket — auth/subscribe, XT/A/Q
// ---------------------------------------------------------------------------

/// The handshake the keyboard of a Polygon socket must never see: `{"op":"sub"}`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_polygon_socket_gets_its_own_handshake_and_lands_canonical_values() {
    let _serial = serial();
    let (bar, trade_ts, _ticker_ts) = clocks();
    // Fake, local and never sent anywhere: it only has to reach the auth frame.
    const LOCAL_KEY: &str = "local-placeholder-key";

    let mut socket = WsEndpoint::start(vec![
        // A control frame is silence, not a failure.
        json!({"ev": "status", "status": "auth_success", "message": "authenticated"}),
        json!({"ev": "XT", "pair": "X:BTC/USD", "p": 47000.5, "s": 0.25, "t": trade_ts, "i": "poly-1"}),
        // The same print again: the tape keeps one row.
        json!({"ev": "XT", "pair": "X:BTC/USD", "p": 47000.5, "s": 0.25, "t": trade_ts, "i": "poly-1"}),
        json!({"ev": "Q", "sym": "X:BTC/USD", "bp": 47000.0, "bs": 1.5, "ap": 47002.0, "as": 2.0, "t": trade_ts}),
        json!({"ev": "A", "sym": "X:BTC/USD", "o": 46900.0, "h": 47100.0, "l": 46850.0,
               "c": 47002.0, "v": 12.5, "s": bar, "e": bar + 59_999}),
    ])
    .await;

    let file = FeedsFile::new(&format!(
        r#"{{"feeds":[{{"id":"polygon","label":"Polygon crypto","kind":"ws",
             "format":"polygon","url":"{}","symbol":"X:{{symbol}}",
             "channels":["ticker","trades","orderbook","ohlcv"],
             "headers":{{"apikey":"{LOCAL_KEY}"}}}}]}}"#,
        socket.url
    ));
    assert_eq!(
        file.declared().get("polygon").expect("declared").format,
        PayloadFormat::Polygon
    );

    let bridge = bridge_for("polygon", config("polygon", "BTC/USD"));
    let mut ticker = bridge.subscribe();
    let mut tape = bridge.subscribe_trades();
    let mut depth = bridge.subscribe_orderbook();
    let mut candles_rx = bridge.subscribe_ohlcv();
    socket.release();

    // -- the regression: a vendor socket never sees FinTer's vocabulary --
    // Four channels, but only three distinct subscriptions: the ticker and the tape are
    // both Polygon's `XT.*` class, so that frame is sent once. One auth precedes them.
    wait_until(
        || {
            format!(
                "Polygon's subscribe frames never arrived; the socket received {:?}",
                socket.received()
            )
        },
        || {
            socket
                .received()
                .iter()
                .filter(|frame| frame["action"] == "subscribe")
                .count()
                >= 3
        },
    )
    .await;
    let sent = socket.received();
    assert!(
        sent.iter().all(|frame| frame.get("op").is_none()),
        "a Polygon feed must never receive FinTer's frame vocabulary: {sent:?}"
    );
    assert!(
        sent.iter().all(|frame| frame.get("client").is_none()),
        "and never FinTer's greeting: {sent:?}"
    );
    let classes: Vec<&str> = sent
        .iter()
        .filter(|frame| frame["action"] == "subscribe")
        .map(|frame| frame["params"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        classes,
        ["XT.*", "XQ.*", "XA.*"],
        "one subscribe per distinct class: the crypto set an `X:` symbol selects"
    );
    // The connection authenticates once, before anything it subscribes to: a duplicated
    // `auth` would be a duplicated frame on the wire.
    let auths: Vec<usize> = sent
        .iter()
        .enumerate()
        .filter(|(_, frame)| frame["action"] == "auth")
        .map(|(index, _)| index)
        .collect();
    assert_eq!(auths, [0], "one auth frame, first: {sent:?}");
    assert_eq!(sent[0]["params"], LOCAL_KEY);
    assert!(
        sent[1..].iter().all(|frame| frame["action"] == "subscribe"),
        "nothing but subscriptions follows the auth: {sent:?}"
    );

    // -- tape: one print, canonical, from the vendor's `XT` frame --
    let fill = next_tick(&mut tape, "polygon tape").await;
    assert_eq!(fill.exchange, "polygon");
    assert_eq!(fill.symbol, "BTC/USD");
    assert_eq!(fill.price, 47000.5);
    assert_eq!(fill.amount, 0.25);
    assert_eq!(fill.trade_id.as_deref(), Some("poly-1"));
    assert_eq!(fill.side, TradeSide::Unknown, "Polygon has no taker side");
    assert_eq!(fill.timestamp_ms, trade_ts);

    // -- depth and price from one `Q` quote --
    let book = next_book(&mut depth, "polygon book").await;
    assert_eq!(book.best_bid(), Some(47000.0));
    assert_eq!(book.best_ask(), Some(47002.0));
    assert_eq!(book.bids[0].quantity, 1.5);
    assert_eq!(book.asks[0].quantity, 2.0);
    assert_eq!(book.exchange, "polygon");
    assert_eq!(book.symbol, "BTC/USD");
    let quoted = next_tick(&mut ticker, "polygon quote tick").await;
    assert_eq!(quoted.price, 47001.0, "the mid of the quote");
    assert_eq!(quoted.symbol, "BTC/USD");

    // -- candles: the `A` aggregate is the same aggregate shape as REST --
    let batch = next_candles(&mut candles_rx, "polygon candles").await;
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].timestamp, bar);
    assert_eq!(batch[0].close, 47002.0);
    assert_eq!(batch[0].volume, 12.5);

    // `A` follows the repeated `XT` on the same socket, so receiving it proves the
    // duplicate was seen and suppressed.
    assert!(
        tape.try_recv().is_err(),
        "a re-sent Polygon print must not reach the tape twice"
    );
}

// ---------------------------------------------------------------------------
// 3. REST — a `mapped` vendor and Polygon's aggregates
// ---------------------------------------------------------------------------

/// The REST half of the seam: templates expanded, polled, decoded and published.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rest_feeds_reach_the_panes_through_their_templates() {
    let _serial = serial();
    let (bar, trade_ts, ticker_ts) = clocks();

    let mut routes: Routes = HashMap::new();
    // The mapped vendor: a bare ticker row (the decoder reads the ticker from the body
    // it was handed, not from `rows`), envelope+rows for candles and fills, envelope
    // for the book.
    routes.insert(
        "/venue/ticker".into(),
        vec![json!({"last": 47000.5, "ts": ticker_ts}).to_string()],
    );
    routes.insert(
        "/venue/trades".into(),
        vec![
            json!({"result": {"data": [
                {"last": 47001.0, "size": 0.5, "ts": trade_ts, "side": "buy", "trade_id": "v-1"}
            ]}})
            .to_string(),
            // The next poll re-reads the previous fill beside a newer one: the window
            // overlaps, exactly as a real endpoint's does.
            json!({"result": {"data": [
                {"last": 47001.0, "size": 0.5, "ts": trade_ts, "side": "buy", "trade_id": "v-1"},
                {"last": 47002.0, "size": 0.25, "ts": trade_ts, "side": "sell", "trade_id": "v-2"}
            ]}})
            .to_string(),
        ],
    );
    routes.insert(
        "/venue/book".into(),
        vec![
            json!({"result": {"buys": [[47000.0, 1.5], [46990.0, 1.0]],
                       "sells": [[47001.0, 2.0]], "ts": ticker_ts}})
            .to_string(),
        ],
    );
    routes.insert(
        "/venue/candles".into(),
        vec![
            json!({"result": {"data": [
                {"ts": bar, "o": 46900.0, "h": 47100.0, "l": 46850.0, "c": 47000.5, "v": 12.5},
                {"ts": bar + 60_000, "o": 47000.5, "h": 47150.0, "l": 46950.0, "c": 47120.0, "v": 9.0}
            ]}})
            .to_string(),
        ],
    );
    // Polygon's REST vocabulary: a snapshot ticker and `results[]` aggregates.
    routes.insert(
        "/poly/ticker".into(),
        vec![
            json!({"status": "OK", "ticker": {
                "lastPrice": 47010.0,
                "day": {"o": 46900.0, "h": 47200.0, "l": 46800.0, "c": 47010.0, "v": 1234.5}
            }})
            .to_string(),
        ],
    );
    routes.insert(
        "/poly/aggs".into(),
        vec![
            json!({"status": "OK", "results": [
                {"t": bar, "o": 46900.0, "h": 47100.0, "l": 46850.0, "c": 47000.5, "v": 12.5},
                {"t": bar + 60_000, "o": 47000.5, "h": 47150.0, "l": 46950.0, "c": 47120.0, "v": 9.0}
            ]})
            .to_string(),
        ],
    );

    let http = HttpEndpoint::start(routes);
    let file = FeedsFile::new(&format!(
        r#"{{"feeds":[
            {{"id":"venue-x","label":"Venue X over REST","kind":"rest","format":"mapped",
              "url":"{base}","channels":["ticker","trades","orderbook","ohlcv"],"poll_ms":250,
              "rest":{{"ticker":"{base}/venue/ticker","trades":"{base}/venue/trades",
                       "orderbook":"{base}/venue/book","ohlcv":"{base}/venue/candles"}},
              "mapping":{{"envelope":"result","rows":"data","timestamp":"ts","price":"last",
                         "amount":"size","bids":"buys","asks":"sells",
                         "level_price":"0","level_quantity":"1"}}}},
            {{"id":"polygon-rest","label":"Polygon aggregates","kind":"rest","format":"polygon",
              "url":"{base}","channels":["ticker","ohlcv"],"poll_ms":250,
              "rest":{{"ticker":"{base}/poly/ticker","ohlcv":"{base}/poly/aggs"}}}}
        ]}}"#,
        base = http.base
    ));
    let declared = file.declared();
    assert_eq!(
        declared.get("venue-x").expect("mapped feed").format,
        PayloadFormat::Mapped
    );
    assert_eq!(
        declared.get("polygon-rest").expect("polygon feed").format,
        PayloadFormat::Polygon
    );

    let mut mapped = config("venue-x", "BTC/USDT");
    let mapped_bridge = bridge_for("venue-x", mapped.clone());
    let mut mapped_tape = mapped_bridge.subscribe_trades();
    let mut mapped_depth = mapped_bridge.subscribe_orderbook();
    let mut mapped_candles = mapped_bridge.subscribe_ohlcv();

    mapped = config("polygon", "BTC/USD");
    mapped.trades = false;
    mapped.orderbook = false;
    let polygon_bridge = bridge_for("polygon-rest", mapped);
    let mut polygon_ticker = polygon_bridge.subscribe();
    let mut polygon_candles = polygon_bridge.subscribe_ohlcv();

    // -- mapped: a fill, then the overlapping window's new fill --
    let first = next_tick(&mut mapped_tape, "mapped tape #1").await;
    assert_eq!(first.exchange, "venue-x");
    assert_eq!(first.symbol, "BTC/USDT");
    assert_eq!(first.trade_id.as_deref(), Some("v-1"));
    assert_eq!(first.price, 47001.0);
    assert_eq!(first.amount, 0.5);
    assert_eq!(first.side, TradeSide::Buy);
    assert_eq!(first.timestamp_ms, trade_ts);

    let second = next_tick(&mut mapped_tape, "mapped tape #2").await;
    assert_eq!(
        second.trade_id.as_deref(),
        Some("v-2"),
        "the overlapping poll re-sent v-1; only the new fill may print"
    );
    assert_eq!(second.price, 47002.0);
    assert_eq!(second.side, TradeSide::Sell);
    assert!(
        mapped_tape.try_recv().is_err(),
        "the second poll must not reprint the fill it overlapped"
    );

    // -- mapped: the book, level pairs resolved through the mapping --
    let book = next_book(&mut mapped_depth, "mapped book").await;
    assert_eq!(book.best_bid(), Some(47000.0));
    assert_eq!(book.best_ask(), Some(47001.0));
    assert_eq!(book.bids.len(), 2);
    assert_eq!(book.bids[1].price, 46990.0);
    assert_eq!(book.exchange, "venue-x");
    assert_eq!(book.symbol, "BTC/USDT");

    // -- mapped: candles, oldest first --
    let batch = next_candles(&mut mapped_candles, "mapped candles").await;
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0].timestamp, bar);
    assert_eq!(batch[0].close, 47000.5);
    assert_eq!(batch[1].timestamp, bar + 60_000);
    assert_eq!(batch[1].close, 47120.0);

    // The ticker body was polled too, and it is the pane's identity that reaches it.
    assert!(
        http.hits("/venue/ticker") >= 1,
        "the mapped ticker template was never polled"
    );

    // -- polygon: `lastPrice` as a tick, `results[]` as candles --
    let snapshot = next_tick(&mut polygon_ticker, "polygon rest ticker").await;
    assert_eq!(snapshot.exchange, "polygon");
    assert_eq!(snapshot.symbol, "BTC/USD");
    assert_eq!(snapshot.price, 47010.0);
    assert_eq!(snapshot.open_24h, Some(46900.0));
    let expected_change = (47010.0 - 46900.0) / 46900.0 * 100.0;
    assert!(
        (snapshot.change_24h_percent.expect("a day percent") - expected_change).abs() < 1e-9,
        "the 24h change is derived from the day block: {:?}",
        snapshot.change_24h_percent
    );

    let aggregates = next_candles(&mut polygon_candles, "polygon rest candles").await;
    assert_eq!(aggregates.len(), 2);
    assert_eq!(aggregates[0].timestamp, bar);
    assert_eq!(aggregates[0].close, 47000.5);
    assert_eq!(aggregates[1].timestamp, bar + 60_000);
    assert_eq!(aggregates[1].volume, 9.0);
}
