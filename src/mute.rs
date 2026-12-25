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

/// PipeWire (wpctl), then PulseAudio (pactl), then ALSA (amixer), as Handy
/// does.
#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use std::process::{Command, Stdio};
    use std::sync::Mutex;

    static WAS: Mutex<Option<bool>> = Mutex::new(None);

    fn out(program: &str, args: &[&str]) -> Option<String> {
        let o = Command::new(program).env("LC_ALL", "C").args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
        o.status.success().then(|| String::from_utf8_lossy(&o.stdout).to_lowercase())
    }

    fn get() -> Option<bool> {
        if let Some(s) = out("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"]) {
            return Some(s.contains("[muted]"));
        }
        if let Some(s) = out("pactl", &["get-sink-mute", "@DEFAULT_SINK@"]) {
            return Some(s.contains("yes"));
        }
        let s = out("amixer", &["get", "Master"])?;
        Some(s.contains("[off]"))
    }

    fn set(mute: bool) {
        let v = if mute { "1" } else { "0" };
        if out("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", v]).is_some() {
            return;
        }
        if out("pactl", &["set-sink-mute", "@DEFAULT_SINK@", v]).is_some() {
            return;
        }
        let _ = out("amixer", &["-q", "set", "Master", if mute { "mute" } else { "unmute" }]);
    }

    pub fn mute() {
        let Some(was) = get() else { return };
        *WAS.lock().unwrap() = Some(was);
        if !was {
            set(true);
        }
    }

    pub fn restore() {
        if let Some(false) = WAS.lock().unwrap().take() {
            set(false);
        }
    }
}

/// The device's own switch, and AppleScript's, which Handy uses and which
/// takes far longer, for a device without one.
#[cfg(target_os = "macos")]
mod imp {
    use std::process::{Command, Stdio};
    use std::sync::Mutex;

    use crate::audio::{default_output, muted, set_muted};

    /// What we muted, and only that: the device, or None through AppleScript.
    static OURS: Mutex<Option<Option<u32>>> = Mutex::new(None);

    fn script(line: &str) -> Option<String> {
        let o = Command::new("osascript").args(["-e", line]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
        o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    }

    pub fn mute() {
        let device = default_output();
        let done = match device.and_then(|d| Some((d, muted(d)?))) {
            Some((_, true)) => return,
            Some((d, false)) if set_muted(d, true) => Some(d),
            _ => {
                if script("output muted of (get volume settings)").as_deref() != Some("false") || script("set volume output muted true").is_none() {
                    return;
                }
                None
            }
        };
        *OURS.lock().unwrap() = Some(done);
    }

    pub fn restore() {
        match OURS.lock().unwrap().take() {
            Some(Some(d)) => {
                set_muted(d, false);
            }
            Some(None) => {
                script("set volume output muted false");
            }
            None => {}
        }
    }
}

pub use imp::{mute, restore};
