//! Web display for iPads and other browsers in the local network.
//!
//! Read-only: the page only listens. Nothing a client sends reaches the app, the log or
//! Pro Tools; the router has GET routes only and messages from clients are dropped.
//!
//! The app publishes the display state as JSON on every change and calls [`Server::alive`]
//! while its agent runs. Clients get the state and a heartbeat: the agent's tick time in ms
//! (app clock) as text. When heartbeats stop or come late the page dims after 300 ms
//! (rule 1). Every client keeps only the newest state, so a slow
//! client never holds up the others or the app.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio::sync::watch;

/// Default port; when it is taken the next free one of [`PORT_TRIES`] is used.
pub const DEFAULT_PORT: u16 = 8710;
pub const PORT_TRIES: u16 = 10;
/// A client that does not take a message within this time is dropped.
const SEND_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone)]
struct Channels {
    state: watch::Receiver<Arc<str>>,
    alive: watch::Receiver<u64>,
}

/// Handle to the running server. Cheap to clone.
#[derive(Clone)]
pub struct Server {
    state: Arc<watch::Sender<Arc<str>>>,
    alive: Arc<watch::Sender<u64>>,
    addr: SocketAddr,
}

impl Server {
    /// Listens on all IPv4 interfaces, from `port` on (the next ones when it is taken).
    /// Must be called inside a Tokio runtime.
    pub async fn start(port: u16) -> std::io::Result<Server> {
        let listener = bind(Ipv4Addr::UNSPECIFIED, port).await?;
        let addr = listener.local_addr()?;
        let (state_tx, state_rx) = watch::channel(Arc::<str>::from(""));
        let (alive_tx, alive_rx) = watch::channel(0u64);
        let app = router(Channels {
            state: state_rx,
            alive: alive_rx,
        });
        tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, app).await {
                tracing::warn!("web display stopped: {e}");
            }
        });
        Ok(Server {
            state: Arc::new(state_tx),
            alive: Arc::new(alive_tx),
            addr,
        })
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// New display state (JSON). Clients get it only when it differs from the last one.
    pub fn publish(&self, json: String) {
        self.state.send_if_modified(|s| {
            if **s == *json {
                return false;
            }
            *s = json.into();
            true
        });
    }

    /// The agent is running: clients get a heartbeat with `stamp`, the agent's tick time in
    /// ms (rising). Call it at least every 100 ms.
    pub fn alive(&self, stamp: u64) {
        self.alive.send_replace(stamp);
    }
}

async fn bind(ip: Ipv4Addr, port: u16) -> std::io::Result<TcpListener> {
    let mut last = None;
    for p in port..port.saturating_add(PORT_TRIES) {
        match TcpListener::bind((ip, p)).await {
            Ok(l) => return Ok(l),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no port to try")))
}

fn router(ch: Channels) -> Router {
    Router::new()
        .route("/", get(|| file("text/html; charset=utf-8", INDEX)))
        .route("/display.js", get(|| file("text/javascript", JS)))
        .route("/display.css", get(|| file("text/css", CSS)))
        .route("/wordmark.svg", get(|| file("image/svg+xml", WORDMARK)))
        .route("/favicon.png", get(|| file("image/png", FAVICON)))
        .route(
            "/apple-touch-icon.png",
            get(|| file("image/png", TOUCH_ICON)),
        )
        .route("/ws", get(ws))
        .with_state(ch)
}

const INDEX: &[u8] = include_bytes!("../web/index.html");
const JS: &[u8] = include_bytes!("../web/display.js");
const CSS: &[u8] = include_bytes!("../web/display.css");
const WORDMARK: &[u8] = include_bytes!("../../../assets/brand/takeboard-wordmark-dark.svg");
const FAVICON: &[u8] = include_bytes!("../../../assets/brand/favicon-32.png");
const TOUCH_ICON: &[u8] = include_bytes!("../../../assets/brand/icon-180.png");

async fn file(kind: &'static str, body: &'static [u8]) -> Response {
    (
        [
            (header::CONTENT_TYPE, kind),
            // A new app version must reach the iPads without clearing Safari's cache.
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    )
        .into_response()
}

async fn ws(upgrade: WebSocketUpgrade, State(ch): State<Channels>) -> Response {
    upgrade.on_upgrade(move |socket| client(socket, ch))
}

async fn client(socket: WebSocket, mut ch: Channels) {
    let (mut tx, mut rx) = socket.split();
    // Messages from the page are never used; reading only notices when it goes away.
    let reader = async {
        while let Some(Ok(m)) = rx.next().await {
            if matches!(m, Message::Close(_)) {
                break;
            }
        }
    };
    let writer = async {
        let send = |text: Arc<str>| Message::Text(text.as_ref().into());
        ch.alive.borrow_and_update();
        let first = ch.state.borrow_and_update().clone();
        if !first.is_empty() && !deliver(&mut tx, send(first)).await {
            return;
        }
        loop {
            let msg = tokio::select! {
                r = ch.state.changed() => match r {
                    Ok(()) => send(ch.state.borrow_and_update().clone()),
                    Err(_) => return,
                },
                r = ch.alive.changed() => match r {
                    Ok(()) => {
                        let stamp = *ch.alive.borrow_and_update();
                        Message::Text(stamp.to_string().into())
                    }
                    Err(_) => return,
                },
            };
            if !deliver(&mut tx, msg).await {
                return;
            }
        }
    };
    tokio::select! {
        () = reader => {}
        () = writer => {}
    }
}

async fn deliver(
    tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    msg: Message,
) -> bool {
    matches!(
        tokio::time::timeout(SEND_TIMEOUT, tx.send(msg)).await,
        Ok(Ok(()))
    )
}

/// This computer's IPv4 address in the local network, for the address shown next to the QR
/// code. Asks the routing table only: connecting a UDP socket sends nothing.
pub fn local_ip() -> Option<Ipv4Addr> {
    let s = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match s.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}
