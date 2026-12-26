//! Finds devices in the network. Nothing here takes a device over.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use futures_util::future::join_all;
use log::debug;
use serde::Serialize;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep, sleep_until, timeout_at};

use super::wire::{self, INFO, INVITATION, Info, State, encode};
use super::{INVITATION_PORT, PORT};

/// A device that answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Found {
    pub id: String,
    pub address: String,
    pub state: State,
    #[serde(skip)]
    pub place: SocketAddrV4,
    #[serde(skip)]
    pub connection: u64,
}

impl Found {
    fn new(info: Info, place: SocketAddrV4) -> Self {
        let address = if place.port() == PORT { place.ip().to_string() } else { place.to_string() };
        Self { id: info.id, address, state: info.state, place, connection: info.connection }
    }
}

/// A device that saves power hears only some of the questions, and one whose
/// address this computer has not used lately hears them late: some answers
/// took more than four seconds.
const ANSWER: Duration = Duration::from_millis(5000);
const SEARCH: Duration = Duration::from_millis(6500);

/// Ask one address who is there.
pub async fn look(place: SocketAddrV4) -> Option<Found> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await.ok()?;
    let end = Instant::now() + ANSWER;
    let mut buffer = [0u8; wire::LONGEST];
    loop {
        let _ = socket.send_to(&encode(INFO, 0, 1, &[]), place).await;
        let next = (Instant::now() + Duration::from_millis(400)).min(end);
        while let Ok(received) = timeout_at(next, socket.recv_from(&mut buffer)).await {
            match received {
                Ok((size, from)) if from == SocketAddr::V4(place) => {
                    let info = wire::decode(&buffer[..size]).filter(|p| p.kind == INFO | wire::ANSWER);
                    if let Some(info) = info.and_then(|p| Info::read(&p)) {
                        return Some(info).filter(Info::is_note4).map(|info| Found::new(info, place));
                    }
                }
                Ok(_) => {}
                // Nobody listens on that port, at least not yet.
                Err(_) => sleep_until(next).await,
            }
        }
        if Instant::now() >= end {
            return None;
        }
    }
}

/// Ask the network for devices: by their service name, and with `thorough`
/// also every address beside this computer's own, because many routers do not
/// pass on questions to all.
pub async fn find(own: Ipv4Addr, thorough: bool) -> Vec<Found> {
    let [a, b, c, me] = own.octets();
    let beside: Vec<Ipv4Addr> = match thorough {
        true => (1..255).filter(|last| *last != me).map(|last| Ipv4Addr::new(a, b, c, last)).collect(),
        false => Vec::new(),
    };
    let (sender, mut answers) = mpsc::channel(16);
    let ask = async {
        // An address without anybody keeps its question for seconds, and there
        // is not room for all of them in one socket.
        let directly = join_all(beside.chunks(64).map(|places| ask(own, places, &sender)));
        tokio::join!(ask_by_name(own, &sender), directly);
    };
    let collect = async {
        let mut found = BTreeMap::new();
        let mut end = Instant::now() + SEARCH;
        while let Ok(Some(one)) = timeout_at(end, answers.recv()).await {
            let one: Found = one;
            found.insert(one.id.clone(), one);
            // There may be more than one.
            end = end.min(Instant::now() + Duration::from_millis(1500));
        }
        found.into_values().collect()
    };
    tokio::select! {
        found = collect => found,
        _ = ask => Vec::new(),
    }
}

/// Ask these addresses again and again.
async fn ask(own: Ipv4Addr, places: &[Ipv4Addr], found: &mpsc::Sender<Found>) {
    let Ok(socket) = UdpSocket::bind((own, 0)).await else { return };
    let mut buffer = [0u8; wire::LONGEST];
    loop {
        for place in places {
            let _ = socket.send_to(&encode(INFO, 0, 1, &[]), (*place, PORT)).await;
        }
        // The computer itself looks for an address about as long.
        let end = Instant::now() + Duration::from_millis(2100);
        while let Ok(received) = timeout_at(end, socket.recv_from(&mut buffer)).await {
            let Ok((size, SocketAddr::V4(from))) = received else {
                // An address without anybody may be reported as an error.
                sleep(Duration::from_millis(5)).await;
                continue;
            };
            let info = wire::decode(&buffer[..size]).filter(|p| p.kind == INFO | wire::ANSWER);
            if let Some(info) = info.and_then(|p| Info::read(&p)).filter(Info::is_note4) {
                let _ = found.send(Found::new(info, from)).await;
            }
        }
    }
}

async fn ask_by_name(own: Ipv4Addr, found: &mpsc::Sender<Found>) {
    const NAMES: (Ipv4Addr, u16) = (Ipv4Addr::new(224, 0, 0, 251), 5353);
    let Ok(socket) = UdpSocket::bind((own, 0)).await else { return };
    let mut buffer = [0u8; 2048];
    loop {
        let _ = socket.send_to(&service_question(), NAMES).await;
        let end = Instant::now() + Duration::from_millis(500);
        while let Ok(received) = timeout_at(end, socket.recv_from(&mut buffer)).await {
            let Ok((size, SocketAddr::V4(from))) = received else {
                sleep(Duration::from_millis(5)).await;
                continue;
            };
            // The answer to the other question tells everything else.
            if buffer[..size].windows(8).any(|w| w.eq_ignore_ascii_case(b"_zectrix"))
                && let Some(one) = look(SocketAddrV4::new(*from.ip(), PORT)).await
            {
                let _ = found.send(one).await;
            }
        }
    }
}

/// Multicast DNS: who offers this service? The answer comes back directly.
fn service_question() -> Vec<u8> {
    let mut out = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for part in ["_zectrix", "_udp", "local"] {
        out.push(part.len() as u8);
        out.extend(part.bytes());
    }
    out.extend([0, 0, 12, 0x80, 1]);
    out
}

/// Report the address of every device whose user asks for this computer in
/// the device's own settings.
pub async fn invitations(sender: mpsc::Sender<SocketAddrV4>) {
    let socket = loop {
        match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, INVITATION_PORT)).await {
            Ok(socket) => break socket,
            // Another program for these devices may be running.
            Err(e) => debug!("NOTE4: {e}"),
        }
        sleep(Duration::from_secs(30)).await;
    };
    let mut buffer = [0u8; wire::LONGEST];
    loop {
        match socket.recv_from(&mut buffer).await {
            Ok((size, SocketAddr::V4(from))) => {
                if wire::decode(&buffer[..size]).is_some_and(|p| p.kind == INVITATION) {
                    let _ = sender.send(SocketAddrV4::new(*from.ip(), PORT)).await;
                }
            }
            Ok(_) => {}
            Err(_) => sleep(Duration::from_millis(100)).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_question_is_well_formed() {
        let question = service_question();
        assert_eq!(&question[12..], b"\x08_zectrix\x04_udp\x05local\0\0\x0c\x80\x01");
    }
}
