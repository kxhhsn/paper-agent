//! Installing firmware and newer versions of the program from the control page.

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use serde_json::{Value, json};

use super::Refusal;
use crate::app::App;
use crate::config::screen_id;
use crate::firmware;
use crate::releases::newer;
use crate::update;
use crate::util::Fail;

type Shared = State<Arc<App>>;
type Answer = Result<Json<Value>, Refusal>;

/// Devices on the cable. The page asks again and again while it is open.
pub async fn overview(State(app): Shared) -> Json<Value> {
    Json(json!({"devices": firmware::list(), "file": app.firmware.file()}))
}

/// Published versions of the program and the firmware.
pub async fn releases(State(app): Shared, Json(data): Json<Value>) -> Answer {
    let mirror = app.core.app().mirror;
    let list = app.firmware.releases(&mirror, data["refresh"] == true).await?;
    Ok(Json(json!({"releases": list.iter().map(|release| update::row(release, &mirror)).collect::<Vec<_>>()})))
}

/// Replace this program by the newest version.
pub async fn update(State(app): Shared) -> Answer {
    let mirror = app.core.app().mirror;
    let list = app.firmware.releases(&mirror, false).await?;
    let newest = list.iter().find(|r| !r.preview).filter(|r| newer(&r.version, env!("CARGO_PKG_VERSION")));
    let newest = newest.ok_or_else(|| Fail::Input("已是最新版本。".into()))?;
    app.update.start(newest, mirror)?;
    Ok(Json(json!({"ok": true})))
}

/// A firmware file picked in the browser, as the raw request body.
pub async fn file(State(app): Shared, body: Bytes) -> Answer {
    Ok(Json(app.firmware.accept(body.to_vec())?))
}

pub async fn flash(State(app): Shared, Json(data): Json<Value>) -> Answer {
    app.firmware.install(app.core.app().mirror, &data)?;
    Ok(Json(json!({"ok": true})))
}

pub async fn wifi(State(app): Shared, Json(data): Json<Value>) -> Answer {
    let answer = app.firmware.wifi(&data).await?;
    // Whoever tells a screen on the cable to follow this computer wants it.
    if let Some(id) = answer["id"].as_str().filter(|id| screen_id(id))
        && app.lan_address().is_some_and(|own| data["server"] == own)
    {
        app.core.add_screen(id, None)?;
    }
    Ok(Json(answer))
}
