//! Names in ID3v2 tags whose characters were written in the wrong order.
//!
//! Some programs store UTF-16 without the mark that tells which byte of a
//! character comes first, and in the other order than the standard assumes
//! then. Read that way, characters such as “回”, “飞” or “站” look like one
//! half of a pair and are lost for good. So the bytes themselves are read.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// Title, artist and album in the versions of the format.
const NAMES: [[&[u8]; 2]; 3] = [[b"TIT2", b"TT2"], [b"TPE1", b"TP1"], [b"TALB", b"TAL"]];
/// Longer than any name.
const LONGEST: u64 = 4096;

/// Title, artist and album, if at least one of them makes no sense in the
/// order it should have, but does in the other. Others are empty.
pub fn swapped_names(path: &Path) -> Option<[String; 3]> {
    let texts = unmarked(&mut BufReader::new(File::open(path).ok()?))?;
    let read = |text: &[u8], order: fn([u8; 2]) -> u16| {
        let units = text.as_chunks::<2>().0.iter().map(|pair| order(*pair)).take_while(|unit| *unit != 0);
        String::from_utf16(&units.collect::<Vec<u16>>()).ok()
    };
    let swapped = |text: &Vec<u8>| read(text, u16::from_be_bytes).is_none() && read(text, u16::from_le_bytes).is_some();
    // One program wrote all of them.
    let all = texts.iter().any(swapped);
    all.then(|| texts.map(|text| read(&text, u16::from_le_bytes).unwrap_or_default().trim().to_string()))
}

/// The bytes of those names that are UTF-16 without a mark.
fn unmarked(file: &mut (impl Read + Seek)) -> Option<[Vec<u8>; 3]> {
    fn bytes<const N: usize>(file: &mut impl Read) -> Option<[u8; N]> {
        let mut bytes = [0; N];
        file.read_exact(&mut bytes).ok().map(|()| bytes)
    }
    let seven = |bytes: [u8; 4]| bytes.iter().fold(0u32, |sum, byte| sum << 7 | (byte & 0x7f) as u32) as u64;
    let [b'I', b'D', b'3', version @ 2..=4, _, flags, size @ ..] = bytes::<10>(file)? else { return None };
    // A tag with filler bytes was written by a program that knows the format.
    if flags & 0x80 != 0 {
        return None;
    }
    let end = 10 + seven(size);
    if flags & 0x40 != 0 && version > 2 {
        let more = bytes::<4>(file)?;
        let more = if version == 3 { u32::from_be_bytes(more) as i64 } else { seven(more) as i64 - 4 };
        file.seek(SeekFrom::Current(more)).ok()?;
    }
    let mut texts = [const { Vec::new() }; 3];
    while file.stream_position().ok()? + 10 < end {
        let (id, size) = if version == 2 {
            let [a, b, c, size @ ..] = bytes::<6>(file)?;
            (vec![a, b, c], u32::from_be_bytes([0, size[0], size[1], size[2]]) as u64)
        } else {
            let [a, b, c, d, w, x, y, z, _, _] = bytes::<10>(file)?;
            let size = [w, x, y, z];
            (vec![a, b, c, d], if version == 3 { u32::from_be_bytes(size) as u64 } else { seven(size) })
        };
        // The rest of a tag is empty.
        if id[0] == 0 {
            break;
        }
        let name = NAMES.iter().position(|ids| ids.contains(&&id[..])).filter(|_| size <= LONGEST);
        let Some(name) = name else {
            file.seek(SeekFrom::Current(size as i64)).ok()?;
            continue;
        };
        let mut body = vec![0; size as usize];
        file.read_exact(&mut body).ok()?;
        if let [1 | 2, text @ ..] = &body[..]
            && !matches!(text, [0xff, 0xfe, ..] | [0xfe, 0xff, ..])
            && texts[name].is_empty()
        {
            texts[name] = text.to_vec();
        }
    }
    Some(texts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(version: u8, id: &str, body: &[u8]) -> Vec<u8> {
        let size = (body.len() as u32).to_be_bytes();
        let (size, flags) = if version == 2 { (&size[1..], &[][..]) } else { (&size[..], &[0, 0][..]) };
        [id.as_bytes(), size, flags, body].concat()
    }

    fn file(version: u8, frames: &[Vec<u8>]) -> tempfile::NamedTempFile {
        let frames = [frames.concat(), vec![0; 40]].concat();
        let size = [(frames.len() >> 7) as u8, (frames.len() & 0x7f) as u8];
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), [&[b'I', b'D', b'3', version, 0, 0, 0, 0], &size[..], &frames].concat()).unwrap();
        file
    }

    fn little(text: &str) -> Vec<u8> {
        std::iter::once(1).chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect()
    }

    #[test]
    fn lost_characters_come_back() {
        // Names from a real library. Each has a character that disappears.
        for (title, artist, album) in [
            ("爱的回归线", "陈每文/陈韵若", "爱情公寓3原声音乐"),
            ("难忘今宵", "李谷一", "卡拉OK3"),
            ("站在草原望北京", "乌兰图雅", "站在草原望北京"),
            ("渴望", "毛阿敏", "歌声飞扬60年——新中国成立"),
            ("快眠自然音樂‧蛙", "Bjorn Lynne", "快眠自然音樂‧蛙"),
        ] {
            let picture = frame(3, "APIC", &[7; 900]);
            let names = [frame(3, "TPE1", &little(artist)), picture, frame(3, "TIT2", &little(title))];
            let file = file(3, &[&names[..], &[frame(3, "TALB", &little(album))]].concat());
            assert_eq!(swapped_names(file.path()).unwrap(), [title, artist, album]);
        }
        let old = file(2, &[frame(2, "TT2", &little("黄飞鸿传奇\0")), frame(2, "TP1", b"\0Wong")]);
        assert_eq!(swapped_names(old.path()).unwrap(), ["黄飞鸿传奇", "", ""]);
    }

    #[test]
    fn right_tags_are_left_alone() {
        let marked = [&[1, 0xff, 0xfe][..], &little("爱的回归线")[1..]].concat();
        let big: Vec<u8> = std::iter::once(2).chain("爱的回归线".encode_utf16().flat_map(u16::to_be_bytes)).collect();
        for body in [&marked[..], &big, b"\0Honor", b"\x03\xe5\x9b\x9e", b"\x01", b""] {
            assert_eq!(swapped_names(file(4, &[frame(4, "TIT2", body)]).path()), None, "{body:?}");
        }
        // Nor is there a surprise in files that end early or hold no tag.
        for bytes in
            [&b"ID3\x03\0\0\0\0\x02\0TIT2\0\0\0\xffx"[..], b"ID3", b"\xff\xfb\x90\x64 sound, but no tag at all", b""]
        {
            let file = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(file.path(), bytes).unwrap();
            assert_eq!(swapped_names(file.path()), None);
        }
    }
}
