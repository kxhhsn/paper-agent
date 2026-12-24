//! The voice remote on Windows.
//!
//! Speech arrives through the system's Bluetooth interface, keys through raw
//! input. Windows does not let a program keep a keyboard to itself, so the
//! remote's keys also reach the window in front.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as queue;
use std::time::{Duration, Instant};

use log::{debug, info};
use tokio::sync::mpsc;
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristic, GattClientCharacteristicConfigurationDescriptorValue, GattCommunicationStatus,
    GattDeviceService, GattValueChangedEventArgs, GattWriteOption,
};
use windows::Devices::Bluetooth::{BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice};
use windows::Devices::Enumeration::DeviceInformation;
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};
use windows::core::{Error, GUID, HRESULT};

use super::atvv::{self, Event, Receiver};
use super::{Paired, Signal};
use crate::util::{Fail, Res};

type Result<T> = windows::core::Result<T>;

fn guid(text: &str) -> GUID {
    GUID::from_u128(u128::from_str_radix(&text.replace('-', ""), 16).expect("valid identifier"))
}

fn number(address: &str) -> Option<u64> {
    u64::from_str_radix(&address.replace([':', '-'], ""), 16).ok()
}

fn written(address: u64) -> String {
    let bytes = address.to_be_bytes();
    bytes[2..].iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

fn failure(text: &str) -> Error {
    Error::new(HRESULT(0x8000_4005_u32 as i32), text)
}

fn service(device: &BluetoothLEDevice, mode: BluetoothCacheMode) -> Result<GattDeviceService> {
    let found = device.GetGattServicesForUuidWithCacheModeAsync(guid(atvv::SERVICE), mode)?.join()?;
    if found.Status()? != GattCommunicationStatus::Success || found.Services()?.Size()? == 0 {
        return Err(failure("the remote is asleep or has no voice service"));
    }
    found.Services()?.GetAt(0)
}

pub async fn paired() -> Res<Vec<Paired>> {
    let list = || -> Result<Vec<Paired>> {
        let selector = BluetoothLEDevice::GetDeviceSelectorFromPairingState(true)?;
        let mut found = Vec::new();
        for about in DeviceInformation::FindAllAsyncAqsFilter(&selector)?.join()? {
            let Ok(device) = BluetoothLEDevice::FromIdAsync(&about.Id()?)?.join() else { continue };
            found.push(Paired {
                address: written(device.BluetoothAddress()?),
                name: device.Name()?.to_string(),
                connected: device.ConnectionStatus()? == BluetoothConnectionStatus::Connected,
                voice: service(&device, BluetoothCacheMode::Cached).is_ok(),
                keyboard: false,
            });
        }
        found.sort_by(|a, b| b.voice.cmp(&a.voice).then_with(|| a.name.cmp(&b.name)));
        Ok(found)
    };
    let failed = || Fail::Service("无法读取蓝牙设备，请确认系统蓝牙已打开。".into());
    match tokio::task::spawn_blocking(list).await {
        Ok(Ok(found)) => Ok(found),
        Ok(Err(e)) => {
            debug!("bluetooth: {e}");
            Err(failed())
        }
        Err(_) => Err(failed()),
    }
}

/// Ends the threads when the task that waits for them is dropped.
struct Stop(Arc<AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub async fn run(address: &str, signals: &mpsc::Sender<Signal>) {
    let Some(address) = number(address) else { return };
    let stop = Arc::new(AtomicBool::new(false));
    let _guard = Stop(stop.clone());
    let (sender, stopped) = (signals.clone(), stop.clone());
    std::thread::spawn(move || {
        while !stopped.load(Ordering::Relaxed) {
            if let Err(e) = talk(address, &sender, &stopped) {
                debug!("remote: {e}");
            }
            if sender.blocking_send(Signal::Connection("等待唤醒")).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
    let (sender, stopped) = (signals.clone(), stop.clone());
    std::thread::spawn(move || keys::listen(address, &sender, &stopped));
    std::future::pending::<()>().await;
}

enum Packet {
    Audio(Vec<u8>),
    Control(Vec<u8>),
    Gone,
}

fn bytes(buffer: &IBuffer) -> Result<Vec<u8>> {
    let reader = DataReader::FromBuffer(buffer)?;
    let mut data = vec![0; reader.UnconsumedBufferLength()? as usize];
    reader.ReadBytes(&mut data)?;
    Ok(data)
}

fn characteristic(service: &GattDeviceService, id: &str) -> Result<GattCharacteristic> {
    let found = service.GetCharacteristicsForUuidAsync(guid(id))?.join()?;
    if found.Status()? != GattCommunicationStatus::Success || found.Characteristics()?.Size()? == 0 {
        return Err(failure("the remote does not answer"));
    }
    found.Characteristics()?.GetAt(0)
}

fn follow(from: &GattCharacteristic, to: queue::Sender<Packet>, kind: fn(Vec<u8>) -> Packet) -> Result<()> {
    from.ValueChanged(&TypedEventHandler::new(move |_, event: windows::core::Ref<GattValueChangedEventArgs>| {
        if let Some(event) = event.as_ref()
            && let Ok(data) = event.CharacteristicValue().and_then(|b| bytes(&b))
        {
            let _ = to.send(kind(data));
        }
        Ok(())
    }))?;
    let notify = GattClientCharacteristicConfigurationDescriptorValue::Notify;
    match from.WriteClientCharacteristicConfigurationDescriptorAsync(notify)?.join()? {
        GattCommunicationStatus::Success => Ok(()),
        _ => Err(failure("notifications were refused")),
    }
}

/// Exchange voice messages until the remote goes to sleep.
fn talk(address: u64, signals: &mpsc::Sender<Signal>, stop: &AtomicBool) -> Result<()> {
    let send = |signal| signals.blocking_send(signal).map_err(|_| failure("receiver gone"));
    let device = BluetoothLEDevice::FromBluetoothAddressAsync(address)?.join()?;
    let service = service(&device, BluetoothCacheMode::Uncached)?;
    send(Signal::Connection("正在连接"))?;
    let write = characteristic(&service, atvv::WRITE)?;
    let (packets, waiting) = queue::channel();
    follow(&characteristic(&service, atvv::AUDIO)?, packets.clone(), Packet::Audio)?;
    follow(&characteristic(&service, atvv::CONTROL)?, packets.clone(), Packet::Control)?;
    device.ConnectionStatusChanged(&TypedEventHandler::new(
        move |device: windows::core::Ref<BluetoothLEDevice>, _| {
            if let Some(device) = device.as_ref()
                && device.ConnectionStatus()? == BluetoothConnectionStatus::Disconnected
            {
                let _ = packets.send(Packet::Gone);
            }
            Ok(())
        },
    ))?;
    let command = |data: &[u8]| -> Result<()> {
        let writer = DataWriter::new()?;
        writer.WriteBytes(data)?;
        write
            .WriteValueWithOptionAsync(&writer.DetachBuffer()?, GattWriteOption::WriteWithoutResponse)?
            .join()
            .map(drop)
    };
    command(atvv::GET_CAPABILITIES)?;
    let mut receiver = Receiver::default();
    let begun = Instant::now();
    let result = loop {
        if stop.load(Ordering::Relaxed) {
            break Ok(());
        }
        let patience =
            receiver.deadline().map_or(Duration::from_millis(500), |t| t.saturating_duration_since(Instant::now()));
        let events = match waiting.recv_timeout(patience) {
            Ok(Packet::Audio(data)) => receiver.audio(&data, Instant::now()),
            Ok(Packet::Control(data)) => match receiver.control(&data, Instant::now()) {
                Ok(events) => events,
                Err(e) => break Err(failure(e)),
            },
            Ok(Packet::Gone) | Err(queue::RecvTimeoutError::Disconnected) => break Ok(()),
            Err(queue::RecvTimeoutError::Timeout)
                if !receiver.is_ready() && begun.elapsed() > Duration::from_secs(8) =>
            {
                break Err(failure("the remote did not answer"));
            }
            Err(queue::RecvTimeoutError::Timeout) => receiver.tick(Instant::now()),
        };
        for event in events {
            match event {
                Event::Ready => {
                    info!("遥控器已连接");
                    send(Signal::Connection("已连接"))?;
                }
                Event::Command(data) => command(data)?,
                event => send(Signal::Voice(event))?,
            }
        }
    };
    for event in receiver.disconnect() {
        send(Signal::Voice(event))?;
    }
    result
}

mod keys {
    use std::mem::size_of;

    use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::Input::{
        GetRawInputData, GetRawInputDeviceInfoW, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT,
        RIDEV_INPUTSINK, RIDI_DEVICENAME, RIM_TYPEKEYBOARD, RegisterRawInputDevices,
    };
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;

    use parking_lot::Mutex;

    use super::super::KeyState;
    use super::*;

    /// Name of a key as it appears in saved mappings, which use Linux names.
    fn name(key: VIRTUAL_KEY) -> Option<&'static str> {
        Some(match key {
            VK_UP => "KEY_UP",
            VK_DOWN => "KEY_DOWN",
            VK_LEFT => "KEY_LEFT",
            VK_RIGHT => "KEY_RIGHT",
            VK_RETURN => "KEY_ENTER",
            VK_ESCAPE => "KEY_ESC",
            VK_BROWSER_BACK => "KEY_BACK",
            VK_BACK => "KEY_BACKSPACE",
            VK_HOME => "KEY_HOME",
            VK_BROWSER_HOME => "KEY_HOMEPAGE",
            VK_APPS => "KEY_COMPOSE",
            VK_F5 => "KEY_F5",
            VK_F24 => "KEY_F24",
            VK_OEM_3 => "KEY_GRAVE",
            VK_PRIOR => "KEY_PAGEUP",
            VK_NEXT => "KEY_PAGEDOWN",
            VK_BROWSER_SEARCH => "KEY_SEARCH",
            VK_MEDIA_PLAY_PAUSE => "KEY_PLAYPAUSE",
            VK_MEDIA_NEXT_TRACK => "KEY_NEXTSONG",
            VK_MEDIA_PREV_TRACK => "KEY_PREVIOUSSONG",
            VK_MEDIA_STOP => "KEY_STOP",
            _ => return None,
        })
    }

    /// Remotes and who wants their keys. Windows allows one listener per
    /// program, so all of them share it.
    static ROUTES: Mutex<Vec<(String, mpsc::Sender<Signal>)>> = Mutex::new(Vec::new());
    static RUNNING: AtomicBool = AtomicBool::new(false);

    /// The path of a Bluetooth keyboard contains the address of its device.
    fn owner(device: HANDLE) -> Option<mpsc::Sender<Signal>> {
        let mut size = 0u32;
        // SAFETY: the first call only asks for the length of the name.
        unsafe { GetRawInputDeviceInfoW(Some(device), RIDI_DEVICENAME, None, &mut size) };
        let mut text = vec![0u16; size as usize + 1];
        // SAFETY: the buffer holds as many characters as announced.
        let count =
            unsafe { GetRawInputDeviceInfoW(Some(device), RIDI_DEVICENAME, Some(text.as_mut_ptr().cast()), &mut size) };
        if count == u32::MAX {
            return None;
        }
        let path = String::from_utf16_lossy(&text).to_ascii_lowercase();
        ROUTES.lock().iter().find(|(address, _)| path.contains(address)).map(|(_, signals)| signals.clone())
    }

    unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: the default treatment of a message this program ignores.
        unsafe { DefWindowProcW(window, message, w, l) }
    }

    pub fn listen(address: u64, signals: &mpsc::Sender<Signal>, stop: &AtomicBool) {
        let address = format!("{address:012x}");
        ROUTES.lock().push((address.clone(), signals.clone()));
        if !RUNNING.swap(true, Ordering::SeqCst) {
            std::thread::spawn(|| {
                if let Err(e) = serve() {
                    debug!("remote keys: {e}");
                }
                RUNNING.store(false, Ordering::SeqCst);
            });
        }
        let _ = signals.blocking_send(Signal::Keys(KeyState::Shared));
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(300));
        }
        ROUTES.lock().retain(|(known, sender)| *known != address || !sender.same_channel(signals));
    }

    /// Hand out keys until nobody wants them any more.
    fn serve() -> Result<()> {
        // SAFETY: a hidden window for messages, used on this thread only.
        let window = unsafe {
            let module = GetModuleHandleW(None)?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: module.into(),
                lpszClassName: w!("PaperAgentKeys"),
                ..Default::default()
            };
            RegisterClassW(&class);
            CreateWindowExW(
                Default::default(),
                w!("PaperAgentKeys"),
                w!(""),
                Default::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(module.into()),
                None,
            )?
        };
        let keyboard = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: RIDEV_INPUTSINK, hwndTarget: window };
        // SAFETY: the structure describes itself with its size.
        unsafe { RegisterRawInputDevices(&[keyboard], size_of::<RAWINPUTDEVICE>() as u32)? };
        let mut held: Option<&str> = None;
        while !ROUTES.lock().is_empty() {
            let mut message = MSG::default();
            // SAFETY: wait for input for a while, then look at the messages.
            let any = unsafe {
                MsgWaitForMultipleObjects(None, false, 500, QS_ALLINPUT);
                PeekMessageW(&mut message, Some(window), 0, 0, PM_REMOVE).as_bool()
            };
            if !any {
                continue;
            }
            if message.message != WM_INPUT {
                // SAFETY: ordinary message handling.
                unsafe { DispatchMessageW(&message) };
                continue;
            }
            let mut input = RAWINPUT::default();
            let mut size = size_of::<RAWINPUT>() as u32;
            // SAFETY: the buffer is as large as announced.
            let read = unsafe {
                GetRawInputData(
                    HRAWINPUT(message.lParam.0 as _),
                    RID_INPUT,
                    Some((&raw mut input).cast()),
                    &mut size,
                    size_of::<RAWINPUTHEADER>() as u32,
                )
            };
            if read == u32::MAX || input.header.dwType != RIM_TYPEKEYBOARD.0 {
                continue;
            }
            let Some(signals) = owner(input.header.hDevice) else { continue };
            // SAFETY: the type was checked above.
            let key = unsafe { input.data.keyboard };
            let Some(name) = name(VIRTUAL_KEY(key.VKey)) else { continue };
            let value = if key.Flags as u32 & RI_KEY_BREAK != 0 {
                held = None;
                0
            } else if held.replace(name) == Some(name) {
                2
            } else {
                1
            };
            let _ = signals.blocking_send(Signal::Key(name.to_string(), value));
        }
        // SAFETY: the window belongs to this thread.
        unsafe { DestroyWindow(window) }
    }
}
