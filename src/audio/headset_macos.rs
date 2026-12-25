//! AirPods mode (Handy's `airpods_mode`): finds a Bluetooth headset's output
//! device on macOS. Playing output moves a headset to this Mac; recording
//! from its mic alone does not, so with an iPhone playing through the same
//! AirPods the recording comes back silent.
//!
//! Ported from handy-recorder 0.1.2 (`backend/headset_macos.rs`), keyed by
//! device name because that is what the settings store.

use std::ffi::c_void;
use std::ptr::{null, NonNull};

use objc2_core_audio::{
    kAudioDevicePropertyDeviceNameCFString, kAudioDevicePropertyDeviceUID, kAudioDevicePropertyRelatedDevices,
    kAudioDevicePropertyStreams, kAudioDevicePropertyTransportType, kAudioDeviceTransportTypeBluetooth,
    kAudioDeviceTransportTypeBluetoothLE, kAudioHardwarePropertyDevices, kAudioObjectPropertyElementMain,
    kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput, kAudioObjectPropertyScopeOutput,
    kAudioDevicePropertyMute, kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectSystemObject,
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID, AudioObjectPropertyAddress,
    AudioObjectPropertyScope, AudioObjectPropertySelector, AudioObjectSetPropertyData,
};
use objc2_core_foundation::{CFRetained, CFString};

/// Names of the devices that record (`input`) or play. cpal opens every
/// device to tell, which hangs when one virtual audio driver is stuck.
pub fn device_names(input: bool) -> Vec<String> {
    let scope = if input { kAudioObjectPropertyScopeInput } else { kAudioObjectPropertyScopeOutput };
    devices()
        .into_iter()
        .filter(|&d| !ids(d, kAudioDevicePropertyStreams, scope).is_empty())
        .filter_map(|d| string(d, kAudioDevicePropertyDeviceNameCFString))
        .collect()
}

/// The name of the output device belonging to the Bluetooth headset whose
/// microphone is named `input_name`. None when that microphone is not
/// Bluetooth or has no output device.
pub fn bluetooth_output_name(input_name: &str) -> Option<String> {
    let devices = devices();
    let input = devices.iter().copied().find(|&d| {
        string(d, kAudioDevicePropertyDeviceNameCFString).as_deref() == Some(input_name)
            && !ids(d, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput).is_empty()
    })?;
    if !is_bluetooth(input) {
        return None;
    }
    let has_output = |d: AudioObjectID| {
        d != input && is_bluetooth(d) && !ids(d, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput).is_empty()
    };
    let name = |d| string(d, kAudioDevicePropertyDeviceNameCFString);
    // The documented link.
    let related = ids(input, kAudioDevicePropertyRelatedDevices, kAudioObjectPropertyScopeGlobal);
    if let Some(n) = related.iter().copied().find(|&d| has_output(d)).and_then(name) {
        return Some(n);
    }
    // Fallback: both UIDs are the Bluetooth address plus ":input"/":output".
    let uid = string(input, kAudioDevicePropertyDeviceUID)?;
    let (address, _) = uid.rsplit_once(':')?;
    devices
        .iter()
        .copied()
        .filter(|&d| has_output(d))
        .find(|&d| {
            string(d, kAudioDevicePropertyDeviceUID).is_some_and(|u| u.rsplit_once(':').is_some_and(|(a, _)| a == address))
        })
        .and_then(name)
}

/// The device that plays by default.
pub fn default_output() -> Option<AudioObjectID> {
    scalar(kAudioObjectSystemObject as AudioObjectID, kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyScopeGlobal).filter(|&d| d != 0)
}

/// Whether `device` is muted; None when it has no such switch, as some
/// HDMI screens and virtual devices.
pub fn muted(device: AudioObjectID) -> Option<bool> {
    scalar(device, kAudioDevicePropertyMute, kAudioObjectPropertyScopeOutput).map(|m| m != 0)
}

pub fn set_muted(device: AudioObjectID, mute: bool) -> bool {
    let address = address(kAudioDevicePropertyMute, kAudioObjectPropertyScopeOutput);
    let value = u32::from(mute);
    // SAFETY: `value` is the u32 this property holds, and outlives the call.
    unsafe { AudioObjectSetPropertyData(device, NonNull::from(&address), 0, null(), size_of::<u32>() as u32, NonNull::from(&value).cast()) == 0 }
}

fn is_bluetooth(device: AudioObjectID) -> bool {
    scalar(device, kAudioDevicePropertyTransportType, kAudioObjectPropertyScopeGlobal)
        .is_some_and(|t| t == kAudioDeviceTransportTypeBluetooth || t == kAudioDeviceTransportTypeBluetoothLE)
}

fn address(selector: AudioObjectPropertySelector, scope: AudioObjectPropertyScope) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress { mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain }
}

fn devices() -> Vec<AudioObjectID> {
    ids(kAudioObjectSystemObject as AudioObjectID, kAudioHardwarePropertyDevices, kAudioObjectPropertyScopeGlobal)
}

/// A property holding an array of object IDs.
fn ids(object: AudioObjectID, selector: AudioObjectPropertySelector, scope: AudioObjectPropertyScope) -> Vec<AudioObjectID> {
    let address = address(selector, scope);
    let mut size = 0u32;
    // SAFETY: the address and size outlive the call.
    let status = unsafe { AudioObjectGetPropertyDataSize(object, NonNull::from(&address), 0, null(), NonNull::from(&mut size)) };
    if status != 0 || size == 0 {
        return Vec::new();
    }
    let mut out = vec![0 as AudioObjectID; size as usize / size_of::<AudioObjectID>()];
    let mut size = (out.len() * size_of::<AudioObjectID>()) as u32;
    // SAFETY: `out` has room for `size` bytes; CoreAudio writes at most that
    // many and updates `size`.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::new(out.as_mut_ptr()).unwrap().cast::<c_void>(),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    out.truncate(size as usize / size_of::<AudioObjectID>());
    out
}

fn scalar(object: AudioObjectID, selector: AudioObjectPropertySelector, scope: AudioObjectPropertyScope) -> Option<u32> {
    let address = address(selector, scope);
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: `value` has room for the `size` bytes CoreAudio may write.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    };
    (status == 0 && size == size_of::<u32>() as u32).then_some(value)
}

/// A CFString property, such as the device name or UID.
fn string(device: AudioObjectID, selector: AudioObjectPropertySelector) -> Option<String> {
    let address = address(selector, kAudioObjectPropertyScopeGlobal);
    let mut s: *mut CFString = std::ptr::null_mut();
    let mut size = size_of::<*mut CFString>() as u32;
    // SAFETY: the property is a CFString pointer returned under the create
    // rule (+1), which `CFRetained::from_raw` takes over.
    let status = unsafe {
        AudioObjectGetPropertyData(device, NonNull::from(&address), 0, null(), NonNull::from(&mut size), NonNull::from(&mut s).cast())
    };
    if status != 0 {
        return None;
    }
    let s = NonNull::new(s)?;
    // SAFETY: see above; the pointer is non-null and owned.
    Some(unsafe { CFRetained::from_raw(s) }.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "mutes the speakers for a moment"]
    fn mutes_and_unmutes() {
        let d = super::default_output().expect("an output device");
        let was = super::muted(d).expect("a mute switch");
        let t = std::time::Instant::now();
        assert!(super::set_muted(d, !was));
        eprintln!("set in {:?}", t.elapsed());
        let now = super::muted(d);
        assert!(super::set_muted(d, was));
        assert_eq!((now, super::muted(d)), (Some(!was), Some(was)));
    }

    #[test]
    fn non_bluetooth_and_unknown_inputs_have_no_headset() {
        assert_eq!(super::bluetooth_output_name("no such microphone"), None);
        for name in crate::audio::input_devices() {
            // Built-in and USB mics are not Bluetooth; a paired headset may be.
            let out = super::bluetooth_output_name(&name);
            eprintln!("{name:?} -> {out:?}");
            if name.contains("MacBook") {
                assert_eq!(out, None);
            }
        }
    }
}
