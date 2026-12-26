//! Files of the control page, built into the program.

use axum::extract::Path;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

struct Asset {
    name: &'static str,
    kind: &'static str,
    body: &'static [u8],
}

macro_rules! assets {
    ($($name:literal => $kind:literal),* $(,)?) => {
        &[$(Asset { name: $name, kind: $kind, body: include_bytes!(concat!("../../web/", $name)) }),*]
    };
}

static FILES: &[Asset] = assets! {
    "page.js" => "text/javascript; charset=utf-8",
    "drag.js" => "text/javascript; charset=utf-8",
    "home.js" => "text/javascript; charset=utf-8",
    "sources.js" => "text/javascript; charset=utf-8",
    "board.js" => "text/javascript; charset=utf-8",
    "quotes.js" => "text/javascript; charset=utf-8",
    "weather.js" => "text/javascript; charset=utf-8",
    "music.js" => "text/javascript; charset=utf-8",
    "ai.js" => "text/javascript; charset=utf-8",
    "memory.js" => "text/javascript; charset=utf-8",
    "tools.js" => "text/javascript; charset=utf-8",
    "remotes.js" => "text/javascript; charset=utf-8",
    "screens.js" => "text/javascript; charset=utf-8",
    "settings.js" => "text/javascript; charset=utf-8",
    "start.js" => "text/javascript; charset=utf-8",
    "login.js" => "text/javascript; charset=utf-8",
    "screen.js" => "text/javascript; charset=utf-8",
    "style.css" => "text/css; charset=utf-8",
};

/// The same as in the menu of the desktop.
static ICON: Asset =
    Asset { name: "icon.svg", kind: "image/svg+xml", body: include_bytes!("../../assets/icon/paper-agent.svg") };

fn find(name: &str) -> Option<&'static Asset> {
    FILES.iter().chain([&ICON]).find(|f| f.name == name)
}

/// Shows nothing but the picture, for a tablet or an old phone.
static SCREEN: &str = include_str!("../../web/screen.html");
static INDEX: &str = include_str!("../../web/index.html");
/// Asks other devices for the password.
static LOGIN: &str = include_str!("../../web/login.html");
/// Changes with the files, so a page never mixes two versions.
pub const TAG: &str = concat!("\"", env!("CARGO_PKG_VERSION"), "-", env!("PAPER_AGENT_WEB"), "\"");

const POLICY: &str = "default-src 'self'; img-src 'self' data: blob:; \
    style-src 'self' 'unsafe-inline'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

fn send(headers: &HeaderMap, kind: &'static str, body: &'static [u8]) -> Response {
    let known = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(TAG);
    let common = [(header::ETAG, TAG), (header::CACHE_CONTROL, "no-cache")];
    if known {
        return (StatusCode::NOT_MODIFIED, common).into_response();
    }
    (common, [(header::CONTENT_TYPE, kind)], body).into_response()
}

fn page(mut response: Response) -> Response {
    response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(POLICY));
    response
}

pub async fn index(headers: HeaderMap) -> Response {
    page(send(&headers, "text/html; charset=utf-8", INDEX.as_bytes()))
}

pub async fn screen(headers: HeaderMap) -> Response {
    page(send(&headers, "text/html; charset=utf-8", SCREEN.as_bytes()))
}

/// Stands where the control page is, so it must not be kept in its place.
pub fn login() -> Response {
    page(
        ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], LOGIN)
            .into_response(),
    )
}

pub async fn file(headers: HeaderMap, Path(name): Path<String>) -> Response {
    match find(&name) {
        Some(file) => send(&headers, file.kind, file.body),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pages_only_use_files_that_exist() {
        for part in [INDEX, SCREEN, LOGIN].iter().flat_map(|page| page.split("/static/").skip(1)) {
            let name = part.split('"').next().unwrap();
            assert!(find(name).is_some(), "{name}");
        }
        assert!(FILES.iter().filter(|f| f.name.ends_with(".js")).all(|f| f.kind.starts_with("text/javascript")));
    }
}
