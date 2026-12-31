//! What the computer plays: the output device, which WASAPI also lets listen to.

use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{ErrorKind, SupportedStreamConfig};

/// The device and how it speaks. Nothing more is to be kept while it is listened to.
pub fn computer() -> Result<(cpal::Device, SupportedStreamConfig, ()), ErrorKind> {
    let device = cpal::default_host().default_output_device();
    let device = device.ok_or(ErrorKind::DeviceNotAvailable)?;
    let config = device.default_output_config().map_err(|e| e.kind())?;
    Ok((device, config, ()))
}
