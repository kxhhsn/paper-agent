//! Packets as they travel. All numbers have their highest byte first.

pub const INFO: u8 = 1;
pub const CONNECT: u8 = 2;
pub const PING: u8 = 3;
pub const CLOSE: u8 = 4;
pub const IMAGE_BEGIN: u8 = 5;
pub const IMAGE_DATA: u8 = 6;
pub const IMAGE_STATUS: u8 = 7;
pub const AUDIO_BEGIN: u8 = 8;
pub const AUDIO_DATA: u8 = 9;
pub const AUDIO_END: u8 = 10;
pub const AUDIO_STOP: u8 = 11;
pub const RESULT: u8 = 13;
pub const KEY: u8 = 14;
pub const STATUS: u8 = 15;
pub const INVITATION: u8 = 17;
/// Added to the kind of a request for its answer.
pub const ANSWER: u8 = 0x80;

/// First byte of an answer.
pub const OK: u8 = 0;
pub const BUSY: u8 = 1;
/// The connection does not exist any more.
pub const STALE: u8 = 3;

pub const LONGEST: usize = 1200;
const HEADER: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packet<'a> {
    pub kind: u8,
    /// Names one takeover. The device chooses a new one after each.
    pub connection: u64,
    pub sequence: u32,
    pub body: &'a [u8],
}

pub fn encode(kind: u8, connection: u64, sequence: u32, body: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(LONGEST);
    out.extend(*b"ZL\x01");
    out.push(kind);
    out.extend(connection.to_be_bytes());
    out.extend(sequence.to_be_bytes());
    body.iter().for_each(|part| out.extend(*part));
    debug_assert!(out.len() <= LONGEST);
    out
}

pub fn decode(data: &[u8]) -> Option<Packet<'_>> {
    let (head, body) = data.split_at_checked(HEADER)?;
    let known = head.starts_with(b"ZL\x01") && data.len() <= LONGEST;
    known.then(|| Packet { kind: head[3], connection: long(head, 4), sequence: number(head, 12), body })
}

pub fn number(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

pub fn long(data: &[u8], at: usize) -> u64 {
    (number(data, at) as u64) << 32 | number(data, at + 4) as u64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// It shows its own pages.
    Free,
    /// Some computer has it.
    Taken,
    /// It is about to show its own pages again.
    Leaving,
}

/// What a device says about itself before anybody connects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    /// Its hardware address in small letters.
    pub id: String,
    /// Width and height of the panel.
    pub size: (u16, u16),
    pub state: State,
    /// The right one for the next connection.
    pub connection: u64,
}

impl Info {
    pub fn read(packet: &Packet) -> Option<Self> {
        let (&[result, state], rest) = packet.body.split_first_chunk()?;
        let text = |data: &[u8]| -> Option<(String, usize)> {
            let size = *data.first()? as usize;
            let text = std::str::from_utf8(data.get(1..1 + size)?).ok()?;
            text.bytes().all(|b| b.is_ascii_graphic()).then(|| (text.to_string(), 1 + size))
        };
        let (id, used) = text(rest)?;
        // The name of the model stands between.
        let (_, after) = text(&rest[used..])?;
        let size = number(rest, used + after);
        if result != OK || packet.connection == 0 || size == 0 || !(4..=32).contains(&id.len()) {
            return None;
        }
        let (id, size) = (id.to_ascii_lowercase(), ((size >> 16) as u16, size as u16));
        let state = match state {
            0 => State::Free,
            3 => State::Leaving,
            _ => State::Taken,
        };
        Some(Self { id, size, state, connection: packet.connection })
    }

    /// Whether the pages of this program fit on it.
    pub fn is_note4(&self) -> bool {
        self.size == (400, 300)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_come_back_as_they_were() {
        let raw = encode(KEY, 0x0102_0304_0506_0708, 9, &[&[1], &[2]]);
        assert_eq!(raw, b"ZL\x01\x0e\x01\x02\x03\x04\x05\x06\x07\x08\0\0\0\x09\x01\x02");
        let packet = decode(&raw).unwrap();
        assert_eq!((packet.kind, packet.connection, packet.sequence), (KEY, 0x0102_0304_0506_0708, 9));
        assert_eq!(packet.body, [1, 2]);
        for bad in [&b""[..], b"ZL", b"ZL\x02\x0e\0\0\0\0\0\0\0\0\0\0\0\0", &[0; 40]] {
            assert_eq!(decode(bad), None);
        }
    }

    /// What a real device answered.
    #[test]
    fn a_device_introduces_itself() {
        let body = b"\0\0\x0cDCB4D9ABCDEF\x15zectrix-s3-epaper-4.2\x01\x90\x01\x2c\0\0\0\0\0\0\0\0";
        let raw = encode(INFO | ANSWER, 5, 1, &[body]);
        let info = Info::read(&decode(&raw).unwrap()).unwrap();
        assert_eq!((info.id.as_str(), info.state, info.connection), ("dcb4d9abcdef", State::Free, 5));
        assert!(info.is_note4());
        for cut in 0..body.len() - 8 {
            let raw = encode(INFO | ANSWER, 5, 1, &[&body[..cut]]);
            assert_eq!(Info::read(&decode(&raw).unwrap()), None, "{cut}");
        }
    }
}
