use ringbuf::traits::{Observer, Producer};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, RwLock,
    },
    thread,
    time::Duration,
};
use uuid::Uuid;

use crate::{
    ring_buffers::RBProducer, storage::Clip, ActiveSound, Generation, GenerationAtomic,
    SamplesChunk, CHUNK_SIZE,
};

#[derive(Debug)]
pub struct SoundLoadingConfig {
    pub sounds_saved_channels: u32,
    pub empty_buffer_retry_delay: Duration,
    pub next_read_delay: Duration,
}

pub struct SoundLoader {
    pub config: SoundLoadingConfig,
    pub flag: Arc<AtomicBool>,
    pub generation: Arc<GenerationAtomic>,
    pub clips: Arc<RwLock<HashMap<Uuid, Clip>>>,
    pub active_sound: Arc<RwLock<Option<ActiveSound>>>,
    pub loaded_clip_producer: RBProducer<SamplesChunk>,
}

impl SoundLoader {
    pub fn run(mut self) {
        'outer: while self.flag.load(Ordering::Relaxed) {
            let current_gen: Generation = self.generation.load(Ordering::Relaxed);

            let sound_id = {
                let active_sound_readable = self.active_sound.read().unwrap();

                match *active_sound_readable {
                    Some(val) => val.uuid,
                    _ => {
                        drop(active_sound_readable);
                        thread::sleep(self.config.empty_buffer_retry_delay);
                        continue;
                    }
                }
            };

            let clips_guard = self.clips.read().unwrap();

            let (clip_path, skip_samples) = match clips_guard.get(&sound_id) {
                Some(Clip::Partial {
                    head,
                    path,
                    full_amount: _,
                    volume: _,
                }) => (path, head.len()),
                _ => {
                    drop(clips_guard);
                    thread::sleep(self.config.empty_buffer_retry_delay);
                    continue;
                }
            };

            let mut reader = hound::WavReader::open(&clip_path).unwrap(); // ! CHECK UNWRAP SAFETY

            let _ = reader.seek(skip_samples as u32 / self.config.sounds_saved_channels);

            loop {
                if !self.flag.load(Ordering::Relaxed) {
                    break 'outer;
                }

                if current_gen != self.generation.load(Ordering::Relaxed) {
                    continue 'outer;
                }

                let max_samples = self.loaded_clip_producer.vacant_len() * CHUNK_SIZE;

                if max_samples == 0 {
                    thread::sleep(self.config.next_read_delay);
                    continue;
                }

                let samples: Vec<f32> = match reader
                    .samples::<f32>()
                    .take(max_samples)
                    .collect::<Result<_, _>>()
                {
                    Ok(val) => val,
                    Err(err) => {
                        println!("Failed to load sound: {}", err);
                        continue;
                    }
                };

                for chunk_samples in samples.chunks(CHUNK_SIZE) {
                    let mut arr = [0.0f32; CHUNK_SIZE];
                    arr[..chunk_samples.len()].copy_from_slice(chunk_samples);

                    let new_chunk = SamplesChunk {
                        generation: current_gen,
                        len: chunk_samples.len(),
                        samples: arr,
                    };

                    let _ = self.loaded_clip_producer.try_push(new_chunk);
                }

                thread::sleep(self.config.next_read_delay);
            }
        }

        println!("Sound loading thread stopped");
    }
}
