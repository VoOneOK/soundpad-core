use cpal::{traits::DeviceTrait as _, Device, Stream, StreamConfig};
use ringbuf::traits::{Consumer as _, Observer, Producer as _};
use std::sync::Arc;

use crate::ring_buffers::{RBConsumer, RBProducer};
use crate::volume::Volume;

pub fn input_stream(
    device: &Device,
    config: StreamConfig,
    mut producer: RBProducer<f32>,
) -> Stream {
    device
        .build_input_stream(
            config,
            move |data: &[f32], &_: &cpal::InputCallbackInfo| {
                for sample in data {
                    let _ = producer.try_push(*sample);
                }
            },
            move |err| print!("Input stream error {}", err),
            None,
        )
        .expect("Failed to build input stream")
}

#[derive(Debug)]
pub struct CableChannels {
    pub input: u32,
    pub clips: u32,
    pub cable: u32,
}

pub fn cable_stream(
    device: &Device,
    config: StreamConfig,
    channels: CableChannels,
    mic_consumer: RBConsumer<f32>,
    clips_consumer: RBConsumer<f32>,
    mic_volume: Arc<Volume>,
    sounds_volume: Arc<Volume>,
) -> Stream {
    device
        .build_output_stream(
            config,
            cable_data_callback(channels, mic_consumer, clips_consumer, mic_volume, sounds_volume),
            move |err| print!("Cable stream error {}", err),
            None,
        )
        .expect("Failed to build cable stream")
}

fn cable_data_callback(
    channels: CableChannels,
    mut mic_consumer: RBConsumer<f32>,
    mut clips_consumer: RBConsumer<f32>,
    mic_volume: Arc<Volume>,
    sounds_volume: Arc<Volume>,
) -> impl FnMut(&mut [f32], &cpal::OutputCallbackInfo) -> () {
    move |data, _| {
        let mic_gain = mic_volume.gain();
        let sounds_gain = sounds_volume.gain();
        let mut data_iter = data.chunks_exact_mut(2);

        for samples in &mut data_iter {
            let mic_samples =
                pop_and_convert_samples(channels.input, channels.cable, &mut mic_consumer);
            let clips_samples =
                pop_and_convert_samples(channels.clips, channels.cable, &mut clips_consumer);

            samples[0] = mix_samples(
                mic_samples[0] * mic_gain,
                clips_samples[0] * sounds_gain,
            );
            samples[1] = mix_samples(
                mic_samples[1] * mic_gain,
                clips_samples[1] * sounds_gain,
            );
        }

        let remainder = data_iter.into_remainder();
        remainder.fill(0.0);
    }
}

#[derive(Debug)]
pub struct OutputChannels {
    pub clips: u32,
    pub output: u32,
}

pub fn output_stream(
    device: &Device,
    config: StreamConfig,
    channels: OutputChannels,
    clips_consumer: RBConsumer<f32>,
    sounds_volume: Arc<Volume>,
) -> Stream {
    device
        .build_output_stream(
            config,
            output_data_callback(channels, clips_consumer, sounds_volume),
            move |err| print!("Output stream error {}", err),
            None,
        )
        .expect("Failed to build output stream")
}

fn output_data_callback(
    channels: OutputChannels,
    mut clips_consumer: RBConsumer<f32>,
    sounds_volume: Arc<Volume>,
) -> impl FnMut(&mut [f32], &cpal::OutputCallbackInfo) -> () {
    move |data, _| {
        let sounds_gain = sounds_volume.gain();
        let mut data_iter = data.chunks_exact_mut(2);

        for samples in &mut data_iter {
            let clips_samples =
                pop_and_convert_samples(channels.clips, channels.output, &mut clips_consumer);

            samples[0] = clips_samples[0] * sounds_gain;
            samples[1] = clips_samples[1] * sounds_gain;
        }

        let remainder = data_iter.into_remainder();
        remainder.fill(0.0);
    }
}

fn mix_samples(a: f32, b: f32) -> f32 {
    (a + b).clamp(-1.0, 1.0)
}

fn stereo_to_mono(a: f32, b: f32) -> f32 {
    (a + b) / 2.0
}

fn pop_and_convert_samples(
    input_channels: u32,
    output_channels: u32,
    consumer: &mut RBConsumer<f32>,
) -> [f32; 2] {
    if input_channels == output_channels {
        if consumer.occupied_len() >= 2 {
            [
                consumer.try_pop().unwrap_or(0.0),
                consumer.try_pop().unwrap_or(0.0),
            ]
        } else {
            [0.0, 0.0]
        }
    } else if input_channels == 1 && output_channels == 2 {
        let sample = consumer.try_pop().unwrap_or(0.0);
        return [sample, sample];
    } else if input_channels == 2 && output_channels == 1 {
        if consumer.occupied_len() >= 4 {
            return [
                stereo_to_mono(
                    consumer.try_pop().unwrap_or(0.0),
                    consumer.try_pop().unwrap_or(0.0),
                ),
                stereo_to_mono(
                    consumer.try_pop().unwrap_or(0.0),
                    consumer.try_pop().unwrap_or(0.0),
                ),
            ];
        } else {
            return [0.0, 0.0];
        };
    } else {
        [0.0, 0.0]
    }
}
