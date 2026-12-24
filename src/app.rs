//! The running application: dashboard, web service and desktop integration.

use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::{Arc, OnceLock};

use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::audio::Audio;
use crate::core::Core;
use crate::desktop::{self, Request, entry};
use crate::firmware::Firmware;
use crate::http::Http;
use crate::paths::Paths;
use crate::server::Server;
use crate::settings::AppSettings;
use crate::util::{Res, input, service};

pub struct App {
    pub core: Arc<Core>,
    pub firmware: Arc<Firmware>,
    server: OnceLock<Server>,
    requests: UnboundedSender<Request>,
}

impl App {
    /// The application and what the user asks of the desktop.
    pub fn new(paths: Paths, http: Http, audio: Audio) -> (Arc<Self>, UnboundedReceiver<Request>) {
        let settings = AppSettings::load(&paths);
        let core = Core::new(paths, http, settings, audio);
        let changed = {
            let core = Arc::downgrade(&core);
            Box::new(move || {
                if let Some(core) = core.upgrade() {
                    core.touch();
                }
            })
        };
        let firmware = Firmware::new(core.http.clone(), changed);
        let (requests, wanted) = unbounded_channel();
        let app = Arc::new(Self { core, firmware, server: OnceLock::new(), requests });
        let _ = app.server.set(Server::new(app.clone()));
        (app, wanted)
    }

    pub fn server(&self) -> &Server {
        self.server.get().expect("set when created")
    }

    pub fn requests(&self) -> UnboundedSender<Request> {
        self.requests.clone()
    }

    /// The control page as seen from this computer.
    pub fn address(&self) -> String {
        format!("http://127.0.0.1:{}/", self.server().address().map_or(0, |a| a.port()))
    }

    /// State that is not part of the dashboard itself.
    pub fn live_parts(&self) -> Vec<(&'static str, Value)> {
        vec![("firmware", json!(self.firmware.job()))]
    }

    /// Facts for the settings page that are expensive or rarely needed.
    pub async fn info(&self) -> Value {
        let speakers = self.core.audio.speakers().await;
        let port = self.server().address().map_or(0, |a| a.port());
        let settings = self.core.app();
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "port": port,
            "addresses": lan_address().map(|ip| vec![format!("http://{}", SocketAddr::new(ip, port))]).unwrap_or_default(),
            "repository": settings.repository(),
            "speakers": speakers.unwrap_or_default(),
            "chinese_font": self.core.frames.has_chinese(),
            "data": self.core.paths.data,
            "desktop": desktop::status(&self.remote_addresses()),
            "settings": settings,
        })
    }

    fn remote_addresses(&self) -> Vec<String> {
        self.core.config().remotes.iter().map(|r| r.address.clone()).collect()
    }

    pub async fn change(&self, data: &Value) -> Res<Value> {
        let settings = self.core.app().merge(data)?;
        settings.save(&self.core.paths)?;
        self.core.set_app(settings);
        if self.server().listen().await.is_err() {
            return service("设置已保存，但网页服务没能切换到新的端口。");
        }
        Ok(self.info().await)
    }

    /// Something only a person at this computer may ask for.
    pub async fn act(&self, data: &Value) -> Res<()> {
        let on = data["on"] == true;
        let request = match data["action"].as_str().unwrap_or("") {
            "open" => Request::Open(data["token"].as_str().map(String::from)),
            "browse" => Request::Browse,
            "quit" => Request::Quit,
            "autostart" => {
                entry::set_autostart(on)?;
                Request::Autostart(on)
            }
            #[cfg(target_os = "linux")]
            "add_to_menu" => return entry::add_to_menu(),
            #[cfg(target_os = "linux")]
            "authorize" => {
                desktop::access::request(&self.remote_addresses()).await?;
                self.core.restart_remotes();
                return Ok(());
            }
            _ => return input("未知操作。"),
        };
        let _ = self.requests.send(request);
        Ok(())
    }
}

/// The address other devices reach this computer at.
pub fn lan_address() -> Option<IpAddr> {
    // Connecting a UDP socket sends nothing; it only selects the interface.
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("223.5.5.5:53").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}
