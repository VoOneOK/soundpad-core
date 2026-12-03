use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub struct ConfigPaths {
    pub root_dir: PathBuf,
    pub soundpad: PathBuf,
    pub sounds: PathBuf,
}

#[derive(Debug, Default)]
pub struct DataPaths {
    pub root_dir: PathBuf,
    pub sounds_dir: PathBuf,
}

#[derive(Debug, Default)]
pub struct StoragePaths {
    pub config: ConfigPaths,
    pub data: DataPaths,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Sound {
    pub uuid: uuid::Uuid,
    pub name: String,
    #[serde(default = "default_sound_volume")]
    pub volume: u32,
}

fn default_sound_volume() -> u32 {
    crate::volume::UNITY_PERCENT
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct SoundsConfig {
    #[serde(default)]
    pub sounds: Vec<Sound>,
}

#[derive(Debug)]
pub enum Clip {
    Preloaded {
        samples: Vec<f32>,
        volume: u32,
    },
    Partial {
        head: Vec<f32>,
        path: PathBuf,
        full_amount: usize,
        volume: u32,
    },
    NotLoaded {
        error: String,
        path: PathBuf,
    },
}

pub fn storage_paths(qualifier: &str, author: &str, app: &str) -> Result<StoragePaths, String> {
    let app_path = directories::ProjectDirs::from(qualifier, author, app)
        .ok_or_else(|| "Failed to get project directory".to_string())?;

    let config_dir = app_path.config_dir().to_path_buf();
    let data_dir = app_path.data_local_dir().to_path_buf();

    fs::create_dir_all(&config_dir)
        .map_err(|_| format!("Couldn't create directory {:?}", config_dir))?;

    Ok(StoragePaths {
        config: ConfigPaths {
            soundpad: config_dir.join("soundpad.json"),
            sounds: config_dir.join("sounds.json"),
            root_dir: config_dir,
        },
        data: DataPaths {
            sounds_dir: create_dir(&data_dir, "sounds")?,
            root_dir: data_dir,
        },
    })
}

fn create_dir(root_dir: impl AsRef<Path>, dir_name: &str) -> Result<PathBuf, String> {
    let dir_path = root_dir.as_ref().join(dir_name);
    fs::create_dir_all(&dir_path)
        .map_err(|_| format!("Couldn't create directory {:?}", dir_path))?;
    Ok(dir_path)
}

pub fn read_config<C: DeserializeOwned + Serialize + Default>(
    config_path: &Path,
) -> Result<C, String> {
    if let Ok(config_json) = fs::read_to_string(config_path) {
        return serde_json::from_str(&config_json).map_err(|err| err.to_string());
    }

    let config = C::default();
    write_config(config_path, &config)?;

    Ok(config)
}

pub fn write_config<C: Serialize>(path: &Path, new_config: &C) -> Result<(), String> {
    let new_json = serde_json::to_string_pretty(new_config)
        .map_err(|err| format!("Failed to generate config: {err}"))?;

    let temp_path = path.with_added_extension("tmp");
    fs::write(&temp_path, new_json).map_err(|err| format!("Failed to write tmp config: {err}"))?;
    fs::rename(temp_path, path).map_err(|err| format!("Failed to apply config write: {err}"))?;

    Ok(())
}

pub fn verify_and_load_sounds(
    sounds: &mut Vec<Sound>,
    sounds_dir: &Path,
    max_samples: usize,
) -> (HashMap<uuid::Uuid, Clip>, usize) {
    let mut preloaded: HashMap<uuid::Uuid, Clip> = HashMap::new();
    let mut preloaded_bytes = 0;

    sounds.retain(|sound| {
        let sound_path = sounds_dir.join(format!("{}.wav", sound.uuid));
        if !sound_path.try_exists().unwrap_or(false) {
            return false;
        }

        let mut reader = hound::WavReader::open(&sound_path).unwrap();
        let samples: Vec<f32> = match reader
            .samples::<f32>()
            .take(max_samples)
            .collect::<Result<_, _>>()
        {
            Ok(val) => val,
            Err(err) => {
                preloaded.insert(
                    sound.uuid.clone(),
                    Clip::NotLoaded {
                        error: format!("Failed to preload: {}", err),
                        path: sound_path,
                    },
                );
                return true;
            }
        };

        preloaded_bytes += max_samples.min(reader.len() as usize) * std::mem::size_of::<f32>();

        let volume = sound.volume.min(crate::volume::MAX_VOLUME);

        preloaded.insert(
            sound.uuid.clone(),
            if samples.len() >= max_samples {
                Clip::Partial {
                    head: samples,
                    path: sound_path,
                    full_amount: reader.len() as usize,
                    volume,
                }
            } else {
                Clip::Preloaded { samples, volume }
            },
        );

        true
    });

    (preloaded, preloaded_bytes)
}
