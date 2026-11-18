use std::{
    collections::HashMap,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use ringbuf::traits::{Consumer, Observer, Producer};
use uuid::Uuid;

use crate::{
    ActiveSound,
    ring_buffers::{RBConsumer, RBProducer},
    storage::Clip,
    utilities::fullness,
};

#[derive(Debug)]
enum BufferState {
    Low,
    Fine,
    High,
    HighStalls,
}

#[derive(Debug)]
pub struct SoundLinkerConfig {
    pub low_fullness: f64,
    pub high_fullness: f64,
    pub max_stall_time: Duration,
    pub critical_full_buffer_delay: Duration,
    pub full_buffer_delay: Duration,
    pub empty_buffer_delay: Duration,
}

pub struct SoundLinker {
    pub config: SoundLinkerConfig,
    pub flag: Arc<AtomicBool>,
    pub active_sound: Arc<RwLock<Option<ActiveSound>>>,
    pub clips: Arc<RwLock<HashMap<Uuid, Clip>>>,
    pub generation_flag: Arc<AtomicBool>,
    pub raw_clip_cons: RBConsumer<f32>,
    pub output_prod: RBProducer<f32>,
    pub cable_prod: RBProducer<f32>,
}

impl SoundLinker {
    pub fn run(mut self) {
        let mut output_buffer_stall: Option<Instant> = None;
        let mut cable_buffer_stall: Option<Instant> = None;
        let mut loaded_buffer: Vec<f32> = Vec::new();

        loop {
            if !self.flag.load(Ordering::Relaxed) {
                break;
            }

            if !self.generation_flag.load(Ordering::Relaxed) {
                self.raw_clip_cons.clear();
                self.generation_flag.store(true, Ordering::Relaxed);
            }

            let (output_high, cable_high) = {
                let output_fullness = fullness(
                    self.output_prod.occupied_len(),
                    self.output_prod.vacant_len(),
                );
                let cable_fullness =
                    fullness(self.cable_prod.occupied_len(), self.cable_prod.vacant_len());

                let output_state = self.buffer_state(&mut output_buffer_stall, output_fullness);
                let cable_state = self.buffer_state(&mut cable_buffer_stall, cable_fullness);

                let (skip, low, output_high, cable_high) =
                    self.should_skip(output_state, cable_state);

                if skip {
                    let sleep_duration = if low {
                        self.config.critical_full_buffer_delay
                    } else {
                        self.config.full_buffer_delay
                    };

                    thread::sleep(sleep_duration);
                    continue;
                };

                (output_high, cable_high)
            };

            let (uuid, start_position) = {
                let active_sound_readable = self.active_sound.read().unwrap();

                let active_sound_readable = match active_sound_readable.as_ref() {
                    Some(val) => val,
                    _ => {
                        drop(active_sound_readable);
                        thread::sleep(self.config.empty_buffer_delay);
                        continue;
                    }
                };

                (active_sound_readable.uuid, active_sound_readable.position)
            };

            let clips_readable = self.clips.read().unwrap();

            let clip = match clips_readable.get(&uuid) {
                Some(val) => val,
                _ => {
                    drop(clips_readable);
                    let mut active_sound_writable = self.active_sound.write().unwrap();
                    *active_sound_writable = None;
                    thread::sleep(self.config.empty_buffer_delay);
                    continue;
                }
            };

            let (pushed_samples, total_samples) = match clip {
                Clip::Preloaded(samples) => {
                    let samples_to_push = calc_vacant(
                        samples.len() - start_position,
                        self.output_prod.vacant_len(),
                        output_high,
                        self.cable_prod.vacant_len(),
                        cable_high,
                    );

                    let slice = &samples[start_position..(start_position + samples_to_push)];
                    let _ = self.output_prod.push_slice(slice);
                    let _ = self.cable_prod.push_slice(slice);

                    (samples_to_push, samples.len())
                }
                Clip::Partial {
                    head,
                    path: _,
                    full_amount,
                } => {
                    let full_amount = *full_amount;
                    let preloaded_amount = head.len();

                    let samples_to_push = calc_vacant(
                        full_amount - start_position,
                        self.output_prod.vacant_len(),
                        output_high,
                        self.cable_prod.vacant_len(),
                        cable_high,
                    );

                    if samples_to_push == 0 {
                        continue;
                    }

                    let left_preloaded = preloaded_amount.overflowing_sub(start_position);

                    let preloaded_samples_to_push = if left_preloaded.1 {
                        0
                    } else {
                        samples_to_push.min(left_preloaded.0)
                    };

                    if preloaded_samples_to_push > 0 {
                        let slice =
                            &head[start_position..(start_position + preloaded_samples_to_push)];
                        let _ = self.output_prod.push_slice(slice);
                        let _ = self.cable_prod.push_slice(slice);
                    }

                    drop(clips_readable);

                    let loaded_samples_to_push = samples_to_push - preloaded_samples_to_push;

                    if loaded_samples_to_push > loaded_buffer.len() {
                        loaded_buffer.resize(loaded_samples_to_push, 0.0);
                    }

                    let slice_len = self
                        .raw_clip_cons
                        .pop_slice(&mut loaded_buffer[..loaded_samples_to_push]);

                    let samples_needed = slice_len.min(loaded_samples_to_push);

                    let slice = &loaded_buffer[..samples_needed];

                    let _ = self.output_prod.push_slice(slice);
                    let _ = self.cable_prod.push_slice(slice);

                    (preloaded_samples_to_push + samples_needed, full_amount)
                }
                Clip::NotLoaded { error: _, path: _ } => {
                    let mut active_sound_writable = self.active_sound.write().unwrap();
                    *active_sound_writable = None;
                    continue;
                }
            };

            if pushed_samples == 0 {
                continue;
            }

            let mut active_sound_writable = self.active_sound.write().unwrap();

            if total_samples == start_position + pushed_samples {
                *active_sound_writable = None;
            } else {
                active_sound_writable.as_mut().unwrap().position += pushed_samples;
            }
        }

        println!("Linker thread stopped");
    }

    fn should_skip(
        &mut self,
        output_state: BufferState,
        cable_state: BufferState,
    ) -> (bool, bool, bool, bool) {
        let low =
            matches!(output_state, BufferState::Low) || matches!(cable_state, BufferState::Low);

        let output_high = matches!(output_state, BufferState::High | BufferState::HighStalls);
        let cable_high = matches!(output_state, BufferState::High | BufferState::HighStalls);

        (
            (output_high && cable_high)
                || matches!(cable_state, BufferState::High)
                || (matches!(output_state, BufferState::High)
                    && !matches!(cable_state, BufferState::Low)),
            low,
            output_high,
            cable_high,
        )
    }

    fn buffer_state(&self, buffer_stall: &mut Option<Instant>, fullness: f64) -> BufferState {
        if fullness <= self.config.high_fullness {
            *buffer_stall = None;

            return if fullness < self.config.low_fullness {
                BufferState::Low
            } else {
                BufferState::Fine
            };
        }

        let instant = buffer_stall.get_or_insert_with(Instant::now);

        if instant.elapsed() > self.config.max_stall_time {
            BufferState::HighStalls
        } else {
            BufferState::High
        }
    }
}

fn calc_vacant(min: usize, a: usize, a_lock: bool, b: usize, b_lock: bool) -> usize {
    let mut result = min;

    if !a_lock {
        result = result.min(a)
    }

    if !b_lock {
        result = result.min(b)
    }

    result
}
