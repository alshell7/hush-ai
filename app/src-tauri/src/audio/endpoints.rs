//! What the system knows about its audio devices, asked cheaply enough to ask all day.
//!
//! cpal lists devices by probing every format of each one: about 70 ms on Windows, and it can
//! open the devices. The questions here read names and states only.
//!
//! The important one is [`in_use`]: whether another app records Hush AI Microphone, or plays to
//! Hush AI Speaker, right now. Hush opens the real microphone and speakers only while the
//! answer is yes, so the system's microphone indicator is off and the computer can rest
//! between calls.
//!
//! - macOS: Core Audio's "is running somewhere" property of the Hush devices.
//! - Windows: the active audio sessions of the endpoint, without Hush's own.
//! - Linux: not known; Hush keeps its streams open as before.

/// Hush's own devices, as other apps see them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Own {
    Microphone,
    Speaker,
}

/// Whether another app uses the device now. `None`: this system cannot tell, or the device is
/// not set up.
pub fn in_use(device: Own) -> Option<bool> {
    platform::in_use(device)
}

/// Names of the connected devices in one direction, as cpal names them.
pub fn names(input: bool) -> Vec<String> {
    platform::names(input)
}

pub fn default_name(input: bool) -> Option<String> {
    platform::default_name(input)
}

/// A device without hardware behind it: Hush's own, or a virtual cable. Never a source for the
/// real microphone, and never where Hush plays their voice.
pub fn is_virtual(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.starts_with("hush ai")
        || lower.contains("vb-audio")
        || lower.starts_with("cable ")
        || lower.starts_with("cable-")
        || lower.starts_with("hi-fi cable")
}

/// The microphone to open when the user follows the system default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Follow {
    /// The system's default is a real microphone.
    Default,
    /// The default is a virtual device: people make Hush AI Microphone the system's
    /// microphone, and Hush must not record itself. Open this one instead.
    Named(String),
    /// Only virtual microphones are connected.
    Nothing,
}

pub fn real_microphone() -> Follow {
    let default = default_name(true);
    if default.as_deref().is_none_or(|name| !is_virtual(name)) {
        return Follow::Default;
    }
    pick_real(default.as_deref(), &names(true))
}

fn pick_real(default: Option<&str>, names: &[String]) -> Follow {
    if default.is_none_or(|name| !is_virtual(name)) {
        return Follow::Default;
    }
    let rank = |name: &str| {
        let lower = name.to_lowercase();
        // What the computer itself plays is not a voice; the built-in microphone is a safe pick.
        if lower.contains("stereo mix") || lower.contains("what u hear") {
            2
        } else if lower.contains("macbook") || lower.contains("built-in") {
            0
        } else {
            1
        }
    };
    names
        .iter()
        .filter(|name| !is_virtual(name))
        .min_by_key(|name| rank(name))
        .map_or(Follow::Nothing, |name| Follow::Named(name.clone()))
}

#[cfg(target_os = "macos")]
pub use platform::{adopt_defaults, directions, release_defaults};

#[cfg(target_os = "macos")]
mod platform {
    use super::Own;
    use std::cell::Cell;
    use std::ffi::{c_char, c_void};
    use std::ptr::{null, null_mut};

    type ObjectId = u32;

    #[repr(C)]
    struct Address {
        selector: u32,
        scope: u32,
        element: u32,
    }

    #[link(name = "CoreAudio", kind = "framework")]
    extern "C" {
        fn AudioObjectGetPropertyDataSize(
            object: ObjectId,
            address: *const Address,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: *mut u32,
        ) -> i32;
        fn AudioObjectGetPropertyData(
            object: ObjectId,
            address: *const Address,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: *mut u32,
            data: *mut c_void,
        ) -> i32;
        fn AudioObjectSetPropertyData(
            object: ObjectId,
            address: *const Address,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: u32,
            data: *const c_void,
        ) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithCString(
            allocator: *const c_void,
            text: *const c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFStringGetCString(
            string: *const c_void,
            buffer: *mut c_char,
            size: isize,
            encoding: u32,
        ) -> u8;
        fn CFRelease(object: *const c_void);
    }

    const UTF8: u32 = 0x0800_0100;
    const SYSTEM: ObjectId = 1;
    const GLOBAL: u32 = code(b"glob");
    const INPUT: u32 = code(b"inpt");
    const OUTPUT: u32 = code(b"outp");
    const DEVICES: u32 = code(b"dev#");
    const DEFAULT_INPUT: u32 = code(b"dIn ");
    const DEFAULT_OUTPUT: u32 = code(b"dOut");
    const FROM_UID: u32 = code(b"uidd");
    const NAME: u32 = code(b"lnam");
    const STREAMS: u32 = code(b"stm#");
    const RUNNING_SOMEWHERE: u32 = code(b"gone");

    const fn code(text: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*text)
    }

    fn address(selector: u32, scope: u32) -> Address {
        Address {
            selector,
            scope,
            element: 0,
        }
    }

    fn read_u32(object: ObjectId, selector: u32, scope: u32) -> Option<u32> {
        let mut value = 0u32;
        let mut size = 4u32;
        // SAFETY: a UInt32 property read into a local of the size we pass.
        let status = unsafe {
            AudioObjectGetPropertyData(
                object,
                &address(selector, scope),
                0,
                null(),
                &mut size,
                std::ptr::addr_of_mut!(value).cast(),
            )
        };
        (status == 0 && size == 4).then_some(value)
    }

    fn size_of(object: ObjectId, selector: u32, scope: u32) -> u32 {
        let mut size = 0u32;
        // SAFETY: only asks for the size of a property.
        let status = unsafe {
            AudioObjectGetPropertyDataSize(object, &address(selector, scope), 0, null(), &mut size)
        };
        if status == 0 {
            size
        } else {
            0
        }
    }

    fn name(object: ObjectId) -> Option<String> {
        let mut string: *const c_void = null();
        let mut size = std::mem::size_of::<*const c_void>() as u32;
        // SAFETY: a CFString property; the caller owns the returned string and releases it.
        unsafe {
            let status = AudioObjectGetPropertyData(
                object,
                &address(NAME, GLOBAL),
                0,
                null(),
                &mut size,
                std::ptr::addr_of_mut!(string).cast(),
            );
            if status != 0 || string.is_null() {
                return None;
            }
            let mut buffer = [0 as c_char; 512];
            let ok = CFStringGetCString(string, buffer.as_mut_ptr(), 512, UTF8);
            CFRelease(string);
            (ok != 0).then(|| {
                std::ffi::CStr::from_ptr(buffer.as_ptr())
                    .to_string_lossy()
                    .into_owned()
            })
        }
    }

    fn from_uid(uid: &std::ffi::CStr) -> Option<ObjectId> {
        let mut device: ObjectId = 0;
        let mut size = 4u32;
        // SAFETY: the qualifier is a CFString that lives through the call.
        let status = unsafe {
            let string = CFStringCreateWithCString(null(), uid.as_ptr(), UTF8);
            if string.is_null() {
                return None;
            }
            let status = AudioObjectGetPropertyData(
                SYSTEM,
                &address(FROM_UID, GLOBAL),
                std::mem::size_of::<*const c_void>() as u32,
                std::ptr::addr_of!(string).cast(),
                &mut size,
                std::ptr::addr_of_mut!(device).cast(),
            );
            CFRelease(string);
            status
        };
        (status == 0 && device != 0).then_some(device)
    }

    fn devices() -> Vec<ObjectId> {
        let mut size = size_of(SYSTEM, DEVICES, GLOBAL);
        let mut ids = vec![0 as ObjectId; size as usize / 4];
        if ids.is_empty() {
            return ids;
        }
        // SAFETY: the buffer holds `size` bytes; Core Audio returns how many it used.
        let status = unsafe {
            AudioObjectGetPropertyData(
                SYSTEM,
                &address(DEVICES, GLOBAL),
                0,
                null(),
                &mut size,
                ids.as_mut_ptr().cast(),
            )
        };
        ids.truncate(if status == 0 { size as usize / 4 } else { 0 });
        ids
    }

    fn has_streams(device: ObjectId, input: bool) -> bool {
        size_of(device, STREAMS, if input { INPUT } else { OUTPUT }) > 0
    }

    pub fn names(input: bool) -> Vec<String> {
        devices()
            .into_iter()
            .filter(|&id| has_streams(id, input))
            .filter_map(name)
            .collect()
    }

    /// Every device's name and whether it has streams in this direction, in Core Audio's order.
    pub fn directions(input: bool) -> Vec<(Option<String>, bool)> {
        devices()
            .into_iter()
            .map(|id| (name(id), has_streams(id, input)))
            .collect()
    }

    fn default_selector(input: bool) -> u32 {
        if input {
            DEFAULT_INPUT
        } else {
            DEFAULT_OUTPUT
        }
    }

    pub fn default_name(input: bool) -> Option<String> {
        read_u32(SYSTEM, default_selector(input), GLOBAL)
            .filter(|&id| id != 0)
            .and_then(name)
    }

    fn set_default(input: bool, device: ObjectId) -> bool {
        // SAFETY: a device ID property of the system object, set from a local.
        unsafe {
            AudioObjectSetPropertyData(
                SYSTEM,
                &address(default_selector(input), GLOBAL),
                0,
                null_mut(),
                4,
                std::ptr::addr_of!(device).cast(),
            ) == 0
        }
    }

    fn own_uid(device: Own) -> &'static std::ffi::CStr {
        match device {
            Own::Microphone => c"HushAIMicrophone_UID",
            Own::Speaker => c"HushAISpeaker_UID",
        }
    }

    thread_local! {
        /// The device IDs found last. Core Audio gives new ones when it restarts.
        static IDS: Cell<[ObjectId; 2]> = const { Cell::new([0; 2]) };
    }

    pub fn in_use(device: Own) -> Option<bool> {
        let index = device as usize;
        let mut ids = IDS.get();
        for _ in 0..2 {
            if ids[index] == 0 {
                ids[index] = from_uid(own_uid(device)).unwrap_or(0);
                IDS.set(ids);
                if ids[index] == 0 {
                    break;
                }
            }
            match read_u32(ids[index], RUNNING_SOMEWHERE, GLOBAL) {
                Some(running) => return Some(running != 0),
                None => ids[index] = 0,
            }
        }
        // The plug-in is installed but shows no device: it hides them until it sees Hush.
        // Then nobody can be using one.
        hush_core::virtual_mic::VirtualMic::open_observer()
            .is_ok()
            .then_some(false)
    }

    /// Hush quits: apps that follow the system's devices go back to real ones, so a call
    /// without Hush still works. Returns which defaults were Hush's (microphone, speaker).
    pub fn release_defaults(microphone: Option<&str>, speaker: Option<&str>) -> (bool, bool) {
        let release = |input: bool, wanted: Option<&str>| {
            if !default_name(input).is_some_and(|n| n.starts_with("Hush AI")) {
                return false;
            }
            let real: Vec<(ObjectId, String)> = devices()
                .into_iter()
                .filter(|&id| has_streams(id, input))
                .filter_map(|id| Some((id, name(id)?)))
                .filter(|(_, n)| !super::is_virtual(n))
                .collect();
            let target = wanted
                .and_then(|w| real.iter().find(|(_, n)| n == w))
                .or_else(|| {
                    real.iter()
                        .find(|(_, n)| n.contains("MacBook") || n.contains("Built-in"))
                })
                .or_else(|| real.first());
            target.is_some_and(|&(id, _)| set_default(input, id))
        };
        (release(true, microphone), release(false, speaker))
    }

    /// Hush is back: make its devices the system's again, where they were before it quit.
    /// Returns what is still to do, because the plug-in needs a moment to show its devices.
    pub fn adopt_defaults(microphone: bool, speaker: bool) -> (bool, bool) {
        let adopt = |wanted: bool, input: bool, device: Own| {
            wanted
                && !from_uid(own_uid(device)).is_some_and(|id| {
                    read_u32(SYSTEM, default_selector(input), GLOBAL) == Some(id)
                        || set_default(input, id)
                })
        };
        (
            adopt(microphone, true, Own::Microphone),
            adopt(speaker, false, Own::Speaker),
        )
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::Own;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::time::{Duration, Instant};
    use windows::core::{Interface, GUID};
    use windows::Win32::Media::Audio::{
        eCapture, eConsole, eRender, AudioSessionStateActive, IAudioSessionControl2,
        IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
        DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
        STGM_READ,
    };
    use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;

    /// PKEY_Device_FriendlyName: "<endpoint> (<interface>)".
    const FULL_NAME: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };
    /// Endpoint names and the Hush endpoints are looked up again this often: Hush renames
    /// cables, and people install them while it runs.
    const LOOKUP: Duration = Duration::from_secs(20);

    struct Watched {
        manager: Option<IAudioSessionManager2>,
        looked: Instant,
    }

    /// The COM objects of one thread.
    struct System {
        enumerator: IMMDeviceEnumerator,
        /// Friendly names by endpoint ID. Reading one opens the endpoint's property store.
        names: HashMap<String, String>,
        named: Instant,
        watched: [Option<Watched>; 2],
    }

    thread_local! {
        static SYSTEM: RefCell<Option<System>> = const { RefCell::new(None) };
    }

    fn with<T>(ask: impl FnOnce(&mut System) -> windows::core::Result<T>) -> Option<T> {
        SYSTEM.with_borrow_mut(|slot| {
            if slot.is_none() {
                // SAFETY: standard COM start-up. A thread that already chose another apartment
                // keeps it, and the enumerator works in either.
                let enumerator = unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                };
                *slot = Some(System {
                    enumerator: enumerator.ok()?,
                    names: HashMap::new(),
                    named: Instant::now(),
                    watched: [None, None],
                });
            }
            ask(slot.as_mut()?).ok()
        })
    }

    fn id(device: &IMMDevice) -> windows::core::Result<String> {
        // SAFETY: GetId returns a CoTaskMem string that is freed after copying.
        unsafe {
            let raw = device.GetId()?;
            let id = raw.to_string().unwrap_or_default();
            CoTaskMemFree(Some(raw.0 as _));
            Ok(id)
        }
    }

    impl System {
        fn name(&mut self, device: &IMMDevice) -> windows::core::Result<String> {
            if self.named.elapsed() > LOOKUP {
                self.names.clear();
                self.named = Instant::now();
            }
            let id = id(device)?;
            if let Some(name) = self.names.get(&id) {
                return Ok(name.clone());
            }
            // SAFETY: a read-only property store of a live endpoint.
            let name = unsafe {
                device
                    .OpenPropertyStore(STGM_READ)?
                    .GetValue(&FULL_NAME)?
                    .to_string()
            };
            self.names.insert(id, name.clone());
            Ok(name)
        }

        fn devices(&mut self, input: bool) -> windows::core::Result<Vec<(String, IMMDevice)>> {
            let flow = if input { eCapture } else { eRender };
            let mut found = Vec::new();
            // SAFETY: plain COM calls on live interfaces.
            unsafe {
                let list = self
                    .enumerator
                    .EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
                for index in 0..list.GetCount()? {
                    let device = list.Item(index)?;
                    if let Ok(name) = self.name(&device) {
                        found.push((name, device));
                    }
                }
            }
            Ok(found)
        }

        fn in_use(&mut self, own: Own) -> windows::core::Result<Option<bool>> {
            let index = own as usize;
            if self.watched[index]
                .as_ref()
                .is_none_or(|w| w.looked.elapsed() > LOOKUP)
            {
                let prefix = match own {
                    Own::Microphone => "Hush AI Microphone (",
                    Own::Speaker => "Hush AI Speaker (",
                };
                let device = self
                    .devices(own == Own::Microphone)?
                    .into_iter()
                    .find(|(name, _)| name.starts_with(prefix));
                let manager = match device {
                    // SAFETY: activates the session manager of a live endpoint.
                    Some((_, device)) => Some(unsafe { device.Activate(CLSCTX_ALL, None)? }),
                    None => None,
                };
                self.watched[index] = Some(Watched {
                    manager,
                    looked: Instant::now(),
                });
            }
            let Some(manager) = self.watched[index].as_ref().and_then(|w| w.manager.clone()) else {
                return Ok(None);
            };
            active(&manager).map(Some).inspect_err(|_| {
                // The endpoint went away: look for it again next time.
                self.watched[index] = None;
            })
        }
    }

    /// Whether another process has a running stream. Hush's own loopback stream on Hush AI
    /// Speaker, and its level meter, do not count.
    fn active(manager: &IAudioSessionManager2) -> windows::core::Result<bool> {
        let me = std::process::id();
        // SAFETY: plain COM calls on live interfaces.
        unsafe {
            let sessions = manager.GetSessionEnumerator()?;
            for index in 0..sessions.GetCount()? {
                let session = sessions.GetSession(index)?;
                if session.GetState()? != AudioSessionStateActive {
                    continue;
                }
                let session: IAudioSessionControl2 = session.cast()?;
                if session.GetProcessId().unwrap_or(0) != me {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub fn in_use(device: Own) -> Option<bool> {
        with(|system| system.in_use(device)).flatten()
    }

    pub fn names(input: bool) -> Vec<String> {
        with(|system| system.devices(input))
            .unwrap_or_default()
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    }

    pub fn default_name(input: bool) -> Option<String> {
        let flow = if input { eCapture } else { eRender };
        with(|system| {
            // SAFETY: a plain COM call on a live interface.
            let device = unsafe { system.enumerator.GetDefaultAudioEndpoint(flow, eConsole)? };
            system.name(&device)
        })
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod platform {
    use super::Own;
    use cpal::traits::{DeviceTrait, HostTrait};

    pub fn in_use(_: Own) -> Option<bool> {
        None
    }

    pub fn names(input: bool) -> Vec<String> {
        let host = cpal::default_host();
        let name = |d: cpal::Device| d.name().ok();
        if input {
            host.input_devices()
                .map(|devices| devices.filter_map(name).collect())
        } else {
            host.output_devices()
                .map(|devices| devices.filter_map(name).collect())
        }
        .unwrap_or_default()
    }

    pub fn default_name(input: bool) -> Option<String> {
        let host = cpal::default_host();
        if input {
            host.default_input_device()
        } else {
            host.default_output_device()
        }
        .and_then(|d| d.name().ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn hush_never_records_itself() {
        let mac = list(&["Hush AI Microphone", "AirPods", "MacBook Pro Microphone"]);
        assert_eq!(
            pick_real(Some("Hush AI Microphone"), &mac),
            Follow::Named("MacBook Pro Microphone".into())
        );
        let windows = list(&[
            "Stereo Mix (Realtek(R) Audio)",
            "Hush AI Microphone (Hush)",
            "Microphone (USB Audio)",
        ]);
        assert_eq!(
            pick_real(
                Some("Hush AI Microphone (VB-Audio Virtual Cable)"),
                &windows
            ),
            Follow::Named("Microphone (USB Audio)".into())
        );
        // A real default is opened as the default, so Hush follows it when it changes.
        assert_eq!(pick_real(Some("AirPods"), &mac), Follow::Default);
        assert_eq!(pick_real(None, &mac), Follow::Default);
        assert_eq!(
            pick_real(Some("Hush AI Microphone"), &list(&["Hush AI Microphone"])),
            Follow::Nothing
        );
    }

    #[test]
    fn virtual_devices_are_known_by_name() {
        for name in [
            "Hush AI Speaker",
            "Hush AI Microphone Feed (Hush)",
            "CABLE Output (VB-Audio Virtual Cable)",
            "CABLE-A Input (VB-Audio Cable A)",
            "Hi-Fi Cable Input (VB-Audio Hi-Fi Cable)",
        ] {
            assert!(is_virtual(name), "{name}");
        }
        for name in [
            "USB cable headset",
            "MacBook Pro Speakers",
            "Hushed (Realtek)",
        ] {
            assert!(!is_virtual(name), "{name}");
        }
    }

    /// Asking must be cheap: Hush asks several times a second, all day.
    #[test]
    fn questions_are_cheap() {
        for own in [Own::Microphone, Own::Speaker] {
            let first = in_use(own);
            let started = std::time::Instant::now();
            for _ in 0..50 {
                in_use(own);
            }
            println!(
                "{own:?}: {first:?}, {:?} per question",
                started.elapsed() / 50
            );
        }
        let started = std::time::Instant::now();
        println!("inputs {:?}, default {:?}", names(true), default_name(true));
        println!(
            "outputs {:?}, default {:?}",
            names(false),
            default_name(false)
        );
        println!("first listing {:?}", started.elapsed());
        let started = std::time::Instant::now();
        names(false);
        println!("next listing {:?}", started.elapsed());
    }
}
