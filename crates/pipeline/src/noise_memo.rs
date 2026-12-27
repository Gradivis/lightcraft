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
///
/// Also keeps the tiles of the last frame as sampled, before the white balance and the noise reduction they are measured
/// after: a drag of either measures again at every step, on the same samples (27 MB for a frame on the grid of tiles).
/// Only from the second measurement of a frame: one measured once (a photo looked at, a step of a crop) copies nothing.
pub struct NoiseMemo {
    colour: Kept<Option<JointNoise>>,
    black: Kept<Option<f32>>,
    /// `None`: this frame was measured, once.
    tiles: Kept<Option<Arc<Vec<Rgb32f>>>>,
    measured: AtomicU64,
    sampled: AtomicU64,
}

impl Default for NoiseMemo {
    fn default() -> Self {
        NoiseMemo {
            colour: Kept::new(CAPACITY),
            black: Kept::new(CAPACITY),
            tiles: Kept::new(1),
            measured: AtomicU64::new(0),
            sampled: AtomicU64::new(0),
        }
    }
}

impl NoiseMemo {
    /// [`crate::colour_noise`], measured only when [`Plan::noise_key`] is new for this source.
    pub fn colour_noise(&self, src: &Arc<Rgb32f>, info: &SourceInfo, p: &Plan<'_>) -> Option<JointNoise> {
        // (a small frame rendered whole is measured on its own image, not on the frame a window of it left here)
        if !crate::measures_colour_noise(p) {
            return None;
        }
        self.colour.get_or(src, p.noise_key, || self.count(Some(crate::colour_noise_of(self.tiles(src, p), info, p))))
    }

    /// [`crate::black_noise`], measured only when [`Plan::black_key`] is new for this source.
    pub fn black_noise(&self, src: &Arc<Rgb32f>, info: &SourceInfo, p: &Plan<'_>) -> Option<f32> {
        if !crate::measures_black_noise(p) {
            return None;
        }
        self.black.get_or(src, p.black_key, || self.count(crate::black_noise_of(self.tiles(src, p), info, p)))
    }

    /// [`crate::noise_tiles`] of the frame, which is all they are sampled by, or a copy of those kept.
    fn tiles(&self, src: &Arc<Rgb32f>, p: &Plan<'_>) -> Vec<Rgb32f> {
        let key = crate::hash_of(format!("{:?}", p.full));
        let seen = self.tiles.find(src, key);
        if let Some(Some(kept)) = seen {
            return kept.to_vec();
        }
        self.sampled.fetch_add(1, Ordering::Relaxed);
        let tiles = crate::noise_tiles(src, p);
        self.tiles.put(src, key, seen.map(|_| Arc::new(tiles.clone())));
        tiles
    }

    fn count<T>(&self, measured: T) -> T {
        self.measured.fetch_add(1, Ordering::Relaxed);
        measured
    }

    /// How many measurements were made so far (a diagnostic).
    pub fn measured(&self) -> u64 {
        self.measured.load(Ordering::Relaxed)
    }

    /// How many times the tiles of a frame were sampled so far (a diagnostic).
    pub fn sampled(&self) -> u64 {
        self.sampled.load(Ordering::Relaxed)
    }

    /// Bytes of the tiles held.
    pub fn bytes(&self) -> usize {
        self.tiles.lock().iter().filter_map(|e| e.2.as_ref()).flat_map(|t| t.iter()).map(|t| t.data.len() * std::mem::size_of::<[f32; 3]>()).sum()
    }

    /// Drop every measurement, and the tiles.
    pub fn clear(&self) {
        self.colour.lock().clear();
        self.black.lock().clear();
        self.tiles.lock().clear();
    }
}

/// The last `capacity` values by source and key, the one used last at the end.
struct Kept<T> {
    values: Mutex<Vec<(Weak<Rgb32f>, u64, T)>>,
    capacity: usize,
}

impl<T: Clone> Kept<T> {
    fn new(capacity: usize) -> Self {
        Kept { values: Mutex::new(Vec::new()), capacity }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<(Weak<Rgb32f>, u64, T)>> {
        let mut v = self.values.lock().unwrap_or_else(|e| e.into_inner());
        v.retain(|e| e.0.strong_count() > 0); // values of a freed source can never hit
        v
    }

    fn place(v: &[(Weak<Rgb32f>, u64, T)], src: &Arc<Rgb32f>, key: u64) -> Option<usize> {
        v.iter().position(|e| e.1 == key && std::ptr::eq(e.0.as_ptr(), Arc::as_ptr(src)))
    }

    fn find(&self, src: &Arc<Rgb32f>, key: u64) -> Option<T> {
        let v = self.lock();
        Self::place(&v, src, key).map(|i| v[i].2.clone())
    }

    fn put(&self, src: &Arc<Rgb32f>, key: u64, value: T) {
        let mut v = self.lock();
        if let Some(i) = Self::place(&v, src, key) {
            v.remove(i);
        }
        v.push((Arc::downgrade(src), key, value));
        if v.len() > self.capacity {
            v.remove(0);
        }
    }

    fn get_or(&self, src: &Arc<Rgb32f>, key: u64, measure: impl FnOnce() -> T) -> T {
        // (not under the lock: a render of another photo need not wait for this measurement)
        let value = self.find(src, key).unwrap_or_else(measure);
        self.put(src, key, value.clone());
        value
    }
}
