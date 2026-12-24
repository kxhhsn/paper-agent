//! What a firmware file contains and which parts of the flash it needs.

use serde::Serialize;

use crate::util::{Res, input};

const SECTOR: usize = 4096;
const PARTITIONS: usize = 0x8000;
const APPLICATION: usize = 0x10000;
const LARGEST: usize = 16 * 1024 * 1024;
/// Settings of the device, such as its Wi-Fi password.
pub const SETTINGS: (u32, u32) = (0x9000, 0x5000);
/// The firmware carries its version behind this text.
const MARK: &[u8] = b"PaperAgentFirmware/";

/// The boards there is firmware for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Board {
    PaperS3,
    M5Paper,
}

impl Board {
    pub const ALL: [Self; 2] = [Self::PaperS3, Self::M5Paper];

    pub fn name(self) -> &'static str {
        match self {
            Self::PaperS3 => "PaperS3",
            Self::M5Paper => "M5Paper",
        }
    }

    /// As in the names of published files.
    pub fn id(self) -> &'static str {
        match self {
            Self::PaperS3 => "papers3",
            Self::M5Paper => "m5paper",
        }
    }

    /// Identifier of its chip in an image header: ESP32-S3 and ESP32.
    fn chip(self) -> u16 {
        match self {
            Self::PaperS3 => 9,
            Self::M5Paper => 0,
        }
    }

    /// Where its chip looks for the bootloader.
    fn start(self) -> usize {
        match self {
            Self::PaperS3 => 0,
            Self::M5Paper => 0x1000,
        }
    }
}

/// A complete image for address 0, as published with every release.
pub struct Image {
    data: Vec<u8>,
    pub board: Board,
    pub version: Option<String>,
}

/// The chip a program at this place is for.
fn program(data: &[u8], at: usize) -> Option<u16> {
    let header = data.get(at..at + 14)?;
    (header[0] == 0xe9).then(|| u16::from_le_bytes([header[12], header[13]]))
}

impl Image {
    pub fn parse(data: Vec<u8>) -> Res<Self> {
        if data.len() > LARGEST || data.len() < APPLICATION + SECTOR {
            return input("固件文件的大小不对，请选择发布页里以 paper-agent- 开头的 .bin 文件。");
        }
        // Only the layout of the ESP32 leaves the first sector empty.
        let board = Board::ALL.into_iter().find(|b| {
            program(&data, b.start()) == Some(b.chip()) && data[..b.start()].iter().all(|byte| *byte == 0xff)
        });
        let Some(board) = board else {
            let other = program(&data, 0).or(program(&data, 0x1000)).is_some();
            return input(if other {
                "这个固件是给别的芯片用的，不能装到 PaperS3 或 M5Paper 上。"
            } else {
                "这不是完整的屏幕固件，请选择发布页里以 paper-agent- 开头的 .bin 文件。"
            });
        };
        if data[PARTITIONS..PARTITIONS + 2] != [0xaa, 0x50] || program(&data, APPLICATION) != Some(board.chip()) {
            return input("这不是完整的屏幕固件，请选择发布页里以 paper-agent- 开头的 .bin 文件。");
        }
        let version = data.windows(MARK.len()).position(|w| w == MARK).map(|at| {
            let rest = &data[at + MARK.len()..];
            let end =
                rest.iter().take(40).position(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+')));
            String::from_utf8_lossy(&rest[..end.unwrap_or(0)]).into_owned()
        });
        Ok(Self { data, board, version: version.filter(|v| !v.is_empty()) })
    }

    /// Bytes of the file.
    pub fn size(&self) -> usize {
        self.data.len()
    }

    /// The parts to write. Blank sectors are left out, which keeps the
    /// device's settings and saves time.
    pub fn parts(&self) -> Vec<(u32, &[u8])> {
        let mut parts: Vec<(usize, usize)> = Vec::new();
        for (i, sector) in self.data.chunks(SECTOR).enumerate() {
            let (start, end) = (i * SECTOR, i * SECTOR + sector.len());
            let settings = start >= SETTINGS.0 as usize && start < (SETTINGS.0 + SETTINGS.1) as usize;
            if settings || sector.iter().all(|b| *b == 0xff) {
                continue;
            }
            match parts.last_mut() {
                Some((_, last)) if *last == start => *last = end,
                _ => parts.push((start, end)),
            }
        }
        parts.into_iter().map(|(start, end)| (start as u32, &self.data[start..end])).collect()
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// The layout of a real release with made-up contents.
    pub fn sample(board: Board, version: &str) -> Vec<u8> {
        let mut data = vec![0xff; 0x40000];
        let header = [0xe9, 1, 2, 0x4f, 0, 0, 0, 0x40, 0xee, 0, 0, 0, board.chip() as u8, 0];
        for (at, length) in [(board.start(), 0x3a00), (APPLICATION, 0x30000 - 7)] {
            for (i, byte) in data[at..at + length].iter_mut().enumerate() {
                *byte = ((i * 31) >> 3) as u8;
            }
            data[at..at + 14].copy_from_slice(&header);
        }
        data[PARTITIONS..PARTITIONS + 0xc00].fill(0x11);
        data[PARTITIONS..PARTITIONS + 2].copy_from_slice(&[0xaa, 0x50]);
        data[0xe000..0xe020].fill(1);
        let mark = [MARK, version.as_bytes(), &[0]].concat();
        data[0x20000..0x20000 + mark.len()].copy_from_slice(&mark);
        data.truncate(APPLICATION + 0x30000 - 7);
        data
    }

    #[test]
    fn blank_sectors_and_settings_are_left_alone() {
        for board in Board::ALL {
            let image = Image::parse(sample(board, "1.2.0")).unwrap();
            assert_eq!((image.board, image.version.as_deref()), (board, Some("1.2.0")));
            let parts: Vec<(u32, usize)> = image.parts().iter().map(|(at, data)| (*at, data.len())).collect();
            let boot = (board.start() as u32, 0x4000);
            assert_eq!(parts, [boot, (0x8000, 0x1000), (0xe000, 0x1000), (0x10000, 0x30000 - 7)]);
        }
        let mut with_settings = sample(Board::PaperS3, "1.2.0");
        with_settings[0x9000..0xe000].fill(7);
        assert!(
            Image::parse(with_settings)
                .unwrap()
                .parts()
                .iter()
                .all(|(at, d)| *at + d.len() as u32 <= 0x9000 || *at >= 0xe000)
        );
    }

    #[test]
    fn other_files_are_refused() {
        let good = sample(Board::PaperS3, "1");
        for (at, byte) in [(0, 0), (12, 5), (PARTITIONS, 0), (APPLICATION, 0), (APPLICATION + 12, 0)] {
            let mut bad = good.clone();
            bad[at] = byte;
            assert!(Image::parse(bad).is_err(), "{at:x}");
        }
        // Something in front of the bootloader of the older chip.
        let mut bad = sample(Board::M5Paper, "1");
        bad[8] = 0;
        assert!(Image::parse(bad).is_err());
        assert!(Image::parse(vec![0xe9; 100]).is_err());
        let mut unmarked = good;
        unmarked[0x20000] = b'X';
        assert_eq!(Image::parse(unmarked).unwrap().version, None);
    }
}
