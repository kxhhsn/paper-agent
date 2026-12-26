//! The control page, its API and the connection of the panel.
//!
//! Two kinds of peers exist. Browsers on this computer may do everything.
//! Other devices reach only what a screen needs, unless the user opened the
//! control page to them, perhaps with a password. A computer without a
//! desktop has only the second kind.

mod api;
mod assets;
mod discovery;
mod events;
mod firmware;
pub mod login;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::serve::ListenerExt;
use log::{info, warn};
use parking_lot::Mutex;
use serde_json::json;
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::app::App;
use crate::settings::AppSettings;
use crate::util::Fail;

/// Paths a screen uses. They show and move the dashboard but reveal no
/// settings or keys. `/screen` turns any browser into a screen.
const PANEL: [&str; 5] = ["/api/picture", "/api/touch", "/screen", "/api/screen.png", "/static/screen.js"];

pub struct Server {
    app: Arc<App>,
    running: Mutex<Option<(SocketAddr, watch::Sender<bool>)>>,
    change: tokio::sync::Mutex<()>,
}

impl Server {
    pub fn new(app: Arc<App>) -> Self {
        Self { app, running: Mutex::new(None), change: tokio::sync::Mutex::new(()) }
    }

    pub fn address(&self) -> Option<SocketAddr> {
        self.running.lock().as_ref().map(|(address, _)| *address)
    }

    /// Listen where the settings say, replacing an earlier listener.
    pub async fn listen(&self) -> std::io::Result<SocketAddr> {
        let _change = self.change.lock().await;
        let settings = self.app.core.app();
        let ip = IpAddr::V4(if settings.lan { Ipv4Addr::UNSPECIFIED } else { Ipv4Addr::LOCALHOST });
        let wanted = SocketAddr::new(ip, settings.port);
        let old = self.running.lock().take();
        if let Some((address, stop)) = old {
            if address == wanted {
                *self.running.lock() = Some((address, stop));
                return Ok(address);
            }
            let _ = stop.send(true);
        }
        let listener = self.bind(wanted).await?;
        let address = listener.local_addr()?;
        let (stop, mut stopped) = watch::channel(false);
        let service = router(self.app.clone()).into_make_service_with_connect_info::<SocketAddr>();
        // Small answers must leave at once; the panel waits for them.
        let listener = listener.tap_io(|socket| {
            let _ = socket.set_nodelay(true);
        });
        if settings.lan {
            let (mut stopped, id) = (stop.subscribe(), settings.id.clone());
            tokio::spawn(async move {
                tokio::select! {
                    _ = discovery::answer(address.port(), id) => {}
                    _ = stopped.wait_for(|s| *s) => {}
                }
            });
        }
        tokio::spawn(async move {
            let stop = async move {
                let _ = stopped.wait_for(|s| *s).await;
            };
            if let Err(e) = axum::serve(listener, service).with_graceful_shutdown(stop).await {
                warn!("网页服务停止：{e}");
            }
        });
        *self.running.lock() = Some((address, stop));
        let lan = self.app.lan_address().filter(|_| settings.server);
        info!("控制页面：{}", lan.unwrap_or_else(|| format!("http://127.0.0.1:{}", address.port())));
        Ok(address)
    }

    /// Bind the wanted port. If another program holds it, use a nearby one so
    /// that the user can still open the page and change the setting.
    async fn bind(&self, wanted: SocketAddr) -> std::io::Result<TcpListener> {
        let mut last = None;
        for _ in 0..20 {
            match TcpListener::bind(wanted).await {
                Ok(listener) => return Ok(listener),
                // Our own earlier listener may need a moment to close.
                Err(e) => last = Some(e),
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        for port in (1..=20).filter_map(|i| wanted.port().checked_add(i)) {
            if let Ok(listener) = TcpListener::bind(SocketAddr::new(wanted.ip(), port)).await {
                warn!("端口 {} 已被其他程序占用，暂时使用 {port}。", wanted.port());
                return Ok(listener);
            }
        }
        Err(last.unwrap_or_else(|| std::io::ErrorKind::AddrInUse.into()))
    }
}

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(assets::index))
        .route("/screen", get(assets::screen))
        .route("/static/{name}", get(assets::file))
        .route("/api/login", get(login::status).post(login::enter))
        .route("/api/login/leave", post(login::leave))
        .route("/api/login/password", post(login::change))
        .route("/api/state", get(events::state))
        .route("/api/events", get(events::socket))
        .route("/api/picture", get(api::frame))
        .route("/api/screen.png", get(api::frame))
        .route("/api/preview.png", get(api::preview))
        .route("/api/touch", post(api::touch))
        .route("/api/preview/touch", post(api::touch))
        .route("/api/action", post(api::action))
        .route("/api/talk", post(api::talk))
        .route("/api/config", post(api::config))
        .route("/api/online/models", post(api::models))
        .route("/api/online/test", post(api::test_online))
        .route("/api/online/voice", post(api::test_voice))
        .route("/api/places", get(api::places).post(api::add_place))
        .route("/api/quotes", get(api::quote_search))
        .route("/api/quotes/own", get(api::own_quotes).post(api::own_quotes_change))
        .route("/api/sources", get(api::sources).post(api::sources_change))
        .route("/api/remotes", get(api::remotes))
        .route("/api/screens", post(api::screens))
        .route("/api/tools", get(api::catalog))
        .route("/api/mcp", get(api::mcp_list).post(api::mcp_change))
        .route("/api/endpoints", get(api::endpoints).post(api::endpoints_change))
        .route("/api/endpoints/test", post(api::endpoints_test))
        .route("/api/music/search", post(api::music_search))
        .route("/api/music/play", post(api::music_play))
        .route("/api/music/cover", get(api::music_cover))
        .route("/api/music/library", get(api::music_library))
        .route("/api/music/folders", get(api::music_folders))
        .route("/api/music/volume", post(api::music_volume))
        .route("/api/music/browse", post(api::music_browse))
        .route("/api/music/seek", post(api::music_seek))
        .route("/api/music/shelf", get(api::music_shelf))
        .route("/api/music/source", post(api::music_source))
        .route("/api/music/stations", get(api::stations))
        .route("/api/music/station", post(api::station))
        .route("/api/music/server", post(api::music_server))
        .route("/api/music/account", post(api::music_account))
        .route("/api/memory", get(api::memory).post(api::memory_change))
        .route("/api/app", get(api::app_info).post(api::app_change))
        .route("/api/app/action", post(api::app_action))
        .route("/api/app/log", get(api::log))
        .route("/api/firmware", get(firmware::overview))
        .route("/api/releases", post(firmware::releases))
        .route("/api/app/update", post(firmware::update))
        .route("/api/firmware/flash", post(firmware::flash))
        .route("/api/firmware/wifi", post(firmware::wifi))
        .layer(DefaultBodyLimit::max(256 * 1024))
        .route("/api/firmware/file", post(firmware::file).layer(DefaultBodyLimit::max(17 * 1024 * 1024)))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

/// Whether somebody sits in front of this computer. A program on it that
/// passes requests on speaks for others.
fn is_here(peer: SocketAddr, headers: &HeaderMap, settings: &AppSettings) -> bool {
    !settings.server && peer.ip().to_canonical().is_loopback() && !login::passed_on(headers)
}

/// Whether a visitor may use the control page.
fn may_enter(app: &App, peer: SocketAddr, headers: &HeaderMap) -> bool {
    let settings = app.core.app();
    let free = !settings.server && !app.login.is_set();
    is_here(peer, headers, &settings) || settings.lan && settings.web_control && (free || app.login.knows(headers))
}

/// Check who is asking before anything else happens.
async fn guard(
    State(app): State<Arc<App>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, request: Request, next: Next,
) -> Response {
    let mut response = match refuse(&app, peer, &request) {
        Some(refusal) => refusal,
        None => next.run(request).await,
    };
    let headers = response.headers_mut();
    // No other site may embed or read anything from here.
    headers.insert("cross-origin-resource-policy", HeaderValue::from_static("same-origin"));
    headers.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    if !headers.contains_key(header::CACHE_CONTROL) {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

/// The answer to a request that is not allowed.
fn refuse(app: &App, peer: SocketAddr, request: &Request) -> Option<Response> {
    let settings = app.core.app();
    let (headers, path) = (request.headers(), request.uri().path());
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    let refusal = |status, text: &str| Some(if path == "/" { page(status, text) } else { error(status, text) });
    let (here, screen) = (is_here(peer, headers, &settings), PANEL.contains(&path));
    // Without a password the name in the address is all that tells the user's
    // own page from one that somebody else has pointed at this computer.
    if !trusted_host(host, &settings.allowed_hosts) && (here || screen || !app.login.is_set()) {
        return refusal(StatusCode::BAD_REQUEST, "请使用 IP 地址打开，或在“设置”中添加这个主机名。");
    }
    // Connections from before the setting was turned off may still be open.
    if !here && !settings.lan {
        return refusal(StatusCode::FORBIDDEN, "局域网连接已关闭。");
    }
    if !here && !screen {
        if !settings.web_control {
            let text = "其他设备的网页控制没有启用。请在电脑上的 Paper Agent「设置」中启用「远程网页控制」。";
            return refusal(StatusCode::FORBIDDEN, text);
        }
        if !path.starts_with("/static/") && path != "/api/login" && !may_enter(app, peer, headers) {
            let page = path == "/";
            return Some(if page { assets::login() } else { error(StatusCode::UNAUTHORIZED, "请先登录。") });
        }
    }
    if settings.server && path == "/api/app/update" {
        return refusal(StatusCode::FORBIDDEN, "请在主机上重新运行安装命令来更新。");
    }
    if !here && !settings.server && matches!(path, "/api/app/action" | "/api/app/update") {
        return refusal(StatusCode::FORBIDDEN, "这个操作只能在运行 Paper Agent 的电脑上进行。");
    }
    if request.method() == Method::POST && !same_origin(headers, host) {
        return refusal(StatusCode::FORBIDDEN, "请从管理页面操作。");
    }
    None
}

/// A page that only says something.
fn page(status: StatusCode, text: &str) -> Response {
    let page = format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width\"><title>Paper Agent</title>\
        <body style=\"font:18px/1.7 sans-serif;max-width:28em;margin:20vh auto;padding:0 1em\">{text}"
    );
    (status, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], page).into_response()
}

/// A host name under someone else's control could be pointed at this computer
/// after its page was loaded. Addresses and `localhost` cannot.
fn trusted_host(header: &str, extra: &[String]) -> bool {
    let host = header.trim().to_ascii_lowercase();
    let name = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        match host.split_once(':') {
            Some((name, port)) if !port.contains(':') => name,
            _ => &host,
        }
    };
    // The name of this computer itself, as routers and mDNS spread it.
    let own = name.strip_suffix(".local").or(name.strip_suffix(".lan")).unwrap_or(name) == own_name();
    name == "localhost" || own || name.parse::<IpAddr>().is_ok() || extra.iter().any(|e| e == name)
}

/// The name of this computer without a domain, or one that nothing is called.
fn own_name() -> &'static str {
    static NAME: LazyLock<String> = LazyLock::new(|| {
        let name = match std::fs::read_to_string("/proc/sys/kernel/hostname") {
            Ok(name) => name,
            Err(_) => std::env::var("COMPUTERNAME").unwrap_or_default(),
        };
        let name = name.trim().split('.').next().unwrap_or("").to_ascii_lowercase();
        if name.is_empty() { " ".into() } else { name }
    });
    &NAME
}

/// Changes are only accepted from this program's own pages, or from a device
/// that is not a browser.
fn same_origin(headers: &HeaderMap, host: &str) -> bool {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let site = matches!(text("sec-fetch-site"), None | Some("same-origin" | "none"));
    let origin = match text("origin") {
        None => true,
        Some(origin) => origin.split_once("://").is_some_and(|(_, h)| h.eq_ignore_ascii_case(host)),
    };
    let kind = text("content-type").unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    // Browsers ask for permission before sending these types to another site.
    site && origin && matches!(kind.as_str(), "application/json" | "application/octet-stream")
}

fn error(status: StatusCode, text: &str) -> Response {
    (
        status,
        axum::response::AppendHeaders([(header::CONTENT_TYPE, "application/json")]),
        json!({"error": text}).to_string(),
    )
        .into_response()
}

/// A failure as the page expects it.
pub struct Refusal(Fail);

impl From<Fail> for Refusal {
    fn from(fail: Fail) -> Self {
        Self(fail)
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.0.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        error(status, self.0.text())
    }
}

fn bytes(kind: &'static str, body: impl Into<Body>) -> Response {
    Response::builder().header(header::CONTENT_TYPE, kind).body(body.into()).expect("valid response")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_that_cannot_be_rebound() {
        let extra = ["paper.local".to_string()];
        for ok in ["192.168.1.10:8765", "127.0.0.1", "[::1]:8765", "localhost:8765", "LOCALHOST", "Paper.local:80"] {
            assert!(trusted_host(ok, &extra), "{ok}");
        }
        for bad in
            ["evil.example:8765", "", "localhost.evil.example", "paper.local.evil", "[evil]", "127.0.0.1.evil.example"]
        {
            assert!(!trusted_host(bad, &extra), "{bad}");
        }
    }

    #[test]
    fn changes_need_the_own_page() {
        let headers = |list: &[(&'static str, &str)]| {
            let mut map = HeaderMap::new();
            for (name, value) in list {
                map.insert(*name, value.parse().unwrap());
            }
            map
        };
        let host = "192.168.1.10:8765";
        let json = ("content-type", "application/json; charset=utf-8");
        assert!(same_origin(&headers(&[json]), host), "the panel sends no origin");
        assert!(same_origin(
            &headers(&[json, ("origin", "http://192.168.1.10:8765"), ("sec-fetch-site", "same-origin")]),
            host
        ));
        assert!(!same_origin(&headers(&[json, ("origin", "http://evil.example")]), host));
        assert!(!same_origin(&headers(&[json, ("sec-fetch-site", "cross-site")]), host));
        assert!(!same_origin(&headers(&[("content-type", "text/plain")]), host));
        assert!(!same_origin(&headers(&[]), host));
    }
}
