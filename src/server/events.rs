//! Live updates for the control page.
//!
//! The state is sent in parts, and after the first message only the parts that
//! changed.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};

use super::assets::TAG;
use super::bytes;
use crate::app::App;
use crate::core::pages::SHARED;

type Parts = Vec<(&'static str, String)>;

async fn parts(app: &App) -> Parts {
    // The page reloads its preview when this number changes.
    let (_, frame) = app.core.show(SHARED).await;
    let mut parts: Parts = app.core.snapshot().into_iter().map(|(name, value)| (name, value.to_string())).collect();
    parts.push(("frame", frame.to_string()));
    // Already in quotes. A page that is still open after an upgrade loads itself again.
    parts.push(("build", TAG.to_string()));
    parts.extend(app.live_parts().into_iter().map(|(name, value)| (name, value.to_string())));
    parts
}

fn object(parts: &[(&'static str, String)]) -> String {
    let fields: Vec<String> = parts.iter().map(|(name, value)| format!("\"{name}\":{value}")).collect();
    format!("{{{}}}", fields.join(","))
}

pub async fn state(State(app): State<Arc<App>>) -> Response {
    bytes("application/json", object(&parts(&app).await))
}

pub async fn socket(
    State(app): State<Arc<App>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let host = text(header::HOST).unwrap_or("");
    // Browsers let any page open a socket, so the origin has to be checked.
    let own =
        text(header::ORIGIN).is_none_or(|o| o.split_once("://").is_some_and(|(_, h)| h.eq_ignore_ascii_case(host)));
    if !own {
        return StatusCode::FORBIDDEN.into_response();
    }
    let headers = headers.clone();
    upgrade.max_message_size(4096).on_upgrade(async move |socket| {
        serve(&app, socket, || super::may_enter(&app, peer, &headers)).await;
    })
}

async fn serve(app: &Arc<App>, mut socket: WebSocket, may_enter: impl Fn() -> bool) {
    let _viewer = app.core.viewer();
    let mut versions = app.core.versions();
    let mut known: HashMap<&'static str, String> = HashMap::new();
    loop {
        versions.borrow_and_update();
        // The page may have been closed to other devices meanwhile, or the
        // password changed.
        if !may_enter() {
            return;
        }
        let changed: Parts =
            parts(app).await.into_iter().filter(|(name, value)| known.get(name) != Some(value)).collect();
        if !changed.is_empty() {
            let message = object(&changed);
            known.extend(changed);
            if socket.send(Message::Text(message.into())).await.is_err() {
                return;
            }
        }
        loop {
            tokio::select! {
                changed = versions.changed() => {
                    if changed.is_err() { return; }
                    break;
                }
                message = socket.recv() => match message {
                    Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                    Some(Ok(_)) => {}
                },
            }
        }
    }
}
