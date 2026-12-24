//! Installing firmware from the control page.

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use serde_json::{Value, json};

use super::Refusal;
use crate::app::App;
use crate::firmware;
use crate::util::Fail;

type Shared = State<Arc<App>>;
type Answer = Result<Json<Value>, Refusal>;

/// Devices on the cable. The page asks again and again while it is open.
pub async fn overview(State(app): Shared) -> Json<Value> {
    Json(json!({"devices": firmware::list(), "repository": app.core.app().repository(), "file": app.firmware.file()}))
}

pub async fn releases(State(app): Shared, Json(data): Json<Value>) -> Answer {
    let Some(repository) = app.core.app().repository() else {
        return Err(Fail::Input("请先填写发布固件的 GitHub 仓库。".into()).into());
    };
    let list = app.firmware.releases(&repository, data["refresh"] == true).await?;
    let list = list.iter().map(|release| {
        let mut row = json!(release);
        row["newer"] = json!(firmware::releases::newer(&release.version, env!("CARGO_PKG_VERSION")));
        row
    });
    Ok(Json(json!({"repository": repository, "releases": list.collect::<Vec<_>>()})))
}

/// A firmware file picked in the browser, as the raw request body.
pub async fn file(State(app): Shared, body: Bytes) -> Answer {
    Ok(Json(app.firmware.accept(body.to_vec())?))
}

pub async fn flash(State(app): Shared, Json(data): Json<Value>) -> Answer {
    app.firmware.install(app.core.app().repository(), &data)?;
    Ok(Json(json!({"ok": true})))
}

pub async fn wifi(State(app): Shared, Json(data): Json<Value>) -> Answer {
    Ok(Json(app.firmware.wifi(&data).await?))
}
