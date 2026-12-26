//! Requests of the control page and of the screens.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{ConnectInfo, Query, RawQuery, State};
use axum::http::{HeaderMap, HeaderName, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Refusal, bytes};
use crate::ai;
use crate::app::App;
use crate::config::{Role, Symbol, screen_id};
use crate::core::pages::{SHARED, START};
use crate::core::shelves::Shelf;
use crate::core::tools::Outcome;
use crate::core::{ScreenInfo, Standing};
use crate::memory::Turn;
use crate::music::online::Provider;
use crate::queries;
use crate::recall;
use crate::remote::{self, profiles};
use crate::sources;
use crate::util::{Fail, chars, clip, printable, wall_clock};
use crate::weather::places::{self, Place};
use crate::{music, quotes};

type Shared = State<Arc<App>>;
type Answer = Result<Json<Value>, Refusal>;
type Peer = ConnectInfo<SocketAddr>;

fn text<'a>(data: &'a Value, name: &str) -> &'a str {
    data[name].as_str().unwrap_or("")
}

fn done() -> Answer {
    Ok(Json(json!({"ok": true})))
}

/// Words of a search.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Words {
    q: String,
    from: usize,
}

/// The songs a source offers; `again` reads them anew.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Wanted {
    source: String,
    again: String,
}

// -------------------------------------------------------------- screens

/// The picture for a screen. An unchanged picture is answered without a body.
/// With `wait` the answer is held back for up to that many seconds until there
/// is a new picture, so that it arrives at once and nothing is sent meanwhile.
/// `X-Idle` tells the screen when it may clean itself and save power.
pub async fn frame(
    State(app): Shared, ConnectInfo(peer): Peer, uri: Uri, headers: HeaderMap, RawQuery(query): RawQuery,
) -> Response {
    let info = screen_info(&headers);
    let screen = screen_name(&headers, peer);
    if headers.contains_key("x-paper-ask") {
        app.core.screen_returns(&screen);
    }
    app.core.screen_seen(&screen, peer.ip(), info.clone());
    let query = query.unwrap_or_default();
    let number = |name: &str| query.split('&').find_map(|p| p.strip_prefix(name)).and_then(|v| v.parse::<i64>().ok());
    let known = number("after=");
    let deadline = Instant::now() + Duration::from_secs(number("wait=").unwrap_or(0).clamp(0, 12) as u64);
    let mut versions = app.core.versions();
    let picture = loop {
        versions.borrow_and_update();
        // It may have been removed while it waited.
        if let Some(answer) = turned_away(app.core.standing(&screen)) {
            return ([("x-clock", wall_clock().to_string())], answer).into_response();
        }
        // The user may give this screen another page while it waits.
        let (picture, current) = app.core.show(&screen).await;
        if known != Some(current as i64) {
            break picture;
        }
        // Even a timer that has run out costs a millisecond.
        let over = Instant::now() >= deadline;
        if over || !matches!(tokio::time::timeout_at(deadline.into(), versions.changed()).await, Ok(Ok(()))) {
            app.core.screen_seen(&screen, peer.ip(), info);
            return (StatusCode::NOT_MODIFIED, about_picture(&app, &screen, current)).into_response();
        }
    };
    let frames = &app.core.frames;
    if uri.path() == "/api/screen.png" {
        let (version, body) = frames.png(&picture);
        return (about_picture(&app, &screen, version), bytes("image/png", body)).into_response();
    }
    let answer = frames.answer(&picture, known.and_then(|v| v.try_into().ok()));
    let mut about = about_picture(&app, &screen, answer.version);
    about.extend(answer.base.map(|base| (HeaderName::from_static("x-frame-base"), base.into())));
    (about, bytes("application/octet-stream", answer.body)).into_response()
}

/// What a screen is told beside its picture: which one it is, how long nobody
/// used it, the time for when it is alone, and whose it is.
fn about_picture(app: &App, screen: &str, version: u64) -> HeaderMap {
    let mut about = HeaderMap::new();
    about.insert("x-frame-version", version.into());
    about.insert("x-idle", app.core.idle(screen).into());
    about.insert("x-clock", wall_clock().into());
    about.extend(app.core.app().id.parse().map(|id| (HeaderName::from_static("x-agent-id"), id)));
    about
}

/// What a screen gets that may not show anything. The user has to agree to
/// every one, because whoever is in the network could ask.
fn turned_away(standing: Standing) -> Option<Response> {
    let (status, state, text) = match standing {
        Standing::Added => return None,
        Standing::Waiting => {
            (StatusCode::FORBIDDEN, "waiting", "等待添加。请在电脑上的 Paper Agent“屏幕”页中点击“添加”。")
        }
        Standing::Refused => (StatusCode::GONE, "refused", "这块屏幕已从 Paper Agent 中移除。"),
    };
    Some((status, [("x-screen", state)], Json(json!({"error": text}))).into_response())
}

/// How a screen is told from others: by what it calls itself, or by its
/// address in the network if it is a browser.
fn screen_name(headers: &HeaderMap, peer: SocketAddr) -> String {
    let given = headers.get("x-paper-id").and_then(|v| v.to_str().ok()).map(str::to_ascii_lowercase);
    given.filter(|id| screen_id(id)).unwrap_or_else(|| format!("ip:{}", peer.ip().to_canonical()))
}

/// What the firmware tells about its device with every request.
fn screen_info(headers: &HeaderMap) -> Option<ScreenInfo> {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let short =
        |t: &str| if t.len() <= 24 && t.bytes().all(|b| b.is_ascii_graphic()) { t.to_string() } else { String::new() };
    let firmware = text("user-agent").and_then(|a| a.strip_prefix("PaperAgentFirmware/")).map(short);
    let model = text("x-paper-model").map(short);
    if firmware.is_none() && model.is_none() {
        return None;
    }
    Some(ScreenInfo {
        model: model.unwrap_or_default(),
        firmware: firmware.unwrap_or_default(),
        battery: text("x-paper-battery").and_then(|v| v.parse().ok()).filter(|b| *b <= 100),
        // The signal always trembles a little; only real changes are shown.
        signal: text("x-paper-signal")
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|s| (-120..0).contains(s))
            .map(|s| s / 5 * 5),
    })
}

/// What a screen shows right now, for the control page.
pub async fn preview(State(app): Shared, RawQuery(query): RawQuery) -> Response {
    let query = query.unwrap_or_default();
    let screen = query.split('&').find_map(|p| p.strip_prefix("screen=")).unwrap_or("");
    let start = query.split('&').any(|p| p == "page=home");
    let (picture, _) = app.core.show(&if start { START.into() } else { screen.replace("%3A", ":") }).await;
    bytes("image/png", app.core.frames.png(&picture).1)
}

pub async fn touch(
    State(app): Shared, ConnectInfo(peer): Peer, uri: Uri, headers: HeaderMap, Json(data): Json<Value>,
) -> Answer {
    let screen = if uri.path() == "/api/touch" {
        let screen = screen_name(&headers, peer);
        if app.core.screen_seen(&screen, peer.ip(), None) != Standing::Added {
            return Err(Fail::Input("这块屏幕还没有添加。".into()).into());
        }
        screen
    } else {
        text(&data, "screen").to_string()
    };
    let view = app.core.view_of(&screen);
    let core = app.core.clone();
    let (Some(x), Some(y)) = (data["x"].as_i64(), data["y"].as_i64()) else {
        return Err(Fail::Input("坐标越界".into()).into());
    };
    let (x, y) = (x.clamp(-1, 5000) as i32, y.clamp(-1, 5000) as i32);
    let work = tokio::spawn(async move { core.on_touch(&view, x, y).await });
    // A screen sends its next touch only after this answer, and a station or
    // the page of a music service may take many seconds.
    if let Ok(Ok(result)) = tokio::time::timeout(Duration::from_millis(500), work).await {
        result?;
    }
    done()
}

/// Look for screens in the network, and add or remove them.
pub async fn screens(State(app): Shared, Json(data): Json<Value>) -> Answer {
    match text(&data, "operation") {
        "find" => {
            let found = app.find_screens(text(&data, "address").trim()).await?;
            return Ok(Json(json!({"found": found})));
        }
        "add" => app.add_screen(&data).await?,
        "remove" => app.core.remove_screen(text(&data, "id"))?,
        _ => return Err(Fail::Input("不支持此操作。".into()).into()),
    }
    done()
}

pub async fn action(State(app): Shared, Json(data): Json<Value>) -> Answer {
    let view = app.core.view_of(text(&data, "screen"));
    app.core.action(&view, text(&data, "action"), false).await?;
    done()
}

/// A typed question, answered like a spoken one.
pub async fn talk(State(app): Shared, Json(data): Json<Value>) -> Answer {
    app.core.ask(text(&data, "text"))?;
    done()
}

// ------------------------------------------------------------- settings

pub async fn config(State(app): Shared, Json(data): Json<Value>) -> Answer {
    Ok(Json(app.core.set_config(&data)?))
}

pub async fn models(State(app): Shared, Json(data): Json<Value>) -> Answer {
    let models = if text(&data, "role") == "local" {
        let base = crate::urls::plain_base(text(&data, "base_url"))?;
        app.core.ai.local_models(&base).await?
    } else {
        let role = Role::parse(data["role"].as_str().unwrap_or("chat"));
        let role = role.ok_or_else(|| Fail::Input("请检查模型用途、基础地址和 API 密钥格式。".into()))?;
        let key = entered_key(&data["api_key"])?;
        app.core.ai.list_models(role, text(&data, "base_url"), &key).await?
    };
    Ok(Json(json!({"models": models})))
}

/// A key typed into the page, or empty to use the saved one.
fn entered_key(value: &Value) -> Result<String, Fail> {
    match value {
        Value::Null => Ok(String::new()),
        Value::String(key) if key.is_empty() => Ok(String::new()),
        key => ai::keys::valid(key),
    }
}

pub async fn test_online(State(app): Shared, Json(data): Json<Value>) -> Answer {
    if text(&data, "online_base_url").is_empty() || text(&data, "online_model").is_empty() {
        return Err(Fail::Input("请先填写在线 AI 地址和对话模型。".into()).into());
    }
    let key = entered_key(&data["online_api_key"])?;
    // Only the fields of the chat service matter for this test.
    let fields = json!({"ai_provider": "online", "online_base_url": data["online_base_url"],
        "online_model": data["online_model"], "asr_provider": "auto", "tts_provider": "auto"});
    let config = app.core.config().with(&fields)?;
    let started = Instant::now();
    app.core.ai.test_connection(&config, &key).await?;
    let elapsed = started.elapsed().as_millis() as u64;
    Ok(Json(json!({"ok": true, "latency_ms": elapsed, "message": "连接成功。"})))
}

/// Say something with the voice of these settings, which need not be saved,
/// and see what the recognition makes of it.
pub async fn test_voice(State(app): Shared, Json(data): Json<Value>) -> Answer {
    let config = app.core.config().with(&data)?;
    Ok(Json(json!(app.core.ai.try_voice(&config).await?)))
}

pub async fn places(State(app): Shared, Query(words): Query<Words>) -> Answer {
    let found = places::search(&app.core.http, &words.q, true).await.map_err(Fail::from)?;
    Ok(Json(json!({"places": found})))
}

/// Add a city that was picked from the results of a search.
pub async fn add_place(State(app): Shared, Json(data): Json<Value>) -> Answer {
    let place = Place::read(&data).ok_or_else(|| Fail::Input("请从搜索结果里选择城市。".into()))?;
    let config = app.core.config();
    let mut name = place.name.clone();
    // Another place of the same name gets its region added.
    if config.cities.contains(&name) {
        let region = place.region.split(' ').next().unwrap_or("").trim_end_matches(['省', '市']);
        name = format!("{region}{name}");
    }
    if config.cities.contains(&name) {
        return Err(Fail::Input("这个城市已经添加过了。".into()).into());
    }
    let mut cities = config.cities.clone();
    cities.push(name.clone());
    app.core.places.keep(&name, place);
    Ok(Json(app.core.set_config(&json!({"cities": cities}))?))
}

pub async fn quote_search(State(app): Shared, Query(words): Query<Words>) -> Json<Value> {
    let config = app.core.config();
    Json(json!({"quotes": quotes::public::search(app.core.market(&config), &words.q).await}))
}

/// The services for weather and prices, and how they are doing.
pub async fn sources(State(app): Shared) -> Json<Value> {
    Json(json!({"groups": app.core.sources.public(&app.core.config())}))
}

/// Try services, or keep the key of one.
pub async fn sources_change(State(app): Shared, Json(data): Json<Value>) -> Answer {
    let core = &app.core;
    let id = text(&data, "id");
    let message = match text(&data, "operation") {
        "test" => {
            let kind = sources::Kind::parse(text(&data, "kind"));
            let kind = kind.ok_or_else(|| Fail::Input("请选择有效的数据源。".into()))?;
            core.try_sources(kind).await;
            String::new()
        }
        "save" => {
            // A key that does not work is not kept.
            let (source, access) = core.sources.check(id, &data)?;
            let found = core.try_weather(source, &access).await?;
            core.sources.save(id, Some(access))?;
            core.sources_changed();
            found
        }
        "delete" => {
            core.sources.save(id, None)?;
            core.sources_changed();
            String::new()
        }
        _ => return Err(Fail::Input("不支持此操作。".into()).into()),
    };
    Ok(Json(json!({"message": message, "groups": core.sources.public(&core.config())})))
}

/// Prices from addresses of the user's own.
pub async fn own_quotes(State(app): Shared) -> Json<Value> {
    Json(json!({"items": app.core.own_quotes.public()}))
}

pub async fn own_quotes_change(State(app): Shared, Json(data): Json<Value>) -> Answer {
    let core = &app.core;
    let mut quotes = core.config().quotes.clone();
    match text(&data, "operation") {
        "test" => {
            let old = core.own_quotes.find(text(&data["item"], "id"));
            let own = quotes::own::check(&data["item"], old.as_ref())?;
            let result = own.query.fetch(&core.http, "", &serde_json::Map::new()).await?;
            let (price, change) = own.read(&result).map_or((None, None), |(p, c)| (Some(p), c));
            return Ok(Json(json!({"result": shortened(result), "price": price, "change": change})));
        }
        "save" => {
            let own = core.own_quotes.save(&data["item"])?;
            let entry = Symbol { id: own.id().to_string(), name: own.query.name.clone() };
            match quotes.iter_mut().find(|q| q.id == entry.id) {
                Some(known) => *known = entry,
                None => quotes.push(entry),
            }
        }
        "delete" => {
            core.own_quotes.delete(text(&data, "id"))?;
            quotes.retain(|q| q.id != text(&data, "id"));
        }
        _ => return Err(Fail::Input("不支持此操作。".into()).into()),
    }
    core.set_config(&json!({"quotes": quotes}))?;
    core.sources_changed();
    Ok(Json(json!({"items": core.own_quotes.public()})))
}

/// A long answer is cut, because the page only shows it.
fn shortened(result: Value) -> Value {
    if result.to_string().len() > 200_000 { json!(clip(&result.to_string(), 200_000)) } else { result }
}

/// Models, actions, and devices to choose from.
pub async fn remotes() -> Json<Value> {
    let found = remote::paired().await;
    let problem = found.as_ref().err().map(|e| e.to_string());
    Json(json!({"catalog": profiles::catalog(), "found": found.unwrap_or_default(), "problem": problem}))
}

// ---------------------------------------------------------------- tools

/// Mistakes on the page are the user's to correct.
fn mistake(fail: Fail) -> Refusal {
    Refusal(if let Fail::Mcp(text) = fail { Fail::Input(text) } else { fail })
}

pub async fn mcp_list(State(app): Shared) -> Answer {
    app.core.mcp.list().map(Json).map_err(mistake)
}

pub async fn mcp_change(State(app): Shared, ConnectInfo(peer): Peer, Json(data): Json<Value>) -> Answer {
    let local = peer.ip().to_canonical().is_loopback();
    app.core.mcp.manage(&data, local).await.map(Json).map_err(mistake)
}

pub async fn catalog(State(app): Shared) -> Json<Value> {
    Json(app.core.catalog())
}

pub async fn endpoints(State(app): Shared) -> Json<Value> {
    Json(json!({"items": app.core.queries.public()}))
}

pub async fn endpoints_change(State(app): Shared, Json(data): Json<Value>) -> Answer {
    match text(&data, "operation") {
        "save" => {
            let saved = app.core.queries.save(&data["item"])?;
            app.core.interface_changed(&saved.id)?;
        }
        "delete" => {
            app.core.queries.delete(text(&data, "id"))?;
            app.core.interface_changed(text(&data, "id"))?;
        }
        _ => return Err(Fail::Input("不支持此操作。".into()).into()),
    }
    app.core.refresh_secrets();
    Ok(Json(json!({"items": app.core.queries.public()})))
}

/// Try an address before or after it is saved. The page shows the whole
/// answer, so that the user can click on the value that matters.
pub async fn endpoints_test(State(app): Shared, Json(data): Json<Value>) -> Answer {
    let words = text(&data, "text");
    if chars(words) > 1000 {
        return Err(Fail::Input("测试内容过长。".into()).into());
    }
    let old = app.core.queries.find(text(&data["item"], "id"));
    let query = queries::check(&data["item"], old.as_ref())?;
    let empty = serde_json::Map::new();
    let result = query.fetch(&app.core.http, words, data["arguments"].as_object().unwrap_or(&empty)).await?;
    let (sentence, data) = match query.answer(&result) {
        Some(queries::Answer::Sentence(text)) => (Some(text), None),
        Some(queries::Answer::Data(_)) => (None, Some(true)),
        None => (None, Some(false)),
    };
    Ok(Json(json!({"result": shortened(result), "sentence": sentence, "needs_model": data})))
}

// ---------------------------------------------------------------- music

pub async fn music_search(State(app): Shared, Json(data): Json<Value>) -> Answer {
    let source = data["source"].as_str().unwrap_or("auto");
    let found = match app.core.find_music(text(&data, "query"), source, false).await? {
        Outcome::Done(message) | Outcome::Nothing(message) => message,
    };
    Ok(Json(json!({"message": found})))
}

pub async fn music_play(State(app): Shared, Json(data): Json<Value>) -> Answer {
    let shelf = Shelf::named(text(&data, "shelf"));
    Ok(Json(json!({"message": app.core.select_track(text(&data, "id"), shelf, None).await?})))
}

/// Go to another second of the song.
pub async fn music_seek(State(app): Shared, Json(data): Json<Value>) -> Answer {
    let to = data["to"].as_f64().filter(|to| (0.0..86_400.0).contains(to));
    app.core.jump(0.0, Some(to.ok_or_else(|| Fail::Input("没有这个位置。".into()))?)).await?;
    done()
}

/// What a source offers without a search, for example its hit list.
pub async fn music_shelf(State(app): Shared, Query(wanted): Query<Wanted>) -> Answer {
    Ok(Json(app.core.shelf_page(&wanted.source, !wanted.again.is_empty()).await?))
}

/// Let the screens show another source.
pub async fn music_source(State(app): Shared, Json(data): Json<Value>) -> Answer {
    Ok(Json(json!({"message": app.core.use_source(text(&data, "source"))?})))
}

/// The cover of the current song. The address names the song, so a browser may
/// keep the picture.
pub async fn music_cover(State(app): Shared) -> Response {
    let Some(data) = app.core.cover_file().await else { return StatusCode::NOT_FOUND.into_response() };
    let kind = match &data[..] {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [b'R', b'I', b'F', b'F', ..] => "image/webp",
        _ => "image/jpeg",
    };
    let mut response = bytes(kind, data);
    response.headers_mut().insert(header::CACHE_CONTROL, header::HeaderValue::from_static("private, max-age=600"));
    response
}

pub async fn music_library(State(app): Shared, Query(words): Query<Words>) -> Json<Value> {
    Json(app.core.library_page(&words.q, words.from))
}

/// Folders to choose the music from. One on the network may not answer.
pub async fn music_folders(State(_): Shared, Query(words): Query<Words>) -> Answer {
    let work = tokio::task::spawn_blocking(move || music::folders::list(&words.q));
    let Ok(Ok(listing)) = tokio::time::timeout(Duration::from_secs(8), work).await else {
        return Err(Fail::Service("这个文件夹没有响应，请检查网络或磁盘。".into()).into());
    };
    Ok(Json(json!(listing?)))
}

/// How loud the music is, or how loud it shall be from now on.
pub async fn music_volume(State(app): Shared, Json(data): Json<Value>) -> Answer {
    let percent = data["percent"].as_u64().map(|percent| percent.min(100) as u8);
    Ok(Json(json!(app.core.loudness(percent).await?)))
}

pub async fn music_browse(State(app): Shared, Json(data): Json<Value>) -> Answer {
    Ok(Json(app.core.browse_music(text(&data, "list"), text(&data, "id")).await?))
}

pub async fn stations(State(app): Shared, Query(words): Query<Words>) -> Answer {
    Ok(Json(json!({"stations": music::radio::search(&app.core.http, clip(&words.q, 60)).await?})))
}

pub async fn station(State(app): Shared, Json(data): Json<Value>) -> Answer {
    let name = text(&data, "name").trim();
    if name.is_empty() || chars(name) > 80 || !printable(name) {
        return Err(Fail::Input("电台名称须为 1 到 80 字。".into()).into());
    }
    Ok(Json(json!({"message": app.core.play_station(name, text(&data, "url")).await?})))
}

/// Check the music server that is saved.
pub async fn music_server(State(app): Shared) -> Answer {
    let player = &app.core.player;
    player.server.test(&app.core.http, &player.server_config()).await?;
    Ok(Json(json!({"message": "音乐服务器连接成功。"})))
}

pub async fn music_account(State(app): Shared, ConnectInfo(peer): Peer, Json(data): Json<Value>) -> Answer {
    let provider = Provider::parse(text(&data, "provider")).filter(|p| p.is_web());
    let provider = provider.ok_or_else(|| Fail::Input("这个音源不需要登录。".into()))?;
    let web = &app.core.player.web;
    match text(&data, "operation") {
        "login" if !peer.ip().to_canonical().is_loopback() => {
            return Err(Fail::Input("登录窗口会在运行 Paper Agent 的电脑上打开，请在那台电脑上操作。".into()).into());
        }
        "login" => web.login(provider).await?,
        "logout" => {
            let playing = app.core.player.snapshot().source == Some(provider.key());
            if playing {
                app.core.action(SHARED, "music_stop", false).await?;
            }
            web.logout(provider).await?;
        }
        _ => return Err(Fail::Input("不支持此操作。".into()).into()),
    }
    done()
}

// --------------------------------------------------------------- memory

/// Conversations shown at a time.
const TURNS: usize = 20;

/// The latest conversations, or those that a search finds in the same way as
/// the assistant does.
pub async fn memory(State(app): Shared, Query(words): Query<Words>) -> Answer {
    let all = app.core.memory.all()?;
    let now = crate::localtime::now();
    let question = clip(words.q.trim(), 200);
    let (facts, turns, found) = if question.is_empty() {
        let turns: Vec<Turn> = all.turns.iter().rev().skip(words.from).take(TURNS).cloned().collect();
        (all.facts.clone(), turns, all.turns.len())
    } else {
        let (found, _) = recall::look(&all, question, recall::span(question, &now), TURNS);
        let count = found.turns.len();
        (found.facts, found.turns, count)
    };
    let turns: Vec<Value> = turns
        .iter()
        .map(|t| json!({"transcript": t.transcript, "reply": t.reply, "at": t.at, "time": recall::moment(t.at, &now)}))
        .collect();
    Ok(Json(json!({"facts": facts, "turns": turns, "found": found, "total": all.turns.len(),
        "limit": crate::memory::MAX_TURNS, "pending_music": app.core.pending_music()})))
}

pub async fn memory_change(State(app): Shared, Json(data): Json<Value>) -> Answer {
    if text(&data, "operation") == "delete_turn" {
        app.core.memory.delete_turn(text(&data, "transcript"), data["at"].as_i64().unwrap_or(0))?;
        return done();
    }
    let (fact, replacement) = (text(&data, "fact"), text(&data, "replacement"));
    if chars(fact) > 4000 || chars(replacement) > 1000 {
        return Err(Fail::Input("请检查记忆操作或内容。".into()).into());
    }
    app.core.edit_memory(text(&data, "operation"), fact, replacement).await?;
    done()
}

// ------------------------------------------------------------------ app

pub async fn app_info(State(app): Shared) -> Json<Value> {
    Json(app.info().await)
}

pub async fn app_change(State(app): Shared, headers: HeaderMap, Json(data): Json<Value>) -> Answer {
    // A device in the LAN must not be able to lock others in or out.
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    log::debug!("app settings changed via {host}");
    Ok(Json(app.change(&data).await?))
}

/// Actions of the desktop, for example quitting. Only from this computer.
pub async fn app_action(State(app): Shared, Json(data): Json<Value>) -> Answer {
    app.act(&data).await?;
    done()
}

pub async fn log() -> Json<Value> {
    Json(json!({"lines": crate::logging::recent()}))
}
