//! Mutes the default speakers while recording (audio.mute_while_recording).

#[cfg(windows)]
mod imp {
    use std::sync::Mutex;
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};

    /// Mute state before we muted, so we only unmute what we muted.
    static WAS: Mutex<Option<bool>> = Mutex::new(None);

    fn endpoint() -> windows::core::Result<IAudioEndpointVolume> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            e.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)
        }
    }

    pub fn mute() {
        if let Ok(v) = endpoint() {
            unsafe {
                let was = v.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                *WAS.lock().unwrap() = Some(was);
                let _ = v.SetMute(true, std::ptr::null());
            }
        }
    }

    pub fn restore() {
        if let Some(was) = WAS.lock().unwrap().take() {
            if let Ok(v) = endpoint() {
                unsafe {
                    let _ = v.SetMute(was, std::ptr::null());
                }
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn mute() {}
    pub fn restore() {}
}

pub use imp::{mute, restore};
