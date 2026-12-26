//! The whole-frame noise measurements of a view's recent renders.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use lightcraft_raster::Rgb32f;

use crate::nrc_joint::JointNoise;
use crate::{Plan, SourceInfo};

/// Measurements of each kind kept, over all photos and output sizes (a few dozen bytes each).
const CAPACITY: usize = 8;

/// The noise of whole frames ([`crate::colour_noise`], [`crate::black_noise`]) as measured for one window or size of
/// them, reused by every other window of the same frame: a pan renders new pixels, but the frame's noise stays what it
/// is. Belongs to the photo, unlike the stages of a render, which belong to one window.
#[derive(Default)]
pub struct NoiseMemo {
    colour: Kept<Option<JointNoise>>,
    black: Kept<Option<f32>>,
    measured: AtomicU64,
}

impl NoiseMemo {
    /// [`crate::colour_noise`], measured only when [`Plan::noise_key`] is new for this source.
    pub fn colour_noise(&self, src: &Arc<Rgb32f>, info: &SourceInfo, p: &Plan<'_>) -> Option<JointNoise> {
        // (a small frame rendered whole is measured on its own image, not on the frame a window of it left here)
        if !crate::measures_colour_noise(p) {
            return None;
        }
        self.colour.get_or(src, p.noise_key, || self.count(crate::colour_noise(src, info, p)))
    }

    /// [`crate::black_noise`], measured only when [`Plan::black_key`] is new for this source.
    pub fn black_noise(&self, src: &Arc<Rgb32f>, info: &SourceInfo, p: &Plan<'_>) -> Option<f32> {
        if !crate::measures_black_noise(p) {
            return None;
        }
        self.black.get_or(src, p.black_key, || self.count(crate::black_noise(src, info, p)))
    }

    fn count<T>(&self, measured: T) -> T {
        self.measured.fetch_add(1, Ordering::Relaxed);
        measured
    }

    /// How many measurements were made so far (a diagnostic).
    pub fn measured(&self) -> u64 {
        self.measured.load(Ordering::Relaxed)
    }

    /// Drop every measurement.
    pub fn clear(&self) {
        self.colour.lock().clear();
        self.black.lock().clear();
    }
}

/// The last [`CAPACITY`] values by source and key, the one used last at the end.
struct Kept<T>(Mutex<Vec<(Weak<Rgb32f>, u64, T)>>);

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Kept(Mutex::new(Vec::new()))
    }
}

impl<T: Copy> Kept<T> {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<(Weak<Rgb32f>, u64, T)>> {
        let mut v = self.0.lock().unwrap_or_else(|e| e.into_inner());
        v.retain(|e| e.0.strong_count() > 0); // values of a freed source can never hit
        v
    }

    fn get_or(&self, src: &Arc<Rgb32f>, key: u64, measure: impl FnOnce() -> T) -> T {
        let place = |v: &[(Weak<Rgb32f>, u64, T)]| v.iter().position(|e| e.1 == key && std::ptr::eq(e.0.as_ptr(), Arc::as_ptr(src)));
        let held = {
            let v = self.lock();
            place(&v).map(|i| v[i].2)
        };
        // (not under the lock: a render of another photo need not wait for this measurement)
        let value = held.unwrap_or_else(measure);
        let mut v = self.lock();
        if let Some(i) = place(&v) {
            v.remove(i);
        }
        v.push((Arc::downgrade(src), key, value));
        if v.len() > CAPACITY {
            v.remove(0);
        }
        value
    }
}
