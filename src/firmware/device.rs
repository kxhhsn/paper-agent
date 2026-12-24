//! A screen on a USB cable.

use std::borrow::Cow;
use std::time::Duration;

use espflash::connection::{Connection, ResetAfterOperation, ResetBeforeOperation};
use espflash::flasher::Flasher;
use espflash::image_format::Segment;
use espflash::target::{Chip, ProgressCallbacks};
use log::{debug, info};
use serde::Serialize;
use serialport::UsbPortInfo;

use super::image::{Board, Image, SETTINGS};
use crate::util::{Fail, Res};

/// USB numbers of the serial port built into the ESP32-S3.
const BUILT_IN: (u16, u16) = (0x303a, 0x1001);
/// Those of the chips in the two editions of the M5Paper: CP2104 and CH9102.
const BRIDGES: [(u16, u16); 2] = [(0x10c4, 0xea60), (0x1a86, 0x55d4)];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Device {
    pub port: String,
    pub name: String,
    pub board: Board,
    /// The user has to allow access first.
    pub denied: bool,
    #[serde(skip)]
    pub usb: (u16, u16),
}

impl Device {
    fn new(port: String, usb: (u16, u16), denied: bool) -> Option<Self> {
        // The numbers do not say in which device a chip is. Those of the
        // M5Paper are found on many boards.
        let (board, name) = match usb {
            (vendor, _) if vendor == BUILT_IN.0 => (Board::PaperS3, "PaperS3"),
            _ if BRIDGES.contains(&usb) => (Board::M5Paper, "M5Paper，或其他 ESP32 开发板"),
            _ => return None,
        };
        Some(Self { port, name: name.into(), board, denied, usb })
    }
}

/// Screens that are plugged in.
pub fn list() -> Vec<Device> {
    #[cfg(target_os = "linux")]
    return linux();
    #[cfg(not(target_os = "linux"))]
    serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| match p.port_type {
            // macOS lists every device twice; the “tty” one waits for a carrier.
            serialport::SerialPortType::UsbPort(usb) if !p.port_name.starts_with("/dev/tty.") => {
                Device::new(p.port_name, (usb.vid, usb.pid), false)
            }
            _ => None,
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn linux() -> Vec<Device> {
    use std::ffi::CString;
    use std::fs;

    let Ok(entries) = fs::read_dir("/sys/class/tty") else { return Vec::new() };
    let mut found: Vec<Device> = entries
        .flatten()
        .filter_map(|entry| {
            let port = entry.file_name().into_string().ok()?;
            if !port.starts_with("ttyACM") && !port.starts_with("ttyUSB") {
                return None;
            }
            // The interface lies below the USB device it belongs to.
            let path = fs::canonicalize(entry.path().join("device")).ok()?;
            let usb = path.ancestors().find(|p| p.join("idVendor").is_file())?;
            let read = |name: &str| {
                let text = fs::read_to_string(usb.join(name)).unwrap_or_default();
                u16::from_str_radix(text.trim(), 16).unwrap_or(0)
            };
            let port = format!("/dev/{port}");
            let name = CString::new(port.as_str()).ok()?;
            // SAFETY: the pointer is valid for the duration of the call.
            let denied = unsafe { libc::access(name.as_ptr(), libc::R_OK | libc::W_OK) } != 0;
            Device::new(port, (read("idVendor"), read("idProduct")), denied)
        })
        .collect();
    found.sort_by(|a, b| a.port.cmp(&b.port));
    found
}

pub fn cannot_open(error: &serialport::Error) -> Fail {
    use std::io::ErrorKind;
    let text = match error.kind() {
        serialport::ErrorKind::Io(ErrorKind::PermissionDenied) => "没有权限访问这个 USB 设备，请先点“授权”。",
        serialport::ErrorKind::NoDevice | serialport::ErrorKind::Io(ErrorKind::NotFound) => {
            "设备已经断开，请重新连接。"
        }
        _ => "设备正被其他程序占用，请关闭串口工具后再试。",
    };
    Fail::Service(text.into())
}

/// Stages of writing, in the order they happen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Connecting,
    /// Share of the image written so far.
    Writing(f32),
    Restarting,
}

struct Progress<'a> {
    report: &'a mut dyn FnMut(Step),
    /// Bytes of finished parts, of the current one and of all.
    done: usize,
    sizes: Vec<usize>,
    blocks: usize,
    total: usize,
}

impl ProgressCallbacks for Progress<'_> {
    fn init(&mut self, _: u32, total: usize) {
        self.blocks = total.max(1);
    }
    fn update(&mut self, current: usize) {
        let part = self.sizes.first().copied().unwrap_or(0) as f32 * current as f32 / self.blocks as f32;
        (self.report)(Step::Writing((self.done as f32 + part) / self.total as f32));
    }
    fn verifying(&mut self) {}
    fn finish(&mut self, _: bool) {
        self.done += if self.sizes.is_empty() { 0 } else { self.sizes.remove(0) };
        (self.report)(Step::Writing(self.done as f32 / self.total as f32));
    }
}

fn failed(error: espflash::Error, board: Board) -> Fail {
    use espflash::Error::*;
    debug!("flashing: {error:?}");
    // How to start the loader by hand.
    let again = match board {
        Board::PaperS3 => "请按住侧边电源键，等背面红灯闪烁后松开，再试一次。",
        Board::M5Paper => "请换一根数据线或 USB 口，再试一次。",
    };
    let text = match &error {
        ChipMismatch(..) | ChipDetectError(_) => format!("这个设备不是 {}，没有写入。", board.name()),
        VerifyFailed => "写入后的校验没有通过，请换一根数据线或 USB 口再试一次。".into(),
        FlashConnect => format!("读不到设备的闪存。{again}"),
        Connection(_) => format!("没有连上设备。{again}"),
        _ => format!("刷写中断：{error}。{again}"),
    };
    Fail::Service(text)
}

/// Write an image and start it. Blocks for as long as that takes. The answer
/// tells whether the device restarted by itself.
///
/// Unchanged parts are skipped and every written part is read back and
/// compared by the device.
pub fn flash(port: &str, image: &Image, forget_settings: bool, report: &mut dyn FnMut(Step)) -> Res<bool> {
    report(Step::Connecting);
    let settings = serialport::new(port, 115_200).timeout(Duration::from_secs(3));
    // A service that inspects new modems may hold the port for a moment.
    let mut serial = Err(serialport::Error::new(serialport::ErrorKind::NoDevice, ""));
    for _ in 0..8 {
        serial = settings.clone().open_native();
        match &serial {
            Err(e) if !matches!(e.kind(), serialport::ErrorKind::Io(std::io::ErrorKind::PermissionDenied)) => {
                std::thread::sleep(Duration::from_millis(500));
            }
            _ => break,
        }
    }
    let serial = serial.map_err(|e| cannot_open(&e))?;
    // How a board is restarted depends on its USB chip.
    let usual = if image.board == Board::PaperS3 { BUILT_IN } else { BRIDGES[0] };
    let (vid, pid) = list().into_iter().find(|d| d.port == port).map_or(usual, |d| d.usb);
    let usb = UsbPortInfo { vid, pid, serial_number: None, manufacturer: None, product: None };
    let (chip, speed) = match image.board {
        // The port inside the chip has no speed.
        Board::PaperS3 => (Chip::Esp32s3, None),
        Board::M5Paper => (Chip::Esp32, Some(460_800)),
    };
    let failed = |error| failed(error, image.board);
    // The port of a test device has no reset lines.
    let before =
        if port.starts_with("/dev/pts/") { ResetBeforeOperation::NoReset } else { ResetBeforeOperation::DefaultReset };
    let connection = Connection::new(serial, usb, ResetAfterOperation::NoResetNoStub, before, 115_200);
    let mut flasher = Flasher::connect(connection, true, true, true, Some(chip), speed).map_err(failed)?;
    if forget_settings {
        flasher.erase_region(SETTINGS.0, SETTINGS.1).map_err(failed)?;
    }
    let parts = image.parts();
    let sizes: Vec<usize> = parts.iter().map(|(_, data)| data.len()).collect();
    let mut progress = Progress { report, done: 0, total: sizes.iter().sum::<usize>().max(1), sizes, blocks: 1 };
    (progress.report)(Step::Writing(0.0));
    let segments: Vec<Segment> = parts
        .into_iter()
        .map(|(addr, data)| {
            let mut data = Cow::Borrowed(data);
            if data.len() % 4 != 0 {
                let padded = data.len().next_multiple_of(4);
                data.to_mut().resize(padded, 0xff);
            }
            Segment { addr, data }
        })
        .collect();
    flasher.write_bins_to_flash(&segments, &mut progress).map_err(failed)?;
    (progress.report)(Step::Restarting);
    // Started by its power button, the device stays in download mode after an
    // ordinary reset and needs its watchdog.
    let chip = flasher.chip();
    let connection = flasher.connection();
    let restarted = match chip.can_rtc_wdt_reset(connection) {
        Ok(true) => chip.rtc_wdt_reset(connection),
        _ => connection.reset(),
    };
    if let Err(e) = &restarted {
        info!("设备没有自动重启：{e}");
    }
    Ok(restarted.is_ok())
}
