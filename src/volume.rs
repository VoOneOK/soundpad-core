use std::sync::atomic::{AtomicU32, Ordering};

pub const MAX_PERCENT: u32 = 200;
pub const UNITY_PERCENT: u32 = 100;

const DB_RANGE: f32 = 50.0;
const BOOST_DB_RANGE: f32 = 6.0;

/// Volume knob shared between the ui and audio threads, 0 - 200.
///
/// Same scale as Discord's `perceptual` (github.com/discord/perceptual):
/// below 100 every 10 units of the knob are 5 dB (50 dB range total),
/// above 100 the boost is linear in dB up to +6 dB at 200, 0 mutes.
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

                let db = if percent > 1.0 {
                    (percent - 1.0) * BOOST_DB_RANGE
                } else {
                    percent * DB_RANGE - DB_RANGE
                };

                10f32.powf(db / 20.0)
            }
        }
    }
}
