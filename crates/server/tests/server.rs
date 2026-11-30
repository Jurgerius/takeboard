//! The web display server: what a page gets, and that pages cannot send anything in.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use server::{ALIVE, Server};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Page = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn start() -> Server {
    // Port 0: the system picks a free one, so tests can run in parallel.
    Server::start(0).await.expect("server starts")
}

async fn page(s: &Server) -> Page {
    let url = format!("ws://127.0.0.1:{}/ws", s.port());
    tokio_tungstenite::connect_async(url)
        .await
        .expect("connects")
        .0
}

async fn next_text(p: &mut Page) -> String {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(2), p.next())
            .await
            .expect("a message within 2 s")
            .expect("open")
            .expect("valid");
        if let Message::Text(t) = m {
            return t.to_string();
        }
    }
}

/// Next state message, skipping heartbeats.
async fn next_state(p: &mut Page) -> String {
    loop {
        let t = next_text(p).await;
        if t != ALIVE {
            return t;
        }
    }
}

#[tokio::test]
async fn new_page_gets_the_current_state_at_once() {
    let s = start().await;
    s.publish(r#"{"take":12}"#.into());
    let mut p = page(&s).await;
    assert_eq!(next_text(&mut p).await, r#"{"take":12}"#);
}

#[tokio::test]
async fn page_gets_changes_and_heartbeats() {
    let s = start().await;
    s.publish("a".into());
    let mut p = page(&s).await;
    assert_eq!(next_text(&mut p).await, "a");
    s.alive();
    assert_eq!(next_text(&mut p).await, ALIVE);
    s.publish("b".into());
    assert_eq!(next_text(&mut p).await, "b");
}

#[tokio::test]
async fn no_heartbeat_without_alive() {
    // The page dims on its own only if heartbeats stop when the app's agent stops.
    let s = start().await;
    s.publish("a".into());
    let mut p = page(&s).await;
    assert_eq!(next_text(&mut p).await, "a");
    let quiet = tokio::time::timeout(Duration::from_millis(400), p.next()).await;
    assert!(quiet.is_err(), "nothing is sent without alive()");
}

#[tokio::test]
async fn page_opened_after_the_agent_stopped_gets_no_heartbeat() {
    // Codex review, PR #4: the agent stops during REC; a page opened (or reloaded) after
    // that gets the last state for the take list, but no heartbeat, so it stays dimmed.
    // The page counts only heartbeats as proof that the state is current (display.js).
    let s = start().await;
    s.publish(r#"{"rec":true}"#.into());
    let mut old = page(&s).await;
    assert_eq!(next_text(&mut old).await, r#"{"rec":true}"#);
    for _ in 0..3 {
        s.alive();
        assert_eq!(next_text(&mut old).await, ALIVE);
    }
    // Heartbeats stop here.
    let mut late = page(&s).await;
    assert_eq!(next_text(&mut late).await, r#"{"rec":true}"#);
    let quiet = tokio::time::timeout(Duration::from_millis(400), late.next()).await;
    assert!(quiet.is_err(), "no old heartbeat is replayed to a new page");
}

#[tokio::test]
async fn messages_from_a_page_are_ignored() {
    let s = start().await;
    s.publish("a".into());
    let mut p = page(&s).await;
    assert_eq!(next_text(&mut p).await, "a");
    p.send(Message::Text("set_next_take 100".into()))
        .await
        .unwrap();
    p.send(Message::Binary(vec![1, 2, 3].into())).await.unwrap();
    s.alive();
    assert_eq!(next_text(&mut p).await, ALIVE);
    s.publish("b".into());
    assert_eq!(next_text(&mut p).await, "b");
}

#[tokio::test]
async fn a_slow_page_does_not_hold_up_the_others() {
    let s = start().await;
    s.publish("start".into());
    // Never reads: its socket buffers fill up.
    let _stuck = page(&s).await;
    let mut p = page(&s).await;
    assert_eq!(next_text(&mut p).await, "start");
    let big = "x".repeat(256 * 1024);
    for i in 0..100 {
        s.publish(format!("{i}{big}"));
        s.alive();
        tokio::task::yield_now().await;
    }
    s.publish("last".into());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let t = next_state(&mut p).await;
        if t == "last" {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the last state arrives"
        );
    }
}

#[tokio::test]
async fn taken_port_moves_to_the_next_one() {
    let a = start().await;
    let b = Server::start(a.port())
        .await
        .expect("starts on another port");
    assert_ne!(a.port(), b.port());
    assert!(b.port() > a.port() && b.port() < a.port() + server::PORT_TRIES);
}

#[tokio::test]
async fn page_and_its_files_are_served_and_nothing_else() {
    let s = start().await;
    for (path, kind) in [
        ("/", "text/html"),
        ("/display.js", "text/javascript"),
        ("/display.css", "text/css"),
        ("/wordmark.svg", "image/svg+xml"),
        ("/favicon.png", "image/png"),
        ("/apple-touch-icon.png", "image/png"),
    ] {
        let (status, head) = http(&s, "GET", path).await;
        assert_eq!(status, 200, "{path}");
        assert!(
            head.to_ascii_lowercase()
                .contains(&format!("content-type: {kind}")),
            "{path}"
        );
    }
    assert_eq!(http(&s, "GET", "/nothing").await.0, 404);
    assert_eq!(http(&s, "POST", "/").await.0, 405);
}

async fn http(s: &Server, method: &str, path: &str) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut c = TcpStream::connect(("127.0.0.1", s.port())).await.unwrap();
    c.write_all(
        format!(
            "{method} {path} HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let mut out = Vec::new();
    c.read_to_end(&mut out).await.unwrap();
    let text = String::from_utf8_lossy(&out).into_owned();
    let status = text[9..12].parse().unwrap();
    let head = text.split("\r\n\r\n").next().unwrap_or("").to_string();
    (status, head)
}
