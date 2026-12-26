//! The Zectrix NOTE4, a 4.2 inch e-paper note with three keys, a microphone
//! and a speaker.
//!
//! It keeps the firmware of its maker, which lets one computer in the network
//! take over the panel, the keys and the sound for a while. The protocol is
//! called LAN v1 and is documented with a library under the MIT licence:
//! <https://github.com/itopinion/zectrix-local-push-sdk>. This is an
//! implementation of its own, because that library needs a C compiler.

mod find;
mod link;
mod sound;
mod wire;

use std::net::{Ipv4Addr, SocketAddrV4};

pub use find::{Found, find, invitations, look};
pub use link::{Connection, Event, Gone, Key, Link, Trouble};
pub use sound::{Speaker, Volume};
pub use wire::State;

/// The port of the device, and the one where a computer can be asked to take
/// over.
pub const PORT: u16 = 32342;
const INVITATION_PORT: u16 = 32343;

/// Sound in both directions: mono, one packet for every 60 milliseconds.
const RATE: u32 = 16_000;
const FRAME: usize = 960;

/// Where a device is. Only addresses that stay in the user's network count.
pub fn address(text: &str) -> Option<SocketAddrV4> {
    let address = match text.parse::<Ipv4Addr>() {
        Ok(ip) => SocketAddrV4::new(ip, PORT),
        Err(_) => text.parse().ok()?,
    };
    let ip = address.ip();
    (ip.is_private() || ip.is_loopback() || ip.is_link_local()).then_some(address)
}
