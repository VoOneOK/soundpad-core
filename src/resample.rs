use audioadapter_buffers::direct::InterleavedSlice;
use core::f32;
use ringbuf::traits::{Consumer, Observer, Producer};
use rubato::{Async, FixedAsync, Indexing, PolynomialDegree, Resampler};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use crate::{
    ring_buffers::{RBConsumer, RBProducer},
    utilities::fullness,
};

#[derive(Debug)]
pub struct ResampleConfig {
    pub input_channels: usize,
    pub chunk_size: usize,
    pub ratio: f64,
    pub start_delay: Duration,
    pub empty_buffer_retry_delay: Duration,
}

pub struct MicResampler {
    pub config: ResampleConfig,
    pub flag: Arc<AtomicBool>,
    pub raw_cons: RBConsumer<f32>,
    pub resampled_prod: RBProducer<f32>,
}

impl MicResampler {
    pub fn run(mut self) {
        let empty_buffer_retry_delay = self.config.empty_buffer_retry_delay;

        let fill_indata = |indata: &mut Vec<f32>, amount| -> bool {
            if !self.flag.load(Ordering::Relaxed) {
                return true;
            }

            while indata.len() < amount {
                match self.raw_cons.try_pop() {
                    Some(sample) => indata.push(sample),
                    None => {
                        thread::sleep(empty_buffer_retry_delay);
                    }
                }
            }

            false
        };

        let push_sample =
            |sample: f32| -> (bool, f64) { (self.resampled_prod.try_push(sample).is_ok(), 0.0) };

        start_resampling_loop(self.config, fill_indata, push_sample);

        println!("Mic resampling thread stopped");
    }
}

pub struct ClipsResampler {
    pub config: ResampleConfig,
    pub flag: Arc<AtomicBool>,
    pub linked_clip_cons: RBConsumer<f32>,
    pub output_prod: RBProducer<f32>,
}

impl ClipsResampler {
    pub fn run(mut self) {
        let fill_indata = |indata: &mut Vec<f32>, amount: usize| -> bool {
            let mut filled = 0;
            while filled < amount {
                if !self.flag.load(Ordering::Relaxed) {
                    return true;
                }

                if indata.len() < amount {
                    indata.resize(amount, 0.0);
                }

                let needed_amount = amount - filled;

                let actually_filled = self
                    .linked_clip_cons
                    .pop_slice(&mut indata[filled..(filled + needed_amount)]);

                filled += actually_filled;
            }

            false
        };

        let push_sample = |sample: f32| -> (bool, f64) {
            (
                self.output_prod.try_push(sample).is_ok(),
                fullness(
                    self.output_prod.occupied_len(),
                    self.output_prod.vacant_len(),
                ),
            )
        };

        start_resampling_loop(self.config, fill_indata, push_sample);

        println!("Clips resampling thread stopped");
    }
}

pub fn start_resampling_loop(
    config: ResampleConfig,
    mut fill_indata: impl FnMut(&mut Vec<f32>, usize) -> bool,
    mut push_sample: impl FnMut(f32) -> (bool, f64),
) -> () {
    let mut resampler = Async::<f32>::new_poly(
        config.ratio,
        1.1,
        PolynomialDegree::Cubic,
        config.chunk_size,
        config.input_channels,
        FixedAsync::Input,
    )
    .unwrap();

    let mut frames_to_read = resampler.input_frames_next();
    let mut samples_to_read = frames_to_read * config.input_channels;
    let mut indata: Vec<f32> = Vec::with_capacity(samples_to_read);
    let mut outdata = vec![0.0; config.input_channels * resampler.output_frames_max()];
    let outdata_capacity = outdata.len() / config.input_channels;

    let indexing = Indexing::new();

    thread::sleep(config.start_delay);
    loop {
        if fill_indata(&mut indata, samples_to_read) {
            return;
        }

        let input_adapter =
            InterleavedSlice::new(&indata, config.input_channels, frames_to_read).unwrap();
        let mut output_adapter =
            InterleavedSlice::new_mut(&mut outdata, config.input_channels, outdata_capacity)
                .unwrap();

        let (_, frames_written) = resampler
            .process_into_buffer(&input_adapter, &mut output_adapter, Some(&indexing))
            .unwrap();

        indata.clear();

        frames_to_read = resampler.input_frames_next();
        samples_to_read = frames_to_read * config.input_channels;

        let samples_written = frames_written * config.input_channels;

        for i in 0..samples_written.saturating_sub(1) {
            push_sample(outdata[i]);
        }
        let buffer_fullness = push_sample(outdata[samples_written - 1]).1;

        if buffer_fullness > 0.5 {
            thread::sleep(Duration::from_micros(
                (buffer_fullness * 1000.0 * 1000.0) as u64,
            ));
        }
    }
}
