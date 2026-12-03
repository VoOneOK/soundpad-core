use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SoundpadSettings {
    #[serde(default)]
    pub buffers: BuffersSettings,
    #[serde(default)]
    pub mic_resampler: MicResamplerSettings,
    #[serde(default)]
    pub clips_resampler: ClipsResamplerSettings,
    #[serde(default)]
    pub sound_loader: SoundLoaderSettings,
    #[serde(default)]
    pub sound_linker: SoundLinkerSettings,
    #[serde(default)]
    pub storage_settings: StorageSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BuffersSettings {
    /// Input ring buffer length in seconds (0.2 for 200 ms)
    pub input_sec: f64,
    /// Output ring buffer length in seconds (0.2 for 200 ms)
    pub output_sec: f64,
    /// All clip samples buffers' length in seconds (0.2 for 200 ms)
    pub clips_sec: f64,
}

impl Default for BuffersSettings {
    fn default() -> Self {
        Self {
            input_sec: 0.2,
            output_sec: 0.2,
            clips_sec: 2.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MicResamplerSettings {
    /// Samples to collect and process by rubato at a time
    pub chunk_size: usize,
    /// Delay to let input buffer fill before any resampling
    pub start_delay_ms: u64,
    /// Delay before retrying to get samples if currently not enough
    pub input_poll_ms: u64,
}

impl Default for MicResamplerSettings {
    fn default() -> Self {
        Self {
            chunk_size: 2024,
            start_delay_ms: 100,
            input_poll_ms: 1,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipsResamplerSettings {
    /// Samples to collect and process by rubato at a time
    pub chunk_size: usize,
    /// What to assume when unknown how full buffer is
    pub unknown_buffer_fullness: f64,
    /// Delay to let input buffer fill before any resampling
    pub start_delay_ms: u64,
    /// How often to check if new sound started playing when idle
    pub clip_poll_ms: u64,
}

impl Default for ClipsResamplerSettings {
    fn default() -> Self {
        Self {
            chunk_size: 2024,
            unknown_buffer_fullness: 0.0,
            start_delay_ms: 100,
            clip_poll_ms: 200,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundLoaderSettings {
    /// How often to check if new sound started playing when idle
    pub clip_poll_ms: u64,
    /// How often to check if new samples needed when not idle
    pub read_poll_ms: u64,
}

impl Default for SoundLoaderSettings {
    fn default() -> Self {
        Self {
            clip_poll_ms: 200,
            read_poll_ms: 150,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundLinkerSettings {
    /// Buffer fullness below which a buffer is considered starving
    pub low_fullness: f64,
    /// Buffer fullness above which a buffer is considered nearly full
    pub high_fullness: f64,
    /// How long a buffer may stay nearly full before treated as stalled
    pub max_stall_time_ms: u64,
    /// Delay between linker iterations when both buffers are nearly full
    pub critical_full_buffer_delay_ms: u64,
    /// Delay between linker iterations when a buffer is nearly full
    pub full_buffer_delay_ms: u64,
    /// Delay between linker iterations when there is no sound to link
    pub empty_buffer_delay_ms: u64,
}

impl Default for SoundLinkerSettings {
    fn default() -> Self {
        Self {
            low_fullness: 0.15,
            high_fullness: 0.9,
            max_stall_time_ms: 1000,
            critical_full_buffer_delay_ms: 10,
            full_buffer_delay_ms: 50,
            empty_buffer_delay_ms: 50,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageSettings {
    /// Channels amount of stored wav sounds
    pub sounds_channels: u32,
    /// Rate of stored wav sounds
    pub sounds_rate: u64,
    /// Preloaded head size of each sound in MiB, the rest streams from disk
    pub max_preload_size_mb: usize,
}

impl Default for StorageSettings {
    fn default() -> Self {
        Self {
            sounds_channels: 2,
            sounds_rate: 48000,
            max_preload_size_mb: 2,
        }
    }
}
