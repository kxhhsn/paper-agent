//! Live streams that arrive as a list of short files (HLS), as most Chinese
//! stations send them. The sound is unpacked and passed on as one stream.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use tokio::sync::mpsc;
use url::Url;

use super::online::open;
use crate::audio::decode::NetworkSource;
use crate::http::{self, Http};
use crate::util::{Fail, Res, platform};

const SEGMENT_LIMIT: usize = 16 * 1024 * 1024;

pub fn is_playlist(text: &str) -> bool {
    text.lines().any(|l| l.starts_with("#EXT-X-TARGETDURATION") || l.starts_with("#EXT-X-STREAM-INF"))
}

#[derive(Debug, Default, PartialEq)]
struct Playlist {
    /// Number of the first segment.
    first: u64,
    segments: Vec<String>,
    /// Seconds a segment lasts at most.
    length: u64,
    /// Nothing more will be added.
    complete: bool,
    /// Encrypted or in a container that is not understood.
    unsupported: bool,
}

fn read(text: &str, base: &Url) -> Playlist {
    let mut list = Playlist { length: 6, ..Default::default() };
    for line in text.lines().map(str::trim) {
        if let Some(n) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            list.first = n.trim().parse().unwrap_or(0);
        } else if let Some(n) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            list.length = n.trim().parse().unwrap_or(6).clamp(1, 60);
        } else if line == "#EXT-X-ENDLIST" {
            list.complete = true;
        } else if let Some(key) = line.strip_prefix("#EXT-X-KEY:") {
            list.unsupported |= !key.contains("METHOD=NONE");
        } else if line.starts_with("#EXT-X-MAP") {
            list.unsupported = true;
        } else if !line.is_empty()
            && !line.starts_with('#')
            && let Ok(address) = base.join(line)
        {
            list.segments.push(address.into());
        }
    }
    list
}

/// The variant with the best sound that is not a video.
fn variant(text: &str, base: &Url) -> Option<Url> {
    let mut found: Vec<(bool, u64, Url)> = Vec::new();
    let mut pending: Option<(bool, u64)> = None;
    for line in text.lines().map(str::trim) {
        if let Some(info) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let video = info.contains("RESOLUTION=") || info.contains("avc1") || info.contains("hvc1");
            let rate = info.split(',').find_map(|p| p.trim().strip_prefix("BANDWIDTH=")?.parse().ok()).unwrap_or(0);
            pending = Some((video, rate));
        } else if !line.is_empty()
            && !line.starts_with('#')
            && let Some((video, rate)) = pending.take()
            && let Ok(address) = base.join(line)
        {
            found.push((video, rate, address));
        }
    }
    // The smallest video is enough for its sound.
    found.sort_by_key(|(video, rate, _)| (*video, if *video { *rate as i64 } else { -(*rate as i64) }));
    found.into_iter().next().map(|(_, _, address)| address)
}

/// Unpacks the sound of a transport stream or of packed audio.
#[derive(Default)]
struct Unpacker {
    map: Option<u16>,
    sound: Option<u16>,
    kind: u8,
}

impl Unpacker {
    fn unpack(&mut self, data: &[u8]) -> Vec<u8> {
        if data.first() != Some(&0x47) {
            // Packed audio, with an ID3 tag in front that holds the time.
            let tag = match data {
                [b'I', b'D', b'3', _, _, _, a, b, c, d, ..] => {
                    10 + [a, b, c, d].iter().fold(0usize, |n, byte| n << 7 | (**byte & 0x7f) as usize)
                }
                _ => 0,
            };
            let sound = data.get(tag..).unwrap_or_default();
            if self.kind == 0 {
                self.kind = if sound.get(1).is_some_and(|b| b & 0x06 == 0) { 0x0f } else { 0x03 };
            }
            return sound.to_vec();
        }
        let mut out = Vec::with_capacity(data.len());
        for packet in data.as_chunks::<188>().0.iter().filter(|p| p[0] == 0x47) {
            let id = u16::from_be_bytes([packet[1] & 0x1f, packet[2]]);
            let start = packet[1] & 0x40 != 0;
            let payload = match packet[3] >> 4 & 3 {
                1 => &packet[4..],
                3 => packet.get(5 + packet[4] as usize..).unwrap_or_default(),
                _ => continue,
            };
            if id == 0 && start {
                self.map = table(payload).and_then(|t| t.get(8..12)).map(|p| u16::from_be_bytes([p[2] & 0x1f, p[3]]));
            } else if Some(id) == self.map && start {
                self.read_map(payload);
            } else if Some(id) == self.sound {
                let body = if start && payload.starts_with(&[0, 0, 1]) {
                    payload.get(9 + *payload.get(8).unwrap_or(&0) as usize..).unwrap_or_default()
                } else {
                    payload
                };
                out.extend_from_slice(body);
            }
        }
        out
    }

    fn read_map(&mut self, payload: &[u8]) {
        let Some(table) = table(payload) else { return };
        let Some(info) = table.get(10..12) else { return };
        let mut at = 12 + (u16::from_be_bytes([info[0] & 0x0f, info[1]]) as usize);
        // The last four bytes are a checksum.
        while let Some(entry) = table.get(at..at + 5).filter(|_| at + 9 <= table.len()) {
            if matches!(entry[0], 0x03 | 0x04 | 0x0f) {
                self.kind = entry[0];
                self.sound = Some(u16::from_be_bytes([entry[1] & 0x1f, entry[2]]));
                return;
            }
            at += 5 + u16::from_be_bytes([entry[3] & 0x0f, entry[4]]) as usize;
        }
    }

    fn mime(&self) -> Option<&'static str> {
        match self.kind {
            0x0f => Some("audio/aac"),
            0x03 | 0x04 => Some("audio/mpeg"),
            _ => None,
        }
    }
}

/// A table without the pointer in front of it, up to its own length.
fn table(payload: &[u8]) -> Option<&[u8]> {
    let table = payload.get(1 + *payload.first()? as usize..)?;
    let length = u16::from_be_bytes([table.get(1)? & 0x0f, *table.get(2)?]) as usize;
    table.get(..3 + length)
}

async fn text(http: &Http, address: &str) -> Option<String> {
    let raw = http::body(open(http, address).await?, 512 * 1024).await.ok()?;
    Some(String::from_utf8_lossy(&raw).into_owned())
}

async fn segment(http: &Http, address: &str) -> Option<Bytes> {
    let load = async { http::body(open(http, address).await?, SEGMENT_LIMIT).await.ok() };
    tokio::time::timeout(Duration::from_secs(15), load).await.ok()?
}

/// Start following a list. The first segment tells what kind of sound it is.
pub async fn start(http: Arc<Http>, address: &str, first: &str) -> Res<NetworkSource> {
    let failed = || Fail::Platform("暂时连接不上这个电台。".into());
    let mut base = Url::parse(address).map_err(|_| failed())?;
    let mut content = first.to_string();
    if let Some(better) = variant(&content, &base) {
        content = text(&http, better.as_str()).await.ok_or_else(failed)?;
        base = better;
    }
    let list = read(&content, &base);
    if list.unsupported {
        return platform("这个电台使用的格式暂时不支持，请换一个。");
    }
    let mut unpacker = Unpacker::default();
    let mut next = list.first;
    let mut waiting: VecDeque<String> = list.segments.iter().cloned().collect();
    if !list.complete {
        // Start close to what is on air, but with something in reserve.
        let skip = waiting.len().saturating_sub(3);
        waiting.drain(..skip);
        next += skip as u64;
    }
    let opening = waiting.pop_front().ok_or_else(failed)?;
    let sound = unpacker.unpack(&segment(&http, &opening).await.ok_or_else(failed)?);
    next += 1;
    let Some(mime) = unpacker.mime().filter(|_| !sound.is_empty()) else {
        return platform("这个电台使用的格式暂时不支持，请换一个。");
    };
    let (sender, chunks) = mpsc::channel(4);
    tokio::spawn(async move {
        if sender.send(Ok(Bytes::from(sound))).await.is_err() {
            return;
        }
        let mut missed = 0;
        let mut complete = list.complete;
        loop {
            while let Some(address) = waiting.pop_front() {
                next += 1;
                let Some(data) = segment(&http, &address).await else { continue };
                let sound = unpacker.unpack(&data);
                if !sound.is_empty() && sender.send(Ok(Bytes::from(sound))).await.is_err() {
                    return;
                }
            }
            if complete {
                return;
            }
            tokio::time::sleep(Duration::from_millis(list.length * 400)).await;
            if sender.is_closed() {
                return;
            }
            let Some(content) = text(&http, base.as_str()).await else {
                missed += 1;
                if missed >= 5 {
                    let _ = sender.send(Err(std::io::ErrorKind::ConnectionAborted.into())).await;
                    return;
                }
                continue;
            };
            let list = read(&content, &base);
            let end = list.first + list.segments.len() as u64;
            // The station may have started counting again.
            if next > end || next < list.first {
                next = list.first.max(end.saturating_sub(2));
            }
            missed = if next == end { missed + 1 } else { 0 };
            if missed > 20 {
                let _ = sender.send(Err(std::io::ErrorKind::ConnectionAborted.into())).await;
                return;
            }
            complete = list.complete;
            waiting.extend(list.segments.into_iter().skip((next - list.first) as usize));
        }
    });
    Ok(NetworkSource { chunks, current: Bytes::new(), length: None, mime: mime.into() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(id: u16, start: bool, body: &[u8]) -> Vec<u8> {
        let mut out = vec![0x47, (id >> 8) as u8 | if start { 0x40 } else { 0 }, id as u8];
        let stuffing = 184 - body.len();
        if stuffing == 0 {
            out.push(0x10);
        } else {
            out.push(0x30);
            out.push(stuffing as u8 - 1);
            if stuffing > 1 {
                out.push(0);
                out.resize(4 + stuffing, 0xff);
            }
        }
        out.extend(body);
        assert_eq!(out.len(), 188);
        out
    }

    #[test]
    fn sound_out_of_a_transport_stream() {
        // Tables: program 1 at 0x100, which has a video and an AAC stream.
        let programs = [&[0, 0, 0xb0, 13, 0, 1, 0xc1, 0, 0, 0, 1, 0xe1, 0][..], &[9; 4]].concat();
        let streams = [
            &[0, 2, 0xb0, 23, 0, 1, 0xc1, 0, 0, 0xe1, 1, 0xf0, 0, 0x1b, 0xe1, 1, 0xf0, 0, 0x0f, 0xe1, 2, 0xf0, 0][..],
            &[9; 4],
        ]
        .concat();
        let header = [&[0, 0, 1, 0xc0, 0, 0, 0x80, 0x80, 5][..], &[1; 5]].concat();
        let mut data = packet(0, true, &programs);
        data.extend(packet(0x100, true, &streams));
        data.extend(packet(0x101, true, &[8; 184]));
        data.extend(packet(0x102, true, &[&header[..], &[0xff, 0xf1, 3]].concat()));
        data.extend(packet(0x102, false, &[4; 184]));
        let mut unpacker = Unpacker::default();
        let sound = unpacker.unpack(&data);
        assert_eq!((&sound[..3], sound.len()), (&[0xff, 0xf1, 3][..], 187));
        assert_eq!(unpacker.mime(), Some("audio/aac"));
        // Packed audio behind a tag of three bytes.
        let mut unpacker = Unpacker::default();
        let sound = unpacker.unpack(&[b'I', b'D', b'3', 4, 0, 0, 0, 0, 0, 3, 1, 1, 1, 0xff, 0xf1, 5]);
        assert_eq!((sound, unpacker.mime()), (vec![0xff, 0xf1, 5], Some("audio/aac")));
        assert!(Unpacker::default().unpack(&[0x47; 188]).is_empty());
    }

    #[test]
    fn lists() {
        let base = Url::parse("https://a.b/live/index.m3u8").unwrap();
        let text =
            "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:7\n#EXT-X-TARGETDURATION:10\n#EXTINF:10.0,\n7.ts\n#EXTINF:10.0,\n/x/8.ts\n";
        assert!(is_playlist(text) && !is_playlist("#EXTM3U\nhttp://x/"));
        let list = read(text, &base);
        assert_eq!((list.first, list.length, list.complete, list.unsupported), (7, 10, false, false));
        assert_eq!(list.segments, ["https://a.b/live/7.ts", "https://a.b/x/8.ts"]);
        assert!(read("#EXT-X-KEY:METHOD=AES-128,URI=\"k\"", &base).unsupported);
        let text = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=1x1\nv.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=48000\nlow.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=128000,CODECS=\"mp4a.40.2\"\nhigh.m3u8\n";
        assert_eq!(variant(text, &base).unwrap().as_str(), "https://a.b/live/high.m3u8");
        assert_eq!(variant("#EXTM3U", &base), None);
    }
}
