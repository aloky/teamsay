//! Device enumeration and selection.

use cpal::traits::{DeviceTrait, HostTrait};

use crate::AudioError;

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub name: String,
    pub is_default: bool,
    /// Native format, e.g. "48000 Hz, 2 ch, F32".
    pub format: String,
}

pub fn list_inputs() -> Vec<DeviceInfo> {
    let host = cpal::default_host();
    let default = host.default_input_device().map(|d| d.to_string());
    host.input_devices()
        .map(|it| {
            it.map(|d| DeviceInfo {
                is_default: Some(d.to_string()) == default,
                format: d.default_input_config().map_or_else(
                    |e| format!("unavailable: {e}"),
                    |c| {
                        format!(
                            "{} Hz, {} ch, {}",
                            c.sample_rate(),
                            c.channels(),
                            c.sample_format()
                        )
                    },
                ),
                name: d.to_string(),
            })
            .collect()
        })
        .unwrap_or_default()
}

pub fn list_outputs() -> Vec<DeviceInfo> {
    let host = cpal::default_host();
    let default = host.default_output_device().map(|d| d.to_string());
    host.output_devices()
        .map(|it| {
            it.map(|d| DeviceInfo {
                is_default: Some(d.to_string()) == default,
                format: d.default_output_config().map_or_else(
                    |e| format!("unavailable: {e}"),
                    |c| {
                        format!(
                            "{} Hz, {} ch, {}",
                            c.sample_rate(),
                            c.channels(),
                            c.sample_format()
                        )
                    },
                ),
                name: d.to_string(),
            })
            .collect()
        })
        .unwrap_or_default()
}

/// The default input, or the first whose name contains `filter` (case-insensitive).
pub fn input(filter: Option<&str>) -> Result<cpal::Device, AudioError> {
    let host = cpal::default_host();
    match filter {
        None => host
            .default_input_device()
            .ok_or_else(|| AudioError::NoDevice("default input".into())),
        Some(f) => find(host.input_devices()?, f),
    }
}

/// The default output, or the first whose name contains `filter` (case-insensitive).
pub fn output(filter: Option<&str>) -> Result<cpal::Device, AudioError> {
    let host = cpal::default_host();
    match filter {
        None => host
            .default_output_device()
            .ok_or_else(|| AudioError::NoDevice("default output".into())),
        Some(f) => find(host.output_devices()?, f),
    }
}

fn find(
    mut devices: impl Iterator<Item = cpal::Device>,
    filter: &str,
) -> Result<cpal::Device, AudioError> {
    let needle = filter.to_lowercase();
    devices
        .find(|d| d.to_string().to_lowercase().contains(&needle))
        .ok_or_else(|| AudioError::NoDevice(filter.into()))
}
