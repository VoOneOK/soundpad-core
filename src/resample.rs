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
    GenerationAtomic, SamplesChunk,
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

#[derive(Debug)]
pub enum Fill {
    /// Flag dropped, the resampling thread should exit
    Stop,
    /// `indata` holds this many interleaved samples to resample
    Batch(usize),
    /// End-of-sound marker was consumed: drain the last samples
    /// and the resampler's internal filter tail
    Flush,
}

pub struct MicResampler {
    pub config: ResampleConfig,
    pub flag: Arc<AtomicBool>,
    pub raw_cons: RBConsumer<f32>,
    pub resampled_prod: RBProducer<f32>,
}

impl MicResampler {
    pub fn run(self) {
        if self.config.ratio == 1.0 {
            println!("Mic resampling skipped: rates match");
            self.stream_unchanged();
        } else {
            self.run_resampling();
        }

        println!("Mic resampling thread stopped");
    }

    fn stream_unchanged(mut self) {
        while self.flag.load(Ordering::Relaxed) {
            match self.raw_cons.try_pop() {
                Some(sample) => {
                    let _ = self.resampled_prod.try_push(sample);
                }
                None => thread::sleep(self.config.empty_buffer_retry_delay),
            }
        }
    }

    fn run_resampling(mut self) {
        let empty_buffer_retry_delay = self.config.empty_buffer_retry_delay;

        let fill_indata = |indata: &mut Vec<f32>, amount| -> Fill {
            if !self.flag.load(Ordering::Relaxed) {
                return Fill::Stop;
            }

            while indata.len() < amount {
                match self.raw_cons.try_pop() {
                    Some(sample) => indata.push(sample),
                    None => {
                        thread::sleep(empty_buffer_retry_delay);
                    }
                }
            }

            Fill::Batch(amount)
        };

        let push_sample =
            |sample: f32| -> (bool, f64) { (self.resampled_prod.try_push(sample).is_ok(), 0.0) };

        start_resampling_loop(self.config, fill_indata, push_sample);
    }
}

pub struct ClipsResampler {
    pub config: ResampleConfig,
    pub flag: Arc<AtomicBool>,
    pub generation: Arc<GenerationAtomic>,
    pub linked_clip_cons: RBConsumer<SamplesChunk>,
    pub output_prod: RBProducer<f32>,
}

impl ClipsResampler {
    pub fn run(self) {
        if self.config.ratio == 1.0 {
            println!("Clips resampling skipped: rates match");
            self.stream_unchanged();
        } else {
            self.run_resampling();
        }

        println!("Clips resampling thread stopped");
    }

    fn stream_unchanged(mut self) {
        while self.flag.load(Ordering::Relaxed) {
            let Some(chunk) = self.linked_clip_cons.try_pop() else {
                thread::sleep(self.config.empty_buffer_retry_delay);
                continue;
            };

            if chunk.generation != self.generation.load(Ordering::Relaxed) {
                continue;
            }

            if chunk.len == 0 {
                continue;
            }

            let mut pushed = 0;
            while pushed < chunk.len {
                let pushed_now = self
                    .output_prod
                    .push_slice(&chunk.samples[pushed..chunk.len]);

                if pushed_now == 0 {
                    thread::sleep(self.config.empty_buffer_retry_delay);
                }

                pushed += pushed_now;
            }
        }
    }

    fn run_resampling(mut self) {
        let empty_buffer_retry_delay = self.config.empty_buffer_retry_delay;

        let mut pending_chunk: Option<(SamplesChunk, usize)> = None;

        let fill_indata = move |indata: &mut Vec<f32>, amount: usize| -> Fill {
            if indata.len() < amount {
                indata.resize(amount, 0.0);
            }

            let mut filled = 0;

            while filled < amount {
                if !self.flag.load(Ordering::Relaxed) {
                    return Fill::Stop;
                }

                let (chunk, mut pos) = match pending_chunk {
                    Some(pending) => {
                        // Drop the leftover if the sound was replaced meanwhile
                        if pending.0.generation != self.generation.load(Ordering::Relaxed) {
                            pending_chunk = None;
                            continue;
                        }

                        pending
                    }
                    None => {
                        let Some(chunk) = self.linked_clip_cons.try_pop() else {
                            thread::sleep(empty_buffer_retry_delay);
                            continue;
                        };

                        if chunk.generation != self.generation.load(Ordering::Relaxed) {
                            continue;
                        }

                        // End-of-sound marker: flush what has been filled so far
                        if chunk.len == 0 {
                            indata.truncate(filled);
                            return Fill::Flush;
                        }

                        (chunk, 0)
                    }
                };

                let to_copy = (chunk.len - pos).min(amount - filled);

                indata[filled..(filled + to_copy)]
                    .copy_from_slice(&chunk.samples[pos..(pos + to_copy)]);

                filled += to_copy;
                pos += to_copy;

                pending_chunk = (pos < chunk.len).then_some((chunk, pos));
            }

            Fill::Batch(filled)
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
    }
}

pub fn start_resampling_loop(
    config: ResampleConfig,
    mut fill_indata: impl FnMut(&mut Vec<f32>, usize) -> Fill,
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

    let mut indata: Vec<f32> = Vec::new();
    let mut outdata = vec![0.0; config.input_channels * resampler.output_frames_max()];
    let outdata_capacity = outdata.len() / config.input_channels;

    thread::sleep(config.start_delay);

    loop {
        let requested = resampler.input_frames_next() * config.input_channels;

        match fill_indata(&mut indata, requested) {
            Fill::Stop => return,
            Fill::Batch(samples) => {
                let input_frames = samples / config.input_channels;

                if input_frames == 0 {
                    continue;
                }

                let input_adapter =
                    InterleavedSlice::new(&indata, config.input_channels, input_frames).unwrap();
                let mut output_adapter = InterleavedSlice::new_mut(
                    &mut outdata,
                    config.input_channels,
                    outdata_capacity,
                )
                .unwrap();

                let (_, frames_written) = resampler
                    .process_into_buffer(&input_adapter, &mut output_adapter, None)
                    .unwrap();

                indata.clear();

                push_resampled(
                    &mut push_sample,
                    &outdata,
                    frames_written,
                    config.input_channels,
                );
            }
            Fill::Flush => {
                let input_frames = indata.len() / config.input_channels;

                // Resample the last real samples,
                // rubato pads the rest of the chunk with silence itself
                if input_frames > 0 {
                    let input_adapter =
                        InterleavedSlice::new(&indata, config.input_channels, input_frames)
                            .unwrap();
                    let mut output_adapter = InterleavedSlice::new_mut(
                        &mut outdata,
                        config.input_channels,
                        outdata_capacity,
                    )
                    .unwrap();

                    let flush_indexing = Indexing::new().partial_len(input_frames);

                    let (_, written) = resampler
                        .process_into_buffer(
                            &input_adapter,
                            &mut output_adapter,
                            Some(&flush_indexing),
                        )
                        .unwrap();

                    // Push before the drain stage, it reuses the same outdata
                    push_resampled(&mut push_sample, &outdata, written, config.input_channels);
                }

                indata.clear();

                // Drain the resampler's internal filter tail with a chunk of pure silence
                let input_adapter =
                    InterleavedSlice::new(&indata, config.input_channels, 0).unwrap();
                let mut output_adapter = InterleavedSlice::new_mut(
                    &mut outdata,
                    config.input_channels,
                    outdata_capacity,
                )
                .unwrap();

                let drain_indexing = Indexing::new().partial_len(0);

                let (_, flushed) = resampler
                    .process_into_buffer(&input_adapter, &mut output_adapter, Some(&drain_indexing))
                    .unwrap();

                push_resampled(&mut push_sample, &outdata, flushed, config.input_channels);
            }
        }
    }
}

fn push_resampled(
    mut push_sample: impl FnMut(f32) -> (bool, f64),
    outdata: &[f32],
    frames_written: usize,
    channels: usize,
) {
    let samples_written = frames_written * channels;

    if samples_written == 0 {
        return;
    }

    for sample in &outdata[..(samples_written - 1)] {
        push_sample(*sample);
    }

    let (_, buffer_fullness) = push_sample(outdata[samples_written - 1]);

    if buffer_fullness > 0.5 {
        thread::sleep(Duration::from_micros(
            (buffer_fullness * 1000.0 * 1000.0) as u64,
        ));
    }
}
