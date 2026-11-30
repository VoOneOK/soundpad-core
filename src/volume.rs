use std::sync::atomic::{AtomicU32, Ordering};

pub const MAX_PERCENT: u32 = 200;
pub const UNITY_PERCENT: u32 = 100;

const DB_RANGE: f32 = 50.0;

#[derive(Debug)]
pub struct Volume(AtomicU32);

impl Volume {
    pub fn new(percent: u32) -> Self {
        Self(AtomicU32::new(percent.min(MAX_PERCENT)))
    }

    pub fn set(&self, percent: u32) {
        self.0.store(percent.min(MAX_PERCENT), Ordering::Relaxed);
    }

    pub fn get(&self) -> u32 {
        self.0.load(Ordering::Relaxed)
    }

    pub fn gain(&self) -> f32 {
        match self.get() {
            0 => 0.0,
            percent => {
                let percent = percent as f32 / UNITY_PERCENT as f32;

                if percent <= 1.0 {
                    10f32.powf((percent - 1.0) * DB_RANGE / 20.0)
                } else {
                    percent
                }
            }
        }
    }
}
