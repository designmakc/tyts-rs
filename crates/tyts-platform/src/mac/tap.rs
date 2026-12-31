//! What the computer plays, as an input device of our own.
//!
//! Not `cpal`'s way, which is to open the output device as an input: a headset that is one device
//! for both would give its microphone.
//!
//! The tap and the device are private to this process, so the system lets go of them when it ends,
//! however it ends.

use std::ffi::CStr;
use std::ptr::NonNull;
use std::thread;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{DeviceId, ErrorKind, HostId, SupportedStreamConfig};
use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2_core_audio::{
    AudioHardwareCreateAggregateDevice, AudioHardwareCreateProcessTap,
    AudioHardwareDestroyAggregateDevice, AudioHardwareDestroyProcessTap, AudioObjectID,
    CATapDescription, CATapMuteBehavior, kAudioAggregateDeviceIsPrivateKey,
    kAudioAggregateDeviceNameKey, kAudioAggregateDeviceTapAutoStartKey,
    kAudioAggregateDeviceTapListKey, kAudioAggregateDeviceUIDKey, kAudioSubTapDriftCompensationKey,
    kAudioSubTapUIDKey,
};
use objc2_core_foundation::CFDictionary;
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSUUID};

/// The device, how it speaks, and what is to be kept while it is listened to. The person is asked
/// for the permission when the device is first listened to; without it there are only zeros.
pub fn computer() -> Result<(cpal::Device, SupportedStreamConfig, Computer), ErrorKind> {
    autoreleasepool(|_| {
        let tap = Tap::new()?;
        let device = Aggregate::new(Some(&tap.uid))?;
        let (found, config) = device.found()?;
        let kept = Computer {
            _device: device,
            _tap: tap,
        };
        Ok((found, config, kept))
    })
}

/// Fields are dropped in their order: the device before the tap that is in it.
pub struct Computer {
    _device: Aggregate,
    _tap: Tap,
}

/// Takes what all programs play, and they are heard as before.
struct Tap {
    id: AudioObjectID,
    uid: Retained<NSString>,
}

impl Tap {
    fn new() -> Result<Tap, ErrorKind> {
        let mut id = 0;
        // SAFETY: the description is ours, its list of processes is empty, and `id` outlives the
        // call.
        let (status, uid) = unsafe {
            let all = CATapDescription::initStereoGlobalTapButExcludeProcesses(
                CATapDescription::alloc(),
                &NSArray::new(),
            );
            all.setName(&NSString::from_str("Tyts"));
            all.setPrivate(true);
            all.setMuteBehavior(CATapMuteBehavior::Unmuted);
            let status = AudioHardwareCreateProcessTap(Some(&all), &raw mut id);
            (status, all.UUID().UUIDString())
        };
        done(status)?;
        Ok(Tap { id, uid })
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        // SAFETY: it is ours, and destroyed once. A failure leaves it to the end of the process.
        let _ = unsafe { AudioHardwareDestroyProcessTap(self.id) };
    }
}

/// A device that is only its tap.
struct Aggregate {
    id: AudioObjectID,
    uid: String,
}

impl Aggregate {
    fn new(tap: Option<&NSString>) -> Result<Aggregate, ErrorKind> {
        let uid = format!("com.tyts.rs.computer.{}", NSUUID::new().UUIDString());
        let (yes, text) = (NSNumber::new_bool(true), NSString::from_str(&uid));
        let taps: Vec<_> = tap
            .iter()
            .map(|tap| {
                described(&[
                    (kAudioSubTapUIDKey, tap),
                    (kAudioSubTapDriftCompensationKey, &yes),
                ])
            })
            .collect();
        let taps = NSArray::from_retained_slice(&taps);
        let description = described(&[
            (kAudioAggregateDeviceNameKey, &NSString::from_str("Tyts")),
            (kAudioAggregateDeviceUIDKey, &text),
            (kAudioAggregateDeviceIsPrivateKey, &yes),
            // Without it `cpal` had only silence.
            (kAudioAggregateDeviceTapAutoStartKey, &yes),
            (kAudioAggregateDeviceTapListKey, &taps),
        ]);
        let mut id = 0;
        // SAFETY: an NSDictionary is a CFDictionary; it has what the function's keys are to have,
        // and `id` outlives the call.
        let status = unsafe {
            let description = &*Retained::as_ptr(&description).cast::<CFDictionary>();
            AudioHardwareCreateAggregateDevice(description, NonNull::from(&mut id))
        };
        done(status)?;
        Ok(Aggregate { id, uid })
    }

    fn device(&self) -> Option<cpal::Device> {
        cpal::default_host().device_by_id(&DeviceId::new(HostId::CoreAudio, &self.uid))
    }

    /// The device may take a moment to appear with its tap in it.
    fn found(&self) -> Result<(cpal::Device, SupportedStreamConfig), ErrorKind> {
        let mut why = ErrorKind::DeviceNotAvailable;
        for _ in 0..20 {
            if let Some(device) = self.device() {
                match device.default_input_config() {
                    Ok(config) => return Ok((device, config)),
                    Err(e) => why = e.kind(),
                }
            }
            thread::sleep(Duration::from_millis(50));
        }
        Err(why)
    }
}

impl Drop for Aggregate {
    fn drop(&mut self) {
        // SAFETY: as with the tap.
        let _ = unsafe { AudioHardwareDestroyAggregateDevice(self.id) };
    }
}

fn described(what: &[(&CStr, &AnyObject)]) -> Retained<NSDictionary<NSString, AnyObject>> {
    let keys: Vec<_> = what
        .iter()
        .map(|(key, _)| NSString::from_str(&key.to_string_lossy()))
        .collect();
    let keys: Vec<_> = keys.iter().map(|key| &**key).collect();
    let values: Vec<_> = what.iter().map(|&(_, value)| value).collect();
    NSDictionary::from_slices(&keys, &values)
}

fn done(status: i32) -> Result<(), ErrorKind> {
    if status == 0 {
        Ok(())
    } else {
        Err(ErrorKind::BackendError)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without a tap: that one would ask the person.
    #[test]
    fn a_device_of_ours_is_there_until_it_is_dropped() {
        let device = Aggregate::new(None).unwrap();
        let there = |uid: &str| {
            let id = DeviceId::new(HostId::CoreAudio, uid);
            (0..40).any(|_| {
                thread::sleep(Duration::from_millis(25));
                cpal::default_host().device_by_id(&id).is_some()
            })
        };
        assert!(there(&device.uid));
        let uid = device.uid.clone();
        drop(device);
        thread::sleep(Duration::from_millis(200));
        let id = DeviceId::new(HostId::CoreAudio, &uid);
        assert!(cpal::default_host().device_by_id(&id).is_none());
    }
}
