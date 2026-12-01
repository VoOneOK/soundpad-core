use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, RwLock,
    },
    thread,
    time::{Duration, Instant},
};

use ringbuf::traits::{Consumer, Observer, Producer};
use uuid::Uuid;

use crate::{
    ring_buffers::{RBConsumer, RBProducer},
    storage::Clip,
    utilities::fullness,
    volume, ActiveSound, Generation, GenerationAtomic, SamplesChunk, CHUNK_SIZE,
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
    pub generation: Arc<GenerationAtomic>,
    pub raw_clip_cons: RBConsumer<SamplesChunk>,
    pub output_prod: RBProducer<SamplesChunk>,
    pub cable_prod: RBProducer<SamplesChunk>,
}

impl SoundLinker {
    pub fn run(mut self) {
        let mut output_buffer_stall: Option<Instant> = None;
        let mut cable_buffer_stall: Option<Instant> = None;

        while self.flag.load(Ordering::Relaxed) {
            let current_gen: Generation = self.generation.load(Ordering::Relaxed);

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

            let (uuid, mut start_position) = {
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
                Clip::Preloaded { samples, volume } => {
                    let gain = volume::percent_gain(*volume);
                    let samples_left = samples.len() - start_position;

                    let chunks_to_push = calc_vacant(
                        samples_left.div_ceil(CHUNK_SIZE),
                        self.output_prod.vacant_len(),
                        output_high,
                        self.cable_prod.vacant_len(),
                        cable_high,
                    );

                    let old_pos = start_position;
                    let available_full_chunks = samples_left / CHUNK_SIZE;
                    let full_chunks_to_push = chunks_to_push.min(available_full_chunks);

                    for _ in 0..full_chunks_to_push {
                        let mut arr: [f32; CHUNK_SIZE] = samples
                            [start_position..(start_position + CHUNK_SIZE)]
                            .try_into()
                            .unwrap(); // Should not fail because of earlier checks

                        arr.iter_mut().for_each(|sample| *sample *= gain);

                        let new_chunk = SamplesChunk {
                            generation: current_gen,
                            len: CHUNK_SIZE,
                            samples: arr,
                        };

                        let _ = self.output_prod.try_push(new_chunk);
                        let _ = self.cable_prod.try_push(new_chunk);

                        start_position += CHUNK_SIZE;
                    }

                    if chunks_to_push > full_chunks_to_push {
                        let samples_left = samples.len() - start_position;

                        let mut arr = [0.0f32; CHUNK_SIZE];
                        arr[..samples_left].copy_from_slice(&samples[start_position..]);
                        arr.iter_mut().for_each(|sample| *sample *= gain);

                        let new_chunk = SamplesChunk {
                            generation: current_gen,
                            len: samples_left,
                            samples: arr,
                        };

                        let _ = self.output_prod.try_push(new_chunk);
                        let _ = self.cable_prod.try_push(new_chunk);

                        start_position += samples_left;
                    }

                    (start_position - old_pos, samples.len())
                }
                Clip::Partial {
                    head,
                    path: _,
                    full_amount,
                    volume,
                } => {
                    let gain = volume::percent_gain(*volume);
                    let full_amount = *full_amount;
                    let preloaded_amount = head.len();

                    let head_left = preloaded_amount.saturating_sub(start_position);

                    if head_left > 0 {
                        let chunks_to_push = calc_vacant(
                            head_left.div_ceil(CHUNK_SIZE),
                            self.output_prod.vacant_len(),
                            output_high,
                            self.cable_prod.vacant_len(),
                            cable_high,
                        );

                        let old_pos = start_position;
                        let full_chunks_to_push = chunks_to_push.min(head_left / CHUNK_SIZE);

                        for _ in 0..full_chunks_to_push {
                            let mut arr: [f32; CHUNK_SIZE] = head
                                [start_position..(start_position + CHUNK_SIZE)]
                                .try_into()
                                .unwrap(); // Should not fail because of earlier checks

                            arr.iter_mut().for_each(|sample| *sample *= gain);

                            let new_chunk = SamplesChunk {
                                generation: current_gen,
                                len: CHUNK_SIZE,
                                samples: arr,
                            };

                            let _ = self.output_prod.try_push(new_chunk);
                            let _ = self.cable_prod.try_push(new_chunk);

                            start_position += CHUNK_SIZE;
                        }

                        if chunks_to_push > full_chunks_to_push {
                            let head_left = preloaded_amount - start_position;

                            let mut arr = [0.0f32; CHUNK_SIZE];
                            arr[..head_left].copy_from_slice(&head[start_position..]);
                            arr.iter_mut().for_each(|sample| *sample *= gain);

                            let new_chunk = SamplesChunk {
                                generation: current_gen,
                                len: head_left,
                                samples: arr,
                            };

                            let _ = self.output_prod.try_push(new_chunk);
                            let _ = self.cable_prod.try_push(new_chunk);

                            start_position += head_left;
                        }

                        (start_position - old_pos, full_amount)
                    } else {
                        drop(clips_readable);

                        let loaded_left = full_amount - start_position;

                        let chunks_to_forward = calc_vacant(
                            loaded_left.div_ceil(CHUNK_SIZE),
                            self.output_prod.vacant_len(),
                            output_high,
                            self.cable_prod.vacant_len(),
                            cable_high,
                        );

                        let mut pushed_samples = 0;
                        let mut forwarded_chunks = 0;

                        while forwarded_chunks < chunks_to_forward {
                            let Some(mut chunk) = self.raw_clip_cons.try_pop() else {
                                break;
                            };

                            if chunk.generation != current_gen {
                                continue;
                            }

                            chunk.samples.iter_mut().for_each(|sample| *sample *= gain);

                            let _ = self.output_prod.try_push(chunk);
                            let _ = self.cable_prod.try_push(chunk);

                            pushed_samples += chunk.len;
                            forwarded_chunks += 1;
                            start_position += chunk.len;
                        }

                        if pushed_samples == 0 {
                            thread::sleep(self.config.empty_buffer_delay);
                            continue;
                        }

                        (pushed_samples, full_amount)
                    }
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

            if total_samples == start_position {
                // End-of-sound marker (zero-length chunk), it makes the consumers
                // flush the resampling tails of the finished sound
                let marker = SamplesChunk {
                    generation: current_gen,
                    len: 0,
                    samples: [0.0; CHUNK_SIZE],
                };

                loop {
                    let out_pushed = self.output_prod.try_push(marker).is_ok();
                    let cable_pushed = self.cable_prod.try_push(marker).is_ok();

                    if (out_pushed && cable_pushed) || !self.flag.load(Ordering::Relaxed) {
                        break;
                    }

                    thread::sleep(self.config.full_buffer_delay);
                }

                let mut active_sound_writable = self.active_sound.write().unwrap();

                if let Some(active) = active_sound_writable.as_mut() {
                    if active.uuid == uuid {
                        *active_sound_writable = None;
                    }
                }
            } else {
                let mut active_sound_writable = self.active_sound.write().unwrap();

                if let Some(active) = active_sound_writable.as_mut() {
                    if active.uuid == uuid {
                        active.position += pushed_samples;
                    }
                }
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
        let cable_high = matches!(cable_state, BufferState::High | BufferState::HighStalls);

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
