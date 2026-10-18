use cpal::{Device, Stream, StreamConfig, traits::DeviceTrait as _};
use ringbuf::traits::{Consumer as _, Producer as _};

use crate::ring_buffers::{RBConsumer, RBProducer};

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

pub fn output_stream(
    device: &Device,
    config: StreamConfig,
    mut mic_consumer: RBConsumer<f32>,
    mut clips_consumer: RBConsumer<f32>,
) -> Stream {
    device
        .build_output_stream(
            config,
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                for sample in data {
                    let mic_sample = mic_consumer.try_pop().unwrap_or(0.0);
                    let clip_sample = clips_consumer.try_pop().unwrap_or(0.0);

                    *sample = (mic_sample + clip_sample).clamp(-1.0, 1.0);
                }
            },
            move |err| print!("Cable stream error {}", err),
            None,
        )
        .expect("Failed to build cable stream")
}
