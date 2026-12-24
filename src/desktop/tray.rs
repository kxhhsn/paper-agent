//! The symbol in the notification area of a Linux desktop.

use ksni::menu::{CheckmarkItem, StandardItem};
use ksni::{Handle, Icon, MenuItem, ToolTip, Tray, TrayMethods};
use log::info;
use tokio::sync::mpsc::UnboundedSender;

use super::Request;

const ICON: &[u8] = include_bytes!("../../assets/icon/paper-agent-64.png");

pub struct Menu {
    requests: UnboundedSender<Request>,
    pub status: String,
    pub autostart: bool,
}

fn icon() -> Option<Icon> {
    let picture = image::load_from_memory(ICON).ok()?.into_rgba8();
    let (width, height) = (picture.width() as i32, picture.height() as i32);
    let data = picture.pixels().flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
    Some(Icon { width, height, data })
}

impl Menu {
    fn ask(&self, request: Request) {
        let _ = self.requests.send(request);
    }
}

impl Tray for Menu {
    fn id(&self) -> String {
        "paper-agent".into()
    }
    fn title(&self) -> String {
        "Paper Agent".into()
    }
    fn icon_pixmap(&self) -> Vec<Icon> {
        icon().into_iter().collect()
    }
    fn tool_tip(&self) -> ToolTip {
        ToolTip { title: "Paper Agent".into(), description: self.status.clone(), ..Default::default() }
    }
    fn activate(&mut self, _: i32, _: i32) {
        self.ask(Request::Open(ksni::current_xdg_activation_token()));
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let entry = |label: &str, request: fn() -> Request| {
            StandardItem {
                label: label.into(),
                activate: Box::new(move |menu: &mut Self| menu.ask(request())),
                ..Default::default()
            }
            .into()
        };
        vec![
            StandardItem {
                label: self.status.clone(),
                enabled: false,
                visible: !self.status.is_empty(),
                ..Default::default()
            }
            .into(),
            entry("打开 Paper Agent", || Request::Open(ksni::current_xdg_activation_token())),
            entry("在浏览器中打开", || Request::Browse),
            MenuItem::Separator,
            CheckmarkItem {
                label: "登录时自动启动".into(),
                checked: self.autostart,
                activate: Box::new(|menu: &mut Self| menu.ask(Request::Autostart(!menu.autostart))),
                ..Default::default()
            }
            .into(),
            entry("退出", || Request::Quit),
        ]
    }
}

pub struct TrayIcon(Handle<Menu>);

impl TrayIcon {
    /// `None` without a message bus. The area may appear later: GNOME takes it
    /// away while the screen is locked.
    pub async fn show(requests: UnboundedSender<Request>, status: String, autostart: bool) -> Option<Self> {
        let menu = Menu { requests, status, autostart };
        match menu.assume_sni_available(true).spawn().await {
            Ok(handle) => Some(Self(handle)),
            Err(e) => {
                info!("这个桌面没有托盘区：{e}");
                None
            }
        }
    }

    pub async fn update(&self, status: String, autostart: bool) {
        self.0.update(|menu| (menu.status, menu.autostart) = (status, autostart)).await;
    }
}
