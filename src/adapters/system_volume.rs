//! The OS output volume *is* spotui's volume: `+`/`-` set it, and changes made
//! anywhere else (volume keys, menu bar) are polled back into the app. macOS
//! only, via CoreAudio. Elsewhere `start` returns None and the player falls
//! back to librespot's software mixer.

use std::time::Duration;

use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::watch;

use crate::app::Action;

const POLL: Duration = Duration::from_millis(250);

pub struct SystemVolume {
    target: watch::Sender<u8>,
}

impl SystemVolume {
    /// Read the current OS volume, report it, and keep it in sync. Writes and
    /// polls run on one task, so a poll never races a write.
    pub fn start(actions: UnboundedSender<Action>) -> Option<Self> {
        let mut last = os::read()?;
        let _ = actions.send(Action::VolumeSynced(last));
        let (target, mut rx) = watch::channel(last);

        tokio::spawn(async move {
            let mut tick = tokio::time::interval(POLL);
            loop {
                tokio::select! {
                    changed = rx.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let v = *rx.borrow_and_update();
                        os::write(v);
                        last = v;
                    }
                    _ = tick.tick() => {
                        // A newer write is queued; this reading is already stale.
                        if rx.has_changed().unwrap_or(false) {
                            continue;
                        }
                        if let Some(v) = os::read().filter(|&v| v != last) {
                            last = v;
                            if actions.send(Action::VolumeSynced(v)).is_err() {
                                break;
                            }
                        }
                    }
                }
            }
        });
        Some(Self { target })
    }

    pub fn set(&self, volume: u8) {
        let _ = self.target.send(volume);
    }
}

#[cfg(target_os = "macos")]
mod os {
    use std::ffi::c_void;

    #[repr(C)]
    struct Address {
        selector: u32,
        scope: u32,
        element: u32,
    }

    #[link(name = "CoreAudio", kind = "framework")]
    extern "C" {
        fn AudioObjectGetPropertyData(
            id: u32,
            addr: *const Address,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: *mut u32,
            data: *mut c_void,
        ) -> i32;
        fn AudioObjectSetPropertyData(
            id: u32,
            addr: *const Address,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: u32,
            data: *const c_void,
        ) -> i32;
    }

    const fn code(s: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*s)
    }

    const SYSTEM_OBJECT: u32 = 1;
    const DEFAULT_OUTPUT: Address = Address { selector: code(b"dOut"), scope: code(b"glob"), element: 0 };
    /// The "virtual main" volume is what the menu bar and volume keys move,
    /// including on devices that only expose per-channel volume.
    const MAIN_VOLUME: Address = Address { selector: code(b"vmvc"), scope: code(b"outp"), element: 0 };
    const MUTE: Address = Address { selector: code(b"mute"), scope: code(b"outp"), element: 0 };

    fn get<T: Default>(id: u32, addr: &Address) -> Option<T> {
        let mut out = T::default();
        let mut size = std::mem::size_of::<T>() as u32;
        // SAFETY: `out` is a live, writable T and `size` is exactly its size.
        let status = unsafe {
            AudioObjectGetPropertyData(id, addr, 0, std::ptr::null(), &mut size, (&mut out as *mut T).cast())
        };
        (status == 0).then_some(out)
    }

    fn set<T>(id: u32, addr: &Address, value: T) {
        // SAFETY: `value` lives across the call and `size` is exactly its size.
        unsafe {
            AudioObjectSetPropertyData(
                id,
                addr,
                0,
                std::ptr::null(),
                std::mem::size_of::<T>() as u32,
                (&value as *const T).cast(),
            );
        }
    }

    /// Queried on every call: the default device changes when headphones or
    /// a speaker are connected.
    fn output_device() -> Option<u32> {
        get::<u32>(SYSTEM_OBJECT, &DEFAULT_OUTPUT).filter(|&id| id != 0)
    }

    /// 0..=100, or 0 while muted. None if the device has no volume control.
    pub fn read() -> Option<u8> {
        let dev = output_device()?;
        if get::<u32>(dev, &MUTE) == Some(1) {
            return Some(0);
        }
        let v: f32 = get(dev, &MAIN_VOLUME)?;
        Some((v.clamp(0.0, 1.0) * 100.0).round() as u8)
    }

    pub fn write(volume: u8) {
        let Some(dev) = output_device() else { return };
        set(dev, &MAIN_VOLUME, f32::from(volume.min(100)) / 100.0);
        if volume > 0 {
            set(dev, &MUTE, 0u32);
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod os {
    pub fn read() -> Option<u8> {
        None
    }
    pub fn write(_volume: u8) {}
}
