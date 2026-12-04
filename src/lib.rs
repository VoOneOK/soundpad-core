use std::sync::atomic::AtomicU16;

pub mod devices;
pub mod resampler;
pub mod ring_buffers;
pub mod settings;
pub mod sound_linker;
pub mod sound_loader;
pub mod sounds;
pub mod storage;
pub mod streams;
pub mod ui;
pub mod utilities;
pub mod volume;

pub type Generation = u16;
pub type GenerationAtomic = AtomicU16;
pub const CHUNK_SIZE: usize = 512;

#[derive(Debug, Clone, Copy)]
pub struct SamplesChunk {
    pub generation: u16,
    pub len: usize,
    pub samples: [f32; CHUNK_SIZE],
}

#[derive(Debug, Clone, Copy)]
pub struct ActiveSound {
    pub uuid: uuid::Uuid,
    pub pos: usize,
}
