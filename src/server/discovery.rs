//! Helps a screen that has lost its computer.
//!
//! A router may give the computer another address at any time. A panel that
//! cannot reach the saved one asks the whole network, and this answers. Several
//! computers may do so, therefore each adds what it calls itself.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use log::{debug, info};
use tokio::net::UdpSocket;

use crate::util::wall_clock;

const QUESTION: &[u8] = b"paper-agent?";

/// Answer questions on the UDP port with the same number as the service, with
/// the time for a clock that has none.
pub async fn answer(port: u16, id: String) {
    let socket = match UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port))).await {
        Ok(socket) => socket,
        Err(e) => return debug!("discovery: {e}"),
    };
    let mut buffer = [0u8; 64];
    loop {
        match socket.recv_from(&mut buffer).await {
            Ok((size, from)) if &buffer[..size] == QUESTION && is_near(from.ip()) => {
                info!("告诉 {} 这台电脑的地址", from.ip());
                let answer = format!("paper-agent {port} {id} {}", wall_clock());
                let _ = socket.send_to(answer.as_bytes(), from).await;
            }
            Ok(_) => {}
            // For example an answer that could not be delivered.
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
        }
    }
}

fn is_near(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        IpAddr::V6(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_the_right_question_is_answered() {
        // Find a free port first.
        let port = UdpSocket::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
        let task = tokio::spawn(answer(port, "0123456789abcdef".into()));
        let panel = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let mut buffer = [0u8; 64];
        panel.send_to(b"hello?", ("127.0.0.1", port)).await.unwrap();
        panel.send_to(QUESTION, ("127.0.0.1", port)).await.unwrap();
        let (size, _) = panel.recv_from(&mut buffer).await.unwrap();
        let answer = String::from_utf8_lossy(&buffer[..size]).into_owned();
        let clock = answer.strip_prefix(&format!("paper-agent {port} 0123456789abcdef ")).unwrap();
        assert!((clock.parse::<i64>().unwrap() - wall_clock()).abs() <= 2);
        task.abort();
        assert!(!is_near("8.8.8.8".parse().unwrap()) && is_near("192.168.3.4".parse().unwrap()));
    }
}
