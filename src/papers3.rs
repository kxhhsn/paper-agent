//! Finds PaperS3 screens in the network and gives them this computer.
//!
//! A screen asks its computer for pictures, so it has to know where that is.
//! Nobody should have to type an address into a screen: one that has a way
//! into the network but no computer waits for a question on its UDP port, and
//! follows the first computer whose user adds it. One that is in use only
//! tells that it is there.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use serde::Serialize;
use tokio::net::UdpSocket;
use tokio::time::{Instant, sleep, timeout_at};

use crate::settings::DEFAULT_PORT;
use crate::util::{Res, service, wall_clock};

/// The port of the screens. It does not change with that of the program.
pub const PORT: u16 = DEFAULT_PORT;
/// Followed by the time, which a screen without a computer shows.
const QUESTION: &str = "paper-screen?";
const ANSWER: &str = "paper-screen ";
const TAKEN: &[u8] = b"paper-screen ok";
/// A screen that saves power hears a question only now and then.
const SEARCH: Duration = Duration::from_millis(3500);
const PAUSE: Duration = Duration::from_millis(500);

/// A screen that answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Found {
    pub id: String,
    pub address: String,
    pub firmware: String,
    pub battery: Option<u8>,
    /// It has no computer, or lost it.
    pub free: bool,
    /// What its computer calls itself.
    pub agent: String,
}

/// Where a screen is. Only addresses that stay in the user's network count.
pub fn address(text: &str) -> Option<SocketAddrV4> {
    let address = match text.parse::<Ipv4Addr>() {
        Ok(ip) => SocketAddrV4::new(ip, PORT),
        Err(_) => text.parse().ok()?,
    };
    let ip = address.ip();
    (ip.is_private() || ip.is_loopback() || ip.is_link_local()).then_some(address)
}

fn read(data: &[u8], from: SocketAddrV4) -> Option<Found> {
    let text = std::str::from_utf8(data).ok()?.strip_prefix(ANSWER)?;
    let mut found = Found {
        id: String::new(),
        address: if from.port() == PORT { from.ip().to_string() } else { from.to_string() },
        firmware: String::new(),
        battery: None,
        free: false,
        agent: String::new(),
    };
    for (name, value) in text.split_whitespace().filter_map(|word| word.split_once('=')) {
        match name {
            "id" => found.id = value.to_ascii_lowercase(),
            "firmware" => found.firmware = value.into(),
            "battery" => found.battery = value.parse().ok().filter(|level| *level <= 100),
            "state" => found.free = value == "free",
            "agent" => found.agent = value.into(),
            _ => {}
        }
    }
    let known = found.id.len() == 12 && found.id.bytes().all(|b| b.is_ascii_hexdigit());
    let short = |text: &str| text.len() <= 24 && text.bytes().all(|b| b.is_ascii_graphic());
    (known && short(&found.firmware) && short(&found.agent)).then_some(found)
}

/// Ask the whole network, and every address beside this computer's own,
/// because many routers do not pass on questions to all.
pub async fn find(own: Ipv4Addr) -> Vec<Found> {
    let [a, b, c, me] = own.octets();
    let beside = (1..=255).filter(|last| *last != me).map(|last| Ipv4Addr::new(a, b, c, last));
    let places = beside.chain([Ipv4Addr::BROADCAST]).map(|ip| SocketAddrV4::new(ip, PORT)).collect();
    ask(own, places).await
}

/// Ask one address.
pub async fn look(place: SocketAddrV4) -> Option<Found> {
    ask(Ipv4Addr::UNSPECIFIED, vec![place]).await.pop()
}

async fn ask(own: Ipv4Addr, places: Vec<SocketAddrV4>) -> Vec<Found> {
    let Ok(socket) = UdpSocket::bind((own, 0)).await else { return Vec::new() };
    let _ = socket.set_broadcast(true);
    let mut found = BTreeMap::new();
    let mut end = Instant::now() + SEARCH;
    let mut buffer = [0u8; 256];
    while Instant::now() < end {
        let question = format!("{QUESTION} {}", wall_clock());
        for place in &places {
            // Nobody there and a full queue are the same: it is asked again.
            let _ = socket.try_send_to(question.as_bytes(), SocketAddr::V4(*place));
        }
        let next = (Instant::now() + PAUSE).min(end);
        while let Ok(received) = timeout_at(next, socket.recv_from(&mut buffer)).await {
            let Ok((size, SocketAddr::V4(from))) = received else {
                sleep(Duration::from_millis(5)).await;
                continue;
            };
            if let Some(one) = read(&buffer[..size], from) {
                found.insert(one.id.clone(), one);
                // There may be more than one, unless only one was asked.
                let rest = if places.len() == 1 { Duration::ZERO } else { Duration::from_millis(1500) };
                end = end.min(Instant::now() + rest);
            }
            if Instant::now() >= end {
                break;
            }
        }
    }
    found.into_values().collect()
}

/// Let a free screen take its pictures from this computer.
pub async fn adopt(place: SocketAddrV4, id: &str, port: u16, agent: &str) -> Res<()> {
    let silent = || service("屏幕没有回应。请确认它已开机，并与本机处于同一局域网。");
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await else { return silent() };
    let end = Instant::now() + SEARCH;
    let mut buffer = [0u8; 256];
    while Instant::now() < end {
        let _ = socket.send_to(format!("paper-screen! {id} {port} {agent}").as_bytes(), place).await;
        let next = Instant::now() + PAUSE;
        while let Ok(received) = timeout_at(next, socket.recv_from(&mut buffer)).await {
            match received {
                Ok((size, from)) if from == SocketAddr::V4(place) && &buffer[..size] == TAKEN => return Ok(()),
                Ok(_) => {}
                Err(_) => sleep(Duration::from_millis(5)).await,
            }
        }
    }
    silent()
}

#[cfg(test)]
mod tests {
    use super::*;

    const AGENT: &str = "0123456789abcdef";

    #[test]
    fn only_screens_are_read() {
        let from = SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 9), PORT);
        let text = "paper-screen id=E8F60A123456 model=PaperS3 firmware=1.5.0 battery=87 state=free agent=";
        let found = read(text.as_bytes(), from).unwrap();
        assert_eq!((found.id.as_str(), found.address.as_str()), ("e8f60a123456", "192.168.1.9"));
        assert_eq!((found.firmware.as_str(), found.battery, found.free), ("1.5.0", Some(87), true));
        let busy = read(b"paper-screen id=e8f60a123456 battery=-1 state=busy agent=ab later=1", from).unwrap();
        assert_eq!((busy.battery, busy.free, busy.agent.as_str()), (None, false, "ab"));
        for bad in ["paper-agent 8765 ab", "paper-screen ok", "paper-screen id=1", "paper-screen id=<script>ab"] {
            assert_eq!(read(bad.as_bytes(), from), None, "{bad}");
        }
        assert!(address("192.168.1.9").is_some() && address("8.8.8.8").is_none() && address("a").is_none());
    }

    /// A screen as the firmware behaves. It misses the first question.
    async fn screen() -> (SocketAddrV4, tokio::task::JoinHandle<String>) {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let SocketAddr::V4(place) = socket.local_addr().unwrap() else { panic!() };
        let task = tokio::spawn(async move {
            let mut buffer = [0u8; 256];
            for round in 0.. {
                let (size, from) = socket.recv_from(&mut buffer).await.unwrap();
                let text = String::from_utf8_lossy(&buffer[..size]).into_owned();
                if let Some(order) = text.strip_prefix("paper-screen! ") {
                    socket.send_to(TAKEN, from).await.unwrap();
                    return order.to_string();
                }
                if round > 0 && text.starts_with("paper-screen? 1") {
                    socket.send_to(b"paper-screen id=e8f60a123456 state=free", from).await.unwrap();
                }
            }
            unreachable!()
        });
        (place, task)
    }

    #[tokio::test]
    async fn a_free_screen_is_found_and_adopted() {
        let (place, screen) = screen().await;
        let found = look(place).await.unwrap();
        assert_eq!((found.id.as_str(), found.address.as_str()), ("e8f60a123456", &*place.to_string()));
        adopt(place, &found.id, 8765, AGENT).await.unwrap();
        assert_eq!(screen.await.unwrap(), format!("e8f60a123456 8765 {AGENT}"));
    }
}
