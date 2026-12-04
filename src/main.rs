use core::f32;
use cpal::{
    Host,
    traits::{DeviceTrait, StreamTrait},
};
use std::{
    collections::HashMap,
    fmt::Write,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use uuid::Uuid;

use soundpad_core::{
    ActiveSound, CHUNK_SIZE, GenerationAtomic, SamplesChunk, devices,
    resampler::{ClipsResampler, MicResampler, ResampleConfig},
    ring_buffers,
    settings::SoundpadSettings,
    sound_linker::{SoundLinker, SoundLinkerConfig},
    sound_loader::{SoundLoader, SoundLoadingConfig},
    sounds,
    storage::{self, Clip, SoundsConfig},
    streams,
    ui::{self, UIContext, UIDevice},
    volume::{self, Volume},
};

#[derive(Debug, Default)]
pub struct SoundpadContext {
    settings: SoundpadSettings,
    storage_paths: storage::StoragePaths,
    sounds_config: SoundsConfig,
}

fn main() {
    const QUALIFIER: &str = "net";
    const AUTHOR: &str = "vooneok";
    const APP: &str = "open-soundpad-core";

    let storage_paths = match storage::storage_paths(QUALIFIER, AUTHOR, APP) {
        Ok(val) => val,
        Err(error) => {
            println!("{}", error);
            return;
        }
    };

    let settings = match storage::read_config_with_backup::<SoundpadSettings>(
        &storage_paths.config.soundpad,
    ) {
        Ok(val) => val,
        Err(error) => {
            println!("{}", error);
            return;
        }
    };

    let mut sounds_config =
        match storage::read_config_with_backup::<SoundsConfig>(&storage_paths.config.sounds) {
            Ok(val) => val,
            Err(error) => {
                println!("{}", error);
                return;
            }
        };

    println!("Preloading sounds...");

    let max_preloaded_samples =
        settings.storage_settings.max_preload_size_mb * 1024 * 1024 / size_of::<f32>();

    let (clips, preloaded_bytes) = storage::verify_and_load_sounds(
        &mut sounds_config.sounds,
        &storage_paths.data.sounds_dir,
        max_preloaded_samples,
    );

    println!(
        "Preloaded {} clips ({:.1} MiB)",
        clips.len(),
        preloaded_bytes as f64 / 1024.0 / 1024.0
    );

    let clips = Arc::new(RwLock::new(clips));

    let host = cpal::default_host();

    let mut soundpad_ctx = SoundpadContext {
        settings,
        storage_paths,
        sounds_config,
    };

    loop {
        if run_soundpad(&host, &mut soundpad_ctx, &clips) {
            break;
        }
    }
}

fn run_soundpad(
    host: &Host,
    context: &mut SoundpadContext,
    clips: &Arc<RwLock<HashMap<Uuid, Clip>>>,
) -> bool {
    let active_sound: Arc<RwLock<Option<ActiveSound>>> = Arc::new(RwLock::new(None));

    let (input_device, input_config) = devices::input_device(&host);
    let (output_device, output_config) = devices::output_device(&host, input_config.sample_rate);
    let (cable_device, cable_config) = devices::cable_device(&host, input_config.sample_rate);

    // cpal input -> mic resampling
    let (raw_input_prod, raw_input_cons) = ring_buffers::create_ring_buffer::<f32>(
        (input_config.sample_rate as f64 * input_config.channels as f64
            / context.settings.buffers.input_sec) as usize,
    );

    // mic resampling -> cpal cable
    let (resampled_input_prod, resampled_input_cons) = ring_buffers::create_ring_buffer::<f32>(
        (cable_config.sample_rate as f64 * cable_config.channels as f64
            / context.settings.buffers.output_sec) as usize,
    );

    let highest_samples_per_sec = (cable_config.sample_rate * cable_config.channels as u32)
        .max(output_config.sample_rate * output_config.channels as u32);

    let clips_samples_buffer_len =
        (highest_samples_per_sec as f64 * context.settings.buffers.clips_sec) as usize;

    let clips_chunks_buffer_len = clips_samples_buffer_len.div_ceil(CHUNK_SIZE);

    // sound loader -> sound linker
    let (loaded_clips_prod, loaded_clips_cons) =
        ring_buffers::create_ring_buffer::<SamplesChunk>(clips_chunks_buffer_len);

    // sound linker -> output resampling
    let (raw_clips_output_prod, raw_clips_output_cons) =
        ring_buffers::create_ring_buffer::<SamplesChunk>(clips_chunks_buffer_len);

    // output resampling -> cpal output
    let (resampled_clips_output_prod, resampled_clips_output_cons) =
        ring_buffers::create_ring_buffer::<f32>(clips_samples_buffer_len);

    // sound linker -> cable resampling
    let (raw_clips_cable_prod, raw_clips_cable_cons) =
        ring_buffers::create_ring_buffer::<SamplesChunk>(clips_chunks_buffer_len);

    // cable resampling -> cpal cable
    let (resampled_clips_cable_prod, resampled_clips_cable_cons) =
        ring_buffers::create_ring_buffer::<f32>(clips_samples_buffer_len);

    let input_stream = streams::input_stream(&input_device, input_config, raw_input_prod);
    let mic_volume = Arc::new(Volume::new(volume::UNITY_PERCENT));
    let sounds_volume = Arc::new(Volume::new(volume::UNITY_PERCENT));

    let cable_stream = streams::cable_stream(
        &cable_device,
        cable_config,
        streams::CableChannels {
            input: input_config.channels as u32,
            clips: context.settings.storage_settings.sounds_channels,
            cable: cable_config.channels as u32,
        },
        resampled_input_cons,
        resampled_clips_cable_cons,
        mic_volume.clone(),
        sounds_volume.clone(),
    );
    let output_stream = streams::output_stream(
        &output_device,
        output_config,
        streams::OutputChannels {
            clips: context.settings.storage_settings.sounds_channels,
            output: cable_config.channels as u32,
        },
        resampled_clips_output_cons,
        sounds_volume.clone(),
    );

    input_stream.play().expect("Input stream failed to start");
    cable_stream.play().expect("Cable stream failed to start");
    output_stream.play().expect("Output stream failed to start");

    let global_flag = Arc::new(AtomicBool::new(true));
    let generation = Arc::new(GenerationAtomic::new(0));

    let mic_resampler_thread = {
        let mic_resampler = MicResampler {
            config: ResampleConfig {
                input_channels: input_config.channels as usize,
                chunk_size: context.settings.mic_resampler.chunk_size,
                ratio: cable_config.sample_rate as f64 / input_config.sample_rate as f64,
                start_delay: Duration::from_millis(context.settings.mic_resampler.start_delay_ms),
                empty_buffer_retry_delay: Duration::from_millis(
                    context.settings.mic_resampler.input_poll_ms,
                ),
            },
            flag: global_flag.clone(),
            raw_cons: raw_input_cons,
            resampled_prod: resampled_input_prod,
        };

        thread::spawn(move || {
            mic_resampler.run();
        })
    };

    let output_clips_resampler_thread = {
        let clips_resampler = ClipsResampler {
            config: ResampleConfig {
                input_channels: 2, // !TODO
                chunk_size: context.settings.clips_resampler.chunk_size,
                ratio: cable_config.sample_rate as f64
                    / context.settings.storage_settings.sounds_rate as f64,
                start_delay: Duration::from_millis(context.settings.clips_resampler.start_delay_ms),
                empty_buffer_retry_delay: Duration::from_millis(
                    context.settings.clips_resampler.clip_poll_ms,
                ),
            },
            flag: global_flag.clone(),
            generation: Arc::clone(&generation),
            linked_clip_cons: raw_clips_output_cons,
            output_prod: resampled_clips_output_prod,
        };

        thread::spawn(move || {
            clips_resampler.run();
        })
    };

    let cable_clips_resampler_thread = {
        let clips_resampler = ClipsResampler {
            config: ResampleConfig {
                input_channels: 2, // !TODO
                chunk_size: context.settings.clips_resampler.chunk_size,
                ratio: cable_config.sample_rate as f64
                    / context.settings.storage_settings.sounds_rate as f64,
                start_delay: Duration::from_millis(context.settings.clips_resampler.start_delay_ms),
                empty_buffer_retry_delay: Duration::from_millis(
                    context.settings.clips_resampler.clip_poll_ms,
                ),
            },
            flag: global_flag.clone(),
            generation: Arc::clone(&generation),
            linked_clip_cons: raw_clips_cable_cons,
            output_prod: resampled_clips_cable_prod,
        };

        thread::spawn(move || {
            clips_resampler.run();
        })
    };

    let sound_loader_thread = {
        let sound_loader = SoundLoader {
            config: SoundLoadingConfig {
                sounds_saved_channels: context.settings.storage_settings.sounds_channels,
                empty_buffer_retry_delay: Duration::from_millis(
                    context.settings.sound_loader.clip_poll_ms,
                ),
                next_read_delay: Duration::from_millis(context.settings.sound_loader.read_poll_ms),
            },
            flag: global_flag.clone(),
            generation: Arc::clone(&generation),
            clips: Arc::clone(&clips),
            active_sound: Arc::clone(&active_sound),
            loaded_clips_prod,
        };

        thread::spawn(move || {
            sound_loader.run();
        })
    };

    let sound_linker_thread = {
        let sound_linker = SoundLinker {
            config: SoundLinkerConfig {
                low_fullness: context.settings.sound_linker.low_fullness,
                high_fullness: context.settings.sound_linker.high_fullness,
                max_stall_time: Duration::from_millis(
                    context.settings.sound_linker.max_stall_time_ms,
                ),
                critical_full_buffer_delay: Duration::from_millis(
                    context.settings.sound_linker.critical_full_buffer_delay_ms,
                ),
                full_buffer_delay: Duration::from_millis(
                    context.settings.sound_linker.full_buffer_delay_ms,
                ),
                empty_buffer_delay: Duration::from_millis(
                    context.settings.sound_linker.empty_buffer_delay_ms,
                ),
            },
            flag: global_flag.clone(),
            active_sound: Arc::clone(&active_sound),
            clips: Arc::clone(&clips),
            generation: Arc::clone(&generation),
            raw_clip_cons: loaded_clips_cons,
            output_prod: raw_clips_output_prod,
            cable_prod: raw_clips_cable_prod,
        };

        thread::spawn(move || {
            sound_linker.run();
        })
    };

    let input_name = input_device.description().unwrap().name().to_string();
    let output_name = output_device.description().unwrap().name().to_string();
    let cable_name = cable_device.description().unwrap().name().to_string();

    let ui_context = UIContext {
        input: UIDevice {
            name: input_name,
            rate: input_config.sample_rate,
            channels: input_config.channels,
        },
        output: UIDevice {
            name: output_name,
            rate: output_config.sample_rate,
            channels: output_config.channels,
        },
        cable: UIDevice {
            name: cable_name,
            rate: cable_config.sample_rate,
            channels: cable_config.channels,
        },
        io_ratio: output_config.sample_rate as f64 / input_config.sample_rate as f64,
        ic_ratio: cable_config.sample_rate as f64 / input_config.sample_rate as f64,
    };

    let mut last_output = String::new();

    let is_exiting: bool = loop {
        let command = match ui::run_ui(&ui_context, &last_output) {
            Ok(val) => val,
            Err(err) => {
                last_output = err;
                continue;
            }
        };

        let parts: Vec<&str> = command.split_whitespace().collect();

        let Some(first) = parts.first() else {
            last_output = String::from("No command entered");
            continue;
        };

        match *first {
            "exit" | "q" => {
                break true;
            }
            "restart" => {
                break false;
            }
            "upload" => {
                if parts.len() < 4 {
                    last_output =
                        format!("Provide name, path and volume 0 - {}", volume::MAX_VOLUME).into();
                    continue;
                }

                let Ok(volume_percent) = parts[3].parse::<u32>() else {
                    last_output =
                        format!("Provide volume as a number 0 - {}", volume::MAX_VOLUME).into();
                    continue;
                };
                let volume_percent = volume_percent.min(volume::MAX_VOLUME);

                let sound_id = Uuid::new_v4();

                if let Err(err) = sounds::upload_sound(
                    &sound_id.to_string(),
                    parts[2],
                    &context.storage_paths.data.sounds_dir,
                    context.settings.storage_settings.sounds_rate,
                    context.settings.storage_settings.sounds_channels,
                ) {
                    last_output = err;
                    continue;
                }

                context.sounds_config.sounds.push(storage::Sound {
                    uuid: sound_id,
                    name: String::from(parts[1]),
                    volume: volume_percent,
                });

                if let Err(err) = storage::write_config(
                    &context.storage_paths.config.sounds,
                    &context.sounds_config,
                ) {
                    last_output = err;
                    continue;
                }

                last_output = format!("Uploaded {} ({})", parts[1], sound_id);
            }
            "list" => {
                if context.sounds_config.sounds.is_empty() {
                    last_output = "No sounds uploaded".into();
                    continue;
                }

                last_output.clear();
                for sound in &context.sounds_config.sounds {
                    let _ = writeln!(last_output, "{} ({})", sound.name, sound.uuid);
                }
                last_output.pop();
                continue;
            }
            "play" => {
                if parts.len() < 2 {
                    last_output = "Provide sound's uuid".into();
                    continue;
                }

                match Uuid::parse_str(parts[1]) {
                    Ok(sound_id) => {
                        let mut active_sound_writable = active_sound.write().unwrap();

                        *active_sound_writable = Some(ActiveSound {
                            uuid: sound_id,
                            pos: 0,
                        });

                        generation.fetch_add(1, Ordering::Relaxed);

                        last_output = "Playing...".into();
                    }
                    Err(_err) => {
                        last_output = "Provide sound's uuid".into();
                    }
                };
            }
            "stop" => {
                let mut active_sound_writable = active_sound.write().unwrap();
                *active_sound_writable = None;

                generation.fetch_add(1, Ordering::Relaxed);

                last_output = "Stopped".into();
            }
            "micvol" => {
                if parts.len() < 2 {
                    last_output = format!("Provide mic volume 0 - {}", volume::MAX_PERCENT).into();
                    continue;
                }

                match parts[1].parse::<u32>() {
                    Ok(percent) if percent <= volume::MAX_PERCENT => {
                        mic_volume.set(percent);
                        last_output = format!("Mic volume: {percent}, gain: {}", mic_volume.gain());
                    }
                    _ => {
                        last_output =
                            format!("Provide mic volume 0 - {}", volume::MAX_PERCENT).into()
                    }
                }
            }
            "soundsvol" => {
                if parts.len() < 2 {
                    last_output =
                        format!("Provide sounds volume 0 - {}", volume::MAX_PERCENT).into();
                    continue;
                }

                match parts[1].parse::<u32>() {
                    Ok(percent) if percent <= volume::MAX_PERCENT => {
                        sounds_volume.set(percent);
                        last_output =
                            format!("Sounds volume: {percent}, gain: {}", sounds_volume.gain());
                    }
                    _ => {
                        last_output =
                            format!("Provide sounds volume 0 - {}", volume::MAX_PERCENT).into()
                    }
                }
            }
            "edit" => {
                if parts.len() < 4 {
                    last_output = format!(
                        "Provide sound's uuid, new name and volume 0 - {}",
                        volume::MAX_PERCENT
                    );
                    continue;
                }

                let Ok(sound_uuid) = Uuid::parse_str(parts[1]) else {
                    last_output = "Provide sound's uuid".into();
                    continue;
                };

                let Ok(volume) = parts[3].parse::<u32>() else {
                    last_output = format!("Provide volume as a number 0 - {}", volume::MAX_PERCENT);
                    continue;
                };
                let volume = volume.min(volume::MAX_VOLUME);

                let Some(sound) = context
                    .sounds_config
                    .sounds
                    .iter_mut()
                    .find(|sound| sound.uuid == sound_uuid)
                else {
                    last_output = format!("No sound with uuid {sound_uuid}").into();
                    continue;
                };

                let new_name = String::from(parts[2]);
                sound.name = new_name.clone();
                sound.volume = volume;

                if let Some(clip) = clips.write().unwrap().get_mut(&sound_uuid) {
                    match clip {
                        Clip::Preloaded {
                            volume: clip_volume,
                            ..
                        }
                        | Clip::Partial {
                            volume: clip_volume,
                            ..
                        } => {
                            *clip_volume = volume;
                        }
                        Clip::NotLoaded { .. } => {}
                    }
                }

                if let Err(err) = storage::write_config(
                    &context.storage_paths.config.sounds,
                    &context.sounds_config,
                ) {
                    last_output = err;
                    continue;
                }

                last_output = format!("Edited {} ({}): volume {volume}", new_name, sound_uuid);
            }
            "delete" => {
                if parts.len() < 2 {
                    last_output = "Provide sound's uuid".into();
                    continue;
                }

                let Ok(sound_uuid) = Uuid::parse_str(parts[1]) else {
                    last_output = "Provide sound's uuid".into();
                    continue;
                };

                if let Some(active) = active_sound.read().unwrap().as_ref() {
                    if active.uuid == sound_uuid {
                        last_output = "Stop the sound before deleting it".into();
                        continue;
                    }
                }

                let Some(sound_index) = context
                    .sounds_config
                    .sounds
                    .iter()
                    .position(|sound| sound.uuid == sound_uuid)
                else {
                    last_output = format!("No sound with uuid {sound_uuid}").into();
                    continue;
                };

                if let Err(err) =
                    sounds::delete_sound_file(&context.storage_paths.data.sounds_dir, &sound_uuid)
                {
                    last_output = err;
                    continue;
                }

                context.sounds_config.sounds.remove(sound_index);
                clips.write().unwrap().remove(&sound_uuid);

                if let Err(err) = storage::write_config(
                    &context.storage_paths.config.sounds,
                    &context.sounds_config,
                ) {
                    last_output = err;
                    continue;
                }

                last_output = format!("Deleted sound {sound_uuid}");
            }
            _ => {
                last_output = format!("No command \"{}\"", parts[0]);
            }
        }
    };

    global_flag.store(false, Ordering::Relaxed);
    let _ = mic_resampler_thread.join();
    let _ = output_clips_resampler_thread.join();
    let _ = cable_clips_resampler_thread.join();
    let _ = sound_loader_thread.join();
    let _ = sound_linker_thread.join();

    is_exiting
}
