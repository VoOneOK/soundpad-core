use cpal::{
    Device, DeviceId, Devices, Host, SampleFormat, StreamConfig, SupportedOutputConfigs,
    traits::{DeviceTrait, HostTrait},
};
use std::{
    io::{self, Write},
    iter,
};

pub fn input_device(host: &Host) -> (Device, StreamConfig) {
    let raw_devices = host.input_devices().expect("Failed to get input devices");

    let device = select_device(raw_devices, host, "microphones");

    let device_desc = device.description().unwrap();
    println!("Selected microphone: {}", device_desc.name());

    let mut supported_configs_range = device
        .supported_input_configs()
        .expect("Failed to get input configs");

    let config: StreamConfig = supported_configs_range
        .next()
        .expect("no supported input config?!")
        .with_max_sample_rate()
        .into();

    (device, config)
}

pub fn output_device(host: &Host, input_rate: u32) -> (Device, StreamConfig) {
    let raw_devices = host.output_devices().expect("Failed to get input devices");

    let device = select_device(raw_devices, host, "outputs");

    let device_desc = device.description().unwrap();
    println!("Selected output: {}", device_desc.name());

    let supported_configs_range = device
        .supported_output_configs()
        .expect("Failed to get output configs");

    let config = find_best_config(supported_configs_range, input_rate)
        .expect("No output stream config found. Can't continue");

    (device, config)
}

pub fn cable_device(host: &Host, input_rate: u32) -> (Device, StreamConfig) {
    let device = host
        .output_devices()
        .expect("Failed to get output devices")
        .find(|candidate| {
            let candidate_name = candidate.to_string().to_uppercase();
            candidate_name.contains("VB") || candidate_name.contains("CABLE")
        })
        .expect("Failed to find VB CABLE. You probably don't have it installed");

    let device_desc = device.description().unwrap();
    println!("Selected cable: {}", device_desc.name());

    let supported_configs_range = device
        .supported_output_configs()
        .expect("Failed to get cable configs");

    let config = find_best_config(supported_configs_range, input_rate)
        .expect("No cable stream config found. Can't continue");

    (device, config)
}

fn select_device(
    raw_devices: iter::Filter<Devices, fn(&Device) -> bool>,
    host: &Host,
    devices_type: &str,
) -> Device {
    let mut devices: Vec<DeviceId> = Vec::new();

    println!("Available {}:", devices_type);

    for candidate in raw_devices {
        let candidate_id = candidate.id().expect("Failed to get device's id");
        let candidate_desc = candidate
            .description()
            .expect("Failed to get device's description");
        let candidate_name = candidate_desc.name();

        if candidate_name.contains("VB") || candidate_name.contains("CABLE") {
            continue;
        }

        devices.push(candidate_id);
        println!("{}. {}", devices.len(), candidate_name);
    }

    let device = select_option(devices.len());
    let device = &devices[device].clone();

    return host
        .device_by_id(device)
        .expect("Device probably got disconnected");
}

fn select_option(max_option: usize) -> usize {
    println!("\nSelect one (1-{})", max_option);

    loop {
        print!("> ");
        io::stdout().flush().unwrap();

        let mut selected_device = String::new();

        match io::stdin().read_line(&mut selected_device) {
            Ok(_) => {
                let selected_device = match selected_device.trim().parse::<usize>() {
                    Ok(num) if num >= 1 && num <= max_option => num - 1,
                    _ => {
                        eprintln!("Input a valid number");
                        continue;
                    }
                };
                return selected_device;
            }
            Err(e) => {
                eprintln!("Input error: {}. Try again", e);
                continue;
            }
        }
    }
}

fn find_best_config(
    configs_range: SupportedOutputConfigs,
    target_rate: u32,
) -> Option<StreamConfig> {
    let mut best_config: Option<StreamConfig> = None;
    let mut best_diff = u32::MAX;

    for config in configs_range.into_iter() {
        // f32 only for now
        if config.sample_format() == SampleFormat::F32 {
            if config.contains_rate(target_rate) {
                best_config = Some(config.try_with_sample_rate(target_rate).unwrap().into());
                break;
            } else {
                let diff = (target_rate).abs_diff(config.max_sample_rate());

                if diff < best_diff {
                    best_diff = diff;
                    best_config = Some(config.with_max_sample_rate().into());
                }
            }
        }
    }

    best_config
}
