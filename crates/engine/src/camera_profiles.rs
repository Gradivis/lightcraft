//! Camera colour profiles of our own, pooled from many photos of one camera model.
//!
//! A raw file without colour matrices (Sony ARW, Nikon NEF, Fujifilm RAF, Canon CRW) gets its look fitted to its own embedded camera
//! JPEG (`camera_preview`), but one photo shows too little of some colours: a lime shirt covering a
//! few dozen proxy pixels next to a hillside of foliage at the same hue. `lightcraft-cli calibrate`
//! pools the colour pairs of many photos per model and fits one matrix and hue/saturation/value
//! table; photos of that model then only fit their tone and chroma curves.
//!
//! Profiles are JSON files (`<model>.json`) in [`dir`]: `LIGHTCRAFT_CAMERA_PROFILES`, else
//! `<config>/camera-profiles`; a local profile replaces the one built in ([`BUNDLED`], from
//! `assets/camera-profiles/`). They are read once per process for the folder they are looked up
//! in; a damaged or hostile file is ignored with a warning. They hold aggregate colour statistics
//! only, never image content.
use lightcraft_color::Mat3;
use lightcraft_pipeline::tone::CameraTone;
use lightcraft_raw::profile::HsvTable;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;
use web_time::Instant;

/// Format version of the profile files.
const VERSION: u32 = 1;
/// Largest profile file read (a 5 × 72 × 5 table is ~60 KB of JSON).
const MAX_FILE: u64 = 4 << 20;

/// Profiles built into LightCraft (`assets/camera-profiles/`, see `assets/ATTRIBUTION.md`):
/// `(model, JSON)`.
pub const BUNDLED: &[(&str, &str)] = &[
    ("Canon EOS D60", include_str!("../../../assets/camera-profiles/Canon_EOS_D60.json")),
    ("ILCA-99M2", include_str!("../../../assets/camera-profiles/ILCA-99M2.json")),
    ("ILCE-7CR", include_str!("../../../assets/camera-profiles/ILCE-7CR.json")),
    ("ILCE-7M4", include_str!("../../../assets/camera-profiles/ILCE-7M4.json")),
    ("ILCE-7RM5", include_str!("../../../assets/camera-profiles/ILCE-7RM5.json")),
    ("NIKON D5300", include_str!("../../../assets/camera-profiles/NIKON_D5300.json")),
    ("NIKON D750", include_str!("../../../assets/camera-profiles/NIKON_D750.json")),
    ("NIKON D780", include_str!("../../../assets/camera-profiles/NIKON_D780.json")),
    ("NIKON D90", include_str!("../../../assets/camera-profiles/NIKON_D90.json")),
    ("NIKON Z 6_2", include_str!("../../../assets/camera-profiles/NIKON_Z_6_2.json")),
    ("NIKON Z 8", include_str!("../../../assets/camera-profiles/NIKON_Z_8.json")),
    ("X-H2S", include_str!("../../../assets/camera-profiles/X-H2S.json")),
    ("X-T4", include_str!("../../../assets/camera-profiles/X-T4.json")),
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CameraProfile {
    pub version: u32,
    /// The camera model as the files report it (Exif `Model`), e.g. `ILCE-7M4`.
    pub model: String,
    /// Photos and colour pairs the profile was fitted on.
    pub files: usize,
    pub samples: usize,
    /// White-balanced camera RGB (with the baseline exposure) → linear Rec.2020, rows.
    matrix: [[f64; 3]; 3],
    /// Hue/saturation/value correction after `matrix` (linear ProPhoto RGB).
    pub hue_sat: Option<HsvTable>,
    /// The camera's tone curve pooled over the photos (scene luminance after `matrix` → the camera JPEG's): a photo
    /// follows it past what its own JPEG shows, and takes it whole when its JPEG teaches no curve. Absent in profiles
    /// fitted before it existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<CameraTone>,
    /// CP2 (LightTable fork, temporary): 1, the look photos from before process V1004 keep (left out of the file); 2,
    /// a profile whose matrix comes from the camera's measured spectral sensitivities ([`Pool::fit`]), which photos on
    /// V1004 and later take when their model has one ([`get_for`]).
    #[serde(default = "first_generation", skip_serializing_if = "is_first_generation")]
    pub generation: u32,
}

fn first_generation() -> u32 {
    1
}

fn is_first_generation(generation: &u32) -> bool {
    *generation == 1
}

impl CameraProfile {
    pub fn new(model: &str, files: usize, samples: usize, matrix: Mat3, hue_sat: Option<HsvTable>) -> CameraProfile {
        CameraProfile { version: VERSION, model: model.to_owned(), files, samples, matrix: matrix.0, hue_sat, tone: None, generation: 1 }
    }

    /// The profile with its pooled tone curve.
    pub fn with_tone(self, tone: Option<CameraTone>) -> CameraProfile {
        CameraProfile { tone, ..self }
    }

    pub fn matrix(&self) -> Mat3 {
        Mat3(self.matrix)
    }

    /// Whether the data is usable (bounded matrix that a fit would keep, table shape matching its
    /// data). A profile saved before the fit refused implausible matrices (#3973) may hold one.
    fn valid(&self) -> bool {
        let matrix = self.matrix.iter().flatten().all(|v| v.is_finite() && v.abs() < 8.0)
            && Mat3(self.matrix).inverse().is_some()
            && crate::camera_preview::plausible_matrix(&Mat3(self.matrix));
        let table = self.hue_sat.as_ref().is_none_or(|t| {
            let dims = (1..=4096).contains(&t.hue_divisions) && (2..=4096).contains(&t.sat_divisions) && (1..=4096).contains(&t.val_divisions);
            let len = t.hue_divisions.checked_mul(t.sat_divisions).and_then(|n| n.checked_mul(t.val_divisions));
            dims && len == Some(t.data.len()) && t.data.iter().flatten().all(|v| v.is_finite()) && t.data.iter().all(|e| e[1] >= 0.0 && e[2] >= 0.0)
        });
        self.version == VERSION && !self.model.is_empty() && matrix && table && (1..=2).contains(&self.generation)
    }
}

/// LightCraft's configuration folder (settings, GPU marker, camera profiles); one helper for the app.
pub use crate::config::config_dir;

/// Where camera profiles are read from and written to.
pub fn dir() -> Option<PathBuf> {
    std::env::var_os("LIGHTCRAFT_CAMERA_PROFILES").map(PathBuf::from).or_else(|| config_dir().map(|d| d.join("camera-profiles")))
}

/// File name of `model`'s profile: letters, digits, `-` and `_` kept, anything else `_`.
pub fn file_name(model: &str) -> String {
    let name: String = model.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    format!("{name}.json")
}

/// Read and validate a profile file.
pub fn load(path: &Path) -> Result<CameraProfile, String> {
    let size = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?.len();
    if size > MAX_FILE {
        return Err(format!("{}: {size} bytes is too large for a camera profile", path.display()));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse(&bytes, &path.display().to_string())
}

/// Parse and validate a profile's JSON (`origin` names it in errors).
fn parse(json: &[u8], origin: &str) -> Result<CameraProfile, String> {
    let profile: CameraProfile = serde_json::from_slice(json).map_err(|e| format!("{origin}: {e}"))?;
    if !profile.valid() {
        return Err(format!("{origin}: not a usable camera profile (version {}, model {:?})", profile.version, profile.model));
    }
    Ok(profile)
}

/// Model spelling with case and spacing folded away, for matching EXIF variants.
fn normalized_model(model: &str) -> String {
    model.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()
}

/// EXIF spellings that differ by more than case and spacing, as `(spelling, bundled model)`.
const ALIASES: &[(&str, &str)] = &[
    ("NIKON Z8", "NIKON Z 8"),
    ("NIKON Z 6-2", "NIKON Z 6_2"),
    ("NIKON Z 6 2", "NIKON Z 6_2"),
    ("Nikon Z8", "NIKON Z 8"),
    ("Nikon Z 6-2", "NIKON Z 6_2"),
    ("Nikon Z 6 2", "NIKON Z 6_2"),
];

/// Normalize a model name for local profile lookup (case, whitespace, and separator folding).
fn normalize_for_lookup(model: &str) -> String {
    normalized_model(model).replace(['-', ' '], "_")
}

/// Normalize a model name for local profile matching: [`ALIASES`] applied as for bundled
/// profiles, then case, whitespace and separators folded to `_`, so a profile saved under one
/// spelling ("NIKON Z8", `NIKON_Z8.json`) is found by another ("NIKON Z 8").
fn normalize_for_local_match(model: &str) -> String {
    let folded = normalize_for_lookup(model);
    ALIASES.iter().find(|(spelling, _)| normalize_for_lookup(spelling) == folded).map_or(folded, |(_, canonical)| normalize_for_lookup(canonical))
}

/// Resolve an EXIF model spelling to the canonical model spelling using
/// [`ALIASES`], so spellings that differ by more than case and spacing
/// (for example "NIKON Z8" versus "NIKON Z 8") match the same profile.
fn canonical_model(model: &str) -> &str {
    let needle = normalized_model(model);
    ALIASES.iter().find(|(spelling, _)| normalized_model(spelling) == needle).map_or(model, |(_, canonical)| *canonical)
}

/// The built-in profile for `model`, if any.
fn bundled(model: &str) -> Option<CameraProfile> {
    let needle = normalized_model(model);
    let needle =
        ALIASES.iter().find(|(spelling, _)| normalized_model(spelling) == needle).map_or(needle, |(_, canonical)| normalized_model(canonical));
    let (_, json) = BUNDLED.iter().find(|(m, _)| normalized_model(m) == needle)?;
    parse(json.as_bytes(), &format!("built-in profile {model}")).inspect_err(|e| eprintln!("lightcraft: ignoring camera profile {e}")).ok()
}

/// Write `profile` to `dir` (created if needed) as `<model>.json`, a second-generation one as `<model>-gen2.json`
/// (beside the first, which older photos keep); returns the path.
pub fn save(profile: &CameraProfile, dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let name = file_name(&profile.model);
    let name = if profile.generation == 1 { name } else { name.replace(".json", &format!("-gen{}.json", profile.generation)) };
    let path = dir.join(name);
    let json = serde_json::to_vec_pretty(profile).map_err(|e| e.to_string())?;
    // a fresh temp file renamed over the profile: never a fixed `.tmp` name, which a planted link
    // would have written through
    lightcraft_catalog::safe_file::write_atomic(&path, &json).map_err(|e| format!("{}: {e}", path.display()))?;
    // Drop any cached lookup for this model: an earlier miss must not hide the profile just saved.
    // Other spellings of the model map to the same file (`Foo Bar` and `Foo_Bar`), so drop those too.
    // Lock order is cache, then CACHE_KEY, as in cache_key(). Both are held while the key is refreshed,
    // so a concurrent lookup or render cannot pair the new profile with the old key.
    let mut cache_guard = cache().lock().unwrap_or_else(PoisonError::into_inner);
    cache_guard.retain(|key, _| normalize_for_local_match(&key.1) != normalize_for_local_match(&profile.model));
    let mut key_guard = key_lock().lock().unwrap_or_else(PoisonError::into_inner);
    // The global key always describes dir(), not the directory this save wrote to.
    let global = crate::camera_profiles::dir();
    let fresh = cache_key_for(global.as_deref());
    // If the global key changed (e.g. an external tool added another profile), clear all cached
    // lookups so they are refreshed on next access.
    if key_guard.as_ref().map(|s| s.key) != Some(fresh) {
        cache_guard.clear();
    }
    *key_guard = Some(KeyState { key: fresh, dir: global, scanned: Instant::now() });
    Ok(path)
}

/// Profiles already read, per folder they were read from, model and generation: a lookup pointed at another
/// folder (a test's temporary directory) must not return the profile read from this one.
type Cache = HashMap<(Option<PathBuf>, String, u32), Option<Arc<CameraProfile>>>;

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The profile for camera `model`: from [`dir`], else built in; read once per process.
pub fn get(model: &str) -> Option<Arc<CameraProfile>> {
    get_for(model, false)
}

/// CP2 (LightTable fork, temporary): [`get`] for a photo whose process takes the second-generation look (`gen2`,
/// `DevelopSettings::camera_look_gen2`): the model's second-generation profile, else its first, as for older photos.
pub fn get_for(model: &str, gen2: bool) -> Option<Arc<CameraProfile>> {
    let directory = dir();
    let second = if gen2 { get_from(model, directory.as_deref(), 2) } else { None };
    second.or_else(|| get_from(model, directory.as_deref(), 1))
}

/// The profile for camera `model` read from `directory`, else built in; read once per process for
/// that folder.
///
/// `directory` is the profile folder to search for a local profile; [`dir`] resolves it from
/// [`LIGHTCRAFT_CAMERA_PROFILES`] or the config folder. Separating it lets tests point the lookup
/// at a temporary directory without changing process environment variables.
fn get_from(model: &str, directory: Option<&Path>, generation: u32) -> Option<Arc<CameraProfile>> {
    let model = model.trim();
    if model.is_empty() {
        return None;
    }
    // EXIF spellings that differ by more than case and spacing (for example
    // "NIKON Z8") resolve to the canonical model ("NIKON Z 8") before the
    // local lookup, and the profile's own model is compared through the same
    // aliases, so a local profile saved under either spelling is found
    // instead of falling back to the bundled profile.
    let model = canonical_model(model);
    let key = (directory.map(Path::to_path_buf), model.to_owned(), generation);

    // Refresh the cache key to detect external profile additions/removals before consulting the cache.
    cache_key_at(directory, Instant::now());
    let mut cache = cache().lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(hit) = cache.get(&key) {
        return hit.clone();
    }
    // Scan the directory for a local profile. Candidates are regular .json files
    // ranked so a normalized stem match (case, whitespace and separator folding)
    // beats a model-name match; within a rank the sorted path order decides.
    // Selection therefore never depends on read_dir iteration order, and only
    // regular files are loaded, so a FIFO or directory named like a profile
    // cannot block while the cache mutex is held.
    let profile = {
        let needle = normalize_for_local_match(model);
        directory.and_then(|d| {
            let mut entries: Vec<_> = std::fs::read_dir(d).ok()?.flatten().collect();
            entries.sort_by_key(|e| e.path());
            let mut ranked: Vec<(u8, PathBuf)> = Vec::new();
            for e in &entries {
                let path = e.path();
                if path.extension().is_none_or(|x| x != "json") || !path.is_file() {
                    continue;
                }
                let rank = if path.file_stem().is_some_and(|s| normalize_for_local_match(&s.to_string_lossy()) == needle) { 1 } else { 2 };
                ranked.push((rank, path));
            }
            ranked.sort();
            for (_, path) in ranked {
                if let Some(p) = load(&path).ok().filter(|p| normalize_for_local_match(&p.model) == needle && p.generation == generation) {
                    return Some(Arc::new(p));
                }
            }
            None
        })
    };
    let profile = profile.or_else(|| bundled(model).filter(|p| p.generation == generation).map(Arc::new));
    cache.insert(key, profile.clone());
    profile
}

/// How often the profiles folder is scanned again for [`cache_key`].
const RESCAN_EVERY: Duration = Duration::from_secs(1);

/// The render cache key last computed: the folder it describes, the key and when it was scanned.
struct KeyState {
    key: u64,
    dir: Option<PathBuf>,
    scanned: Instant,
}

static CACHE_KEY: OnceLock<Mutex<Option<KeyState>>> = OnceLock::new();

fn key_lock() -> &'static Mutex<Option<KeyState>> {
    CACHE_KEY.get_or_init(Default::default)
}

/// Identity of the camera profiles and of the currently loaded lens database: part of the render
/// cache keys, so thumbnails rendered before a profile existed or before a lens reload are not reused
/// after. The profiles folder is scanned at most once per [`RESCAN_EVERY`], so a grid of thumbnails
/// does not rescan it per photo. A lens reload changes only the lens part of the key.
pub fn cache_key() -> u64 {
    cache_key_with_lens(cache_key_at(dir().as_deref(), Instant::now()), crate::lens_profiles::cache_key())
}

/// [`cache_key`] for `directory` as of `now`.
fn cache_key_at(directory: Option<&Path>, now: Instant) -> u64 {
    // Fast path: check if we can reuse the cached key without taking both locks.
    if let Some(state) = key_lock().lock().unwrap_or_else(PoisonError::into_inner).as_ref()
        && state.dir.as_deref() == directory
        && now.saturating_duration_since(state.scanned) < RESCAN_EVERY
    {
        return state.key;
    }
    // Lock order is cache, then CACHE_KEY, as in save(). The scan runs under both locks, so a save()
    // cannot land between the scan and the publishing of its result.
    let mut cache_guard = cache().lock().unwrap_or_else(PoisonError::into_inner);
    let mut guard = key_lock().lock().unwrap_or_else(PoisonError::into_inner);
    // Re-check under the locks: another caller may have refreshed the key while we waited.
    if let Some(state) = guard.as_ref()
        && state.dir.as_deref() == directory
        && now.saturating_duration_since(state.scanned) < RESCAN_EVERY
    {
        return state.key;
    }
    let fresh = cache_key_for(directory);
    if guard.as_ref().map(|s| s.key) != Some(fresh) {
        // The profile set changed outside save(): drop cached lookups (including
        // misses) so a profile added externally is found, not hidden by an old miss.
        cache_guard.clear();
    }
    *guard = Some(KeyState { key: fresh, dir: directory.map(Path::to_path_buf), scanned: now });
    fresh
}

/// Digest of the built-in profiles, computed once per process.
fn bundled_key() -> u64 {
    static KEY: OnceLock<u64> = OnceLock::new();
    *KEY.get_or_init(|| {
        let mut h = lightcraft_preview::Hasher128::new();
        for (model, json) in BUNDLED {
            h.str(model).str(json);
        }
        h.finish().0 as u64
    })
}

fn cache_key_with_lens(profile_key: u64, lens_key: u64) -> u64 {
    lightcraft_preview::Hasher128::new().str("camera-profiles-with-lens-v2").u64(profile_key).u64(lens_key).finish().0 as u64
}

fn cache_key_for(directory: Option<&Path>) -> u64 {
    let entries = directory.and_then(|d| std::fs::read_dir(d).ok());
    let mut files: Vec<(String, u64, std::time::Duration)> = entries
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
            Some((e.file_name().to_string_lossy().into_owned(), meta.len(), modified))
        })
        .collect();
    files.sort();
    let mut h = lightcraft_preview::Hasher128::new();
    for (name, len, modified) in &files {
        h.str(name).u64(*len).u64(modified.as_secs()).u64(u64::from(modified.subsec_nanos()));
    }
    h.u64(bundled_key());
    h.finish().0 as u64
}

/// CP2: white-balanced camera RGB → linear Rec.2020 from `model`'s measured matrices (`lightcraft_raw::spectral`), its
/// daylight forward matrix adapted from D50 by Bradford: white stays white. `None` for a model without them.
fn spectral_matrix(model: &str) -> Option<Mat3> {
    use lightcraft_color::{D50, D65, REC2020, bradford};
    let camera = lightcraft_raw::spectral::find(None, model)?;
    Some(REC2020.from_xyz().mul(&bradford(D50, D65)).mul(&camera.forward_matrix[1]))
}

/// Most a second-generation table's saturation scale may change per 5° of hue around skin and warm skies
/// ([`crate::camera_preview::skin_hue_step`]).
const MAX_SKIN_STEP: f32 = 0.12;

/// CP2: a freshly fitted second-generation `profile`, or why it is refused: its table splits skin hues, so smooth skin
/// and sunset skies would come out speckled red.
fn without_skin_step(profile: CameraProfile) -> Result<CameraProfile, String> {
    match profile.hue_sat.as_ref().map(crate::camera_preview::skin_hue_step) {
        Some((step, hue)) if step > MAX_SKIN_STEP => {
            Err(format!("{}: the saturation changes by {step:.3} over 5° of hue at {hue:.0}° (at most {MAX_SKIN_STEP})", profile.model))
        }
        _ => Ok(profile),
    }
}

/// Per camera model: the photos read and their pooled colour pairs and tone samples.
#[derive(Default)]
pub struct Pool {
    models: HashMap<String, Model>,
}

#[derive(Default)]
struct Model {
    /// Photos that gave colour pairs (the colour fit's photo count).
    files: usize,
    /// Photos that gave tone samples only (too dark or colourless for colour pairs).
    tone_files: usize,
    pairs: Vec<([f64; 3], [f64; 3])>,
    tone: Vec<([f64; 3], f64)>,
}

/// What [`Pool::add`] took from one raw file.
#[derive(Clone, Debug, PartialEq)]
pub struct Added {
    pub model: String,
    /// Whether it gave colour pairs; `false`: tone samples only, not counted toward a profile's photos.
    pub colour: bool,
}

/// Most colour pairs (and, separately, tone samples) kept per photo, so a few busy photos can't dominate a profile.
const PAIRS_PER_FILE: usize = 4000;

/// Every `n`-th item, `n` chosen to keep at most [`PAIRS_PER_FILE`].
fn thinned<T>(items: Vec<T>) -> impl Iterator<Item = T> {
    let step = items.len().div_ceil(PAIRS_PER_FILE).max(1);
    items.into_iter().step_by(step)
}

impl Pool {
    /// Add one raw file's colour pairs and tone samples. A photo too dark or colourless for colour pairs still gives
    /// its tone samples (the shadows the pooled curve needs) without counting toward the profile's photos. `Ok(None)`
    /// when the file can't contribute (not a supported RAW without colour matrices, no usable or a black-and-white
    /// camera JPEG).
    pub fn add(&mut self, bytes: &[u8]) -> Result<Option<Added>, String> {
        let mut raw = lightcraft_raw::decode(bytes).map_err(|e| e.to_string())?;
        // colour only: geometric lens corrections would stop the sensor proxy from binning (the pairs still follow
        // the warp the camera applied to its JPEG)
        let correction = crate::camera_preview::correspondence_correction(&raw, bytes);
        let lens = crate::camera_preview::lens_geometry(&raw.opcodes.list3);
        raw.opcodes.list3.retain(|op| !op.is_lens_correction());
        let Some(model) = raw.metadata.model.as_deref().map(str::trim).filter(|m| !m.is_empty()) else { return Ok(None) };
        let Some(samples) = crate::camera_preview::profile_samples(&raw, bytes, lens.as_ref(), correction.as_ref()) else { return Ok(None) };
        let entry = self.models.entry(model.to_owned()).or_default();
        let colour = !samples.colour.is_empty();
        if colour {
            entry.files += 1;
            entry.pairs.extend(thinned(samples.colour));
        } else {
            entry.tone_files += 1;
        }
        entry.tone.extend(thinned(samples.tone));
        Ok(Some(Added { model: model.to_owned(), colour }))
    }

    /// Fit a profile per model with at least `min_files` photos.
    pub fn fit(&self, min_files: usize) -> Vec<Result<CameraProfile, String>> {
        let mut models: Vec<_> = self.models.iter().collect();
        models.sort_by(|a, b| a.0.cmp(b.0));
        models
            .into_iter()
            .filter(|(_, m)| m.files >= min_files)
            .map(|(model, m)| {
                // CP2 (LightTable fork, temporary): a model with measured spectral sensitivities takes its matrix from
                // them, and only its table and tone curve from the camera JPEGs (a second-generation profile)
                if let Some(matrix) = spectral_matrix(model) {
                    let hue_sat = crate::camera_preview::fit_hue_sat_interior(&m.pairs, &matrix);
                    let tone = crate::camera_preview::fit_profile_tone(&m.tone, &matrix);
                    return without_skin_step(CameraProfile {
                        generation: 2,
                        ..CameraProfile::new(model, m.files, m.pairs.len(), matrix, hue_sat).with_tone(tone)
                    });
                }
                let (matrix, hue_sat) = crate::camera_preview::fit_profile(&m.pairs).ok_or_else(|| format!("{model}: no usable colour fit"))?;
                let tone = crate::camera_preview::fit_profile_tone(&m.tone, &matrix);
                Ok(CameraProfile::new(model, m.files, m.pairs.len(), matrix, hue_sat).with_tone(tone))
            })
            .collect()
    }

    /// Add another pool's photos and pairs (pools filled on separate threads).
    pub fn merge(&mut self, other: Pool) {
        for (model, m) in other.models {
            let entry = self.models.entry(model).or_default();
            entry.files += m.files;
            entry.tone_files += m.tone_files;
            entry.pairs.extend(m.pairs);
            entry.tone.extend(m.tone);
        }
    }

    /// Photos read per model.
    pub fn files(&self) -> Vec<(String, usize)> {
        let mut v: Vec<_> = self.models.iter().map(|(name, m)| (name.clone(), m.files)).collect();
        v.sort();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> CameraProfile {
        let table = HsvTable { hue_divisions: 4, sat_divisions: 2, val_divisions: 1, data: vec![[5.0, 1.2, 1.0]; 8], srgb_value: false };
        CameraProfile::new("ILCE-7M4", 12, 3456, Mat3([[1.6, -0.5, -0.1], [-0.2, 1.3, -0.1], [-0.1, -0.2, 1.3]]), Some(table))
    }

    #[test]
    fn public_cache_key_includes_the_configured_lens_database() {
        const CHILD: &str = "LIGHTCRAFT_TEST_CAMERA_CACHE_KEY_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let dir = std::env::temp_dir().join(format!("lc-camera-key-wiring-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("lens.xml"),
                r#"<lensdatabase><lens><maker>Test</maker><model>18mm</model><mount>T</mount><cropfactor>1.5</cropfactor>
                <calibration><distortion model="poly3" focal="18" k1="-0.03" /></calibration></lens></lensdatabase>"#,
            )
            .unwrap();
            // The loaded snapshots and configured camera-profile folder belong to the child only.
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "camera_profiles::tests::public_cache_key_includes_the_configured_lens_database", "--nocapture"])
                .env(CHILD, "1")
                .env(crate::lens_profiles::ENV, &dir)
                .env("LIGHTCRAFT_CONFIG_DIR", &dir)
                .env("LIGHTCRAFT_CAMERA_PROFILES", &dir)
                .output()
                .unwrap();
            std::fs::remove_dir_all(&dir).unwrap();
            assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            return;
        }
        assert!(crate::lens_profiles::database().is_some(), "fixture database was loaded by the public loader");
        let lens_key = crate::lens_profiles::cache_key();
        assert_ne!(lens_key, 0);
        let directory = dir().unwrap();
        let profile = profile();
        save(&profile, &directory).unwrap();
        assert_eq!(get(&profile.model).as_deref(), Some(&profile));
        let profile_key = cache_key_for(Some(&directory));
        let first = cache_key();
        assert_eq!(first, cache_key_with_lens(profile_key, lens_key));
        assert_ne!(first, cache_key_with_lens(profile_key, 0), "public camera key must forward the loaded lens key");
        // The culling path now reuses rendered views before decoding. Their identity
        // must follow the same loaded lens snapshot as camera fitting and thumbnails.
        let mut session = crate::Session::with_demo();
        let id = session.active().unwrap();
        let view = session.loupe_job(id, 64, 64, true).unwrap();
        let (views, view_key) = view.view_cache.as_ref().unwrap();
        views.put_memory(*view_key, std::sync::Arc::new(lightcraft_raster::Rgba8::from_fn(64, 64, |_, _| [7, 19, 31, 255])));
        assert!(session.loupe_job(id, 64, 64, true).unwrap().cached_view().is_some());

        let file = directory.join("lens.xml");
        let xml = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, xml.replace("-0.03", "-0.05")).unwrap();
        assert_eq!(cache_key(), first, "unreloaded files do not change the loaded database");
        crate::lens_profiles::replaced();
        assert_ne!(cache_key(), first, "camera keys follow runtime lens replacements too");
        let new_lens_key = crate::lens_profiles::cache_key();
        assert_eq!(cache_key(), cache_key_with_lens(profile_key, new_lens_key));
        assert!(session.loupe_job(id, 64, 64, true).unwrap().cached_view().is_none(), "a view from the old snapshot is not reused");
        std::fs::write(&file, xml).unwrap();
        crate::lens_profiles::reload();
        assert_eq!(cache_key(), first, "restored semantic data restores the camera key");
        assert!(session.loupe_job(id, 64, 64, true).unwrap().cached_view().is_some(), "restoring the snapshot restores its view identity");

        // A saved profile applies at once: the lookup returns it and the camera key changes.
        let mut replacement = profile.clone();
        replacement.samples *= 100;
        save(&replacement, &directory).unwrap();
        assert_ne!(cache_key_for(Some(&directory)), profile_key, "the saved profile changes the camera profile fingerprint");
        assert_eq!(get(&profile.model).as_deref(), Some(&replacement), "a saved profile replaces the loaded one");
        assert_ne!(cache_key(), first, "a saved profile changes the camera render key");
    }

    #[test]
    fn profiles_round_trip_and_reject_bad_files() {
        let dir = std::env::temp_dir().join(format!("lc-camera-profiles-{}", std::process::id()));
        let path = save(&profile(), &dir).unwrap();
        assert_eq!(path.file_name().unwrap(), "ILCE-7M4.json");
        assert_eq!(load(&path).unwrap(), profile());
        let bad = |p: CameraProfile| {
            let path = dir.join("bad.json");
            std::fs::write(&path, serde_json::to_vec(&p).unwrap()).unwrap();
            load(&path).is_err()
        };
        let mut p = profile();
        p.matrix[0][0] = f64::NAN;
        assert!(bad(p), "non-finite matrix");
        let mut p = profile();
        p.matrix = [[0.0; 3]; 3];
        assert!(bad(p), "singular matrix");
        let mut p = profile();
        if let Some(t) = p.hue_sat.as_mut() {
            t.data.truncate(3);
        }
        assert!(bad(p), "table data doesn't match its shape");
        let mut p = profile();
        p.version = 99;
        assert!(bad(p), "unknown version");
        let mut p = profile();
        // #3973's refused fit: blue led by red and blue together, an orange turns magenta
        p.matrix[2] = [2.97, -4.50, 2.57];
        assert!(bad(p), "a matrix the fit would refuse");
        // a pooled tone curve round-trips; a broken one (knots going backwards) is a damaged file
        let toned = profile().with_tone(lightcraft_pipeline::tone::default_raw_camera_tone());
        let path = save(&toned, &dir).unwrap();
        assert_eq!(load(&path).unwrap(), toned);
        let mut json: serde_json::Value = serde_json::to_value(&toned).unwrap();
        json["tone"]["knots"][3][0] = serde_json::json!(5.0);
        std::fs::write(dir.join("bad.json"), serde_json::to_vec(&json).unwrap()).unwrap();
        assert!(load(&dir.join("bad.json")).is_err(), "invalid tone curve");
        std::fs::write(dir.join("junk.json"), b"{not json").unwrap();
        assert!(load(&dir.join("junk.json")).is_err());
        assert!(load(&dir.join("missing.json")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bundled_profiles_are_valid_and_named_after_their_model() {
        assert!(!BUNDLED.is_empty());
        for (model, json) in BUNDLED {
            let p = parse(json.as_bytes(), model).unwrap();
            assert_eq!(p.model, *model);
            assert!(p.files >= 5 && p.hue_sat.is_some(), "{model}: {} photos", p.files);
            assert_eq!(bundled(model), Some(p));
        }
        assert!(bundled("No Such Camera").is_none());
        // a model name with spaces is stored under its safe file name
        assert!(bundled("Canon EOS D60").is_some_and(|p| p.files > 1000));
        assert_eq!(file_name("Canon EOS D60"), "Canon_EOS_D60.json");
    }

    #[test]
    fn bundled_profile_matches_nikon_model_spelling_variants() {
        for (variant, canonical) in [
            ("Nikon D5300", "NIKON D5300"),
            ("Nikon  D5300", "NIKON D5300"),
            (" Nikon D5300 ", "NIKON D5300"),
            ("Nikon Z 6_2", "NIKON Z 6_2"),
            ("Nikon  Z  6_2", "NIKON Z 6_2"),
            ("Nikon Z 8", "NIKON Z 8"),
            ("Nikon  Z  8", "NIKON Z 8"),
            ("Nikon Z8", "NIKON Z 8"),
            ("NIKON Z8", "NIKON Z 8"),
            ("Nikon Z 6-2", "NIKON Z 6_2"),
            ("Nikon Z 6 2", "NIKON Z 6_2"),
        ] {
            assert!(bundled(canonical).is_some(), "the bundled {canonical:?} profile must load");
            assert_eq!(bundled(variant), bundled(canonical), "NEF spelling {variant:?} must find the bundled {canonical:?} profile");
        }
    }

    #[test]
    fn bundled_profile_matches_nikon_model_spelling_variants_review_regression_1() {
        // Regression test for:
        // 1. Model normalization only folds case/whitespace; EXIF spellings with different
        //    separators (Z8, Z 6-2, Z 6 2) need explicit aliases
        // 2. Local profile lookup uses exact string match instead of normalized matching
        // 3. Staleness test uses dynamic version derivation making it pass incorrectly if
        //    LOOK_VERSION reverts (tested in smart/tests.rs)

        // After fix: EXIF spellings with different separators should match bundled profile via ALIASES
        assert!(bundled("Nikon Z 6-2").is_some(), "Nikon Z 6-2 should match bundled NIKON Z 6_2 profile");
        assert!(bundled("Nikon Z 6 2").is_some(), "Nikon Z 6 2 should match bundled NIKON Z 6_2 profile");
        // Z8 already works via ALIASES
        assert_eq!(bundled("Nikon Z8"), bundled("NIKON Z 8"), "Nikon Z8 should continue to match via ALIASES");

        // After fix: local profile lookup should use normalized matching
        // This would make file_name consistent for variants
        // assert_eq!(file_name("Nikon Z8"), file_name("NIKON Z 8"));

        // Staleness test uses fixed version 13 (tested in smart/tests.rs)
    }

    #[test]
    fn lens_database_identity_invalidates_camera_render_cache() {
        assert_ne!(cache_key_with_lens(1234, 0), cache_key_with_lens(1234, 123));
        assert_ne!(cache_key_with_lens(1234, 123), cache_key_with_lens(1234, 456));
        assert_eq!(cache_key_with_lens(1234, 123), cache_key_with_lens(1234, 123));
    }

    #[test]
    fn same_second_profile_replacement_changes_render_cache_key() {
        let dir = std::env::temp_dir().join(format!("lc-camera-profile-cache-{}", std::process::id()));
        let mut first = profile();
        first.model = "ILCE-7CR".into();
        let path = save(&first, &dir).unwrap();
        let set_modified = |millis| {
            let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000) + std::time::Duration::from_millis(millis);
            let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            file.set_times(std::fs::FileTimes::new().set_modified(time)).unwrap();
            file.metadata().unwrap()
        };
        let before = set_modified(100);
        assert_eq!(load(&path).unwrap(), first);
        let before_key = cache_key_for(Some(&dir));

        let mut second = first;
        second.matrix[0][0] = 1.7;
        save(&second, &dir).unwrap();
        let after = set_modified(350);
        assert_eq!(load(&path).unwrap(), second);
        assert_eq!(before.len(), after.len());
        let before_time = before.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap();
        let after_time = after.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap();
        assert_eq!(before_time.as_secs(), after_time.as_secs());
        assert_ne!(before_time.subsec_nanos(), after_time.subsec_nanos());
        let after_key = cache_key_for(Some(&dir));
        let _ = std::fs::remove_dir_all(dir);

        assert_ne!(before_key, after_key, "a changed profile must not reuse the previous render cache");
    }

    #[test]
    fn saved_profile_is_found_after_earlier_miss() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
        let model = format!("TESTMISS-{}-{stamp}", std::process::id());
        let isolated = std::env::temp_dir().join(format!("lc-camera-profile-miss-{}-{stamp}", std::process::id()));
        let mut saved = profile();
        saved.model = model.clone();

        // A lookup before anything is saved caches the miss.
        assert!(get_from(&model, Some(&isolated), 1).is_none(), "no profile saved yet");

        // Saving replaces the on-disk file that the lookup reads.
        let saved_path = save(&saved, &isolated).unwrap();

        assert_eq!(get_from(&model, Some(&isolated), 1).as_deref(), Some(&saved), "a profile saved after the first lookup must be returned");
        let _ = std::fs::remove_file(saved_path);
        let _ = std::fs::remove_dir_all(&isolated);
    }

    #[test]
    fn saved_profile_is_found_after_earlier_miss_review_regression_1() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
        let alias = format!("TESTALIAS {} {stamp}", std::process::id());
        let saved_model = alias.replace(' ', "_");
        assert_eq!(file_name(&alias), file_name(&saved_model));
        cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert((None, alias.clone(), 1), None);
        let dir = std::env::temp_dir().join(format!("lc-camera-profile-alias-{}-{stamp}", std::process::id()));
        let mut saved = profile();
        saved.model = saved_model;
        save(&saved, &dir).unwrap();
        let still_cached = cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains_key(&(None, alias.clone(), 1));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!still_cached, "saving a profile must invalidate the cached miss for {alias:?}, which maps to the same file");
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_name("ILCE-7M4"), "ILCE-7M4.json");
        assert_eq!(file_name(" DSC-RX100M3 "), "DSC-RX100M3.json");
        assert_eq!(file_name("../../etc/passwd"), "______etc_passwd.json");
        assert_eq!(file_name("Ω 1/2"), "__1_2.json");
    }

    #[test]
    fn local_profile_lookup_uses_normalized_matching() {
        // Local profiles saved under one spelling should be found by another
        // spelling that normalizes to the same key.
        let dir = std::env::temp_dir().join(format!("lc-local-profile-lookup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Save a profile under the canonical spelling
        let profile = CameraProfile::new("NIKON Z 6_2", 10, 100, Mat3::IDENTITY, None);
        let path = save(&profile, &dir).unwrap();
        assert_eq!(path.file_name().unwrap(), "NIKON_Z_6_2.json");

        // Point the lookup at the temporary directory so it finds the local profile
        // instead of the bundled one.
        let found = get_from("Nikon Z 6-2", Some(&dir), 1);
        assert!(found.is_some(), "Nikon Z 6-2 should find local NIKON Z 6_2 profile");
        assert_eq!(found.as_ref().unwrap().model, "NIKON Z 6_2");
        assert_eq!(found.as_ref().unwrap().files, 10, "the local NIKON Z 6_2 profile, not the bundled one, must be used");

        let found = get_from("Nikon Z 6 2", Some(&dir), 1);
        assert!(found.is_some(), "Nikon Z 6 2 should find local NIKON Z 6_2 profile");
        assert_eq!(found.as_ref().unwrap().model, "NIKON Z 6_2");
        assert_eq!(found.as_ref().unwrap().files, 10, "the local NIKON Z 6_2 profile, not the bundled one, must be used");

        let found = get_from("NIKON Z 6-2", Some(&dir), 1);
        assert!(found.is_some(), "NIKON Z 6-2 should find local NIKON Z 6_2 profile");
        assert_eq!(found.as_ref().unwrap().model, "NIKON Z 6_2");
        assert_eq!(found.as_ref().unwrap().files, 10, "the local NIKON Z 6_2 profile, not the bundled one, must be used");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_profile_lookup_uses_normalized_matching_review_regression_1() {
        // Regression: a local NIKON Z 8 profile must be found by the EXIF
        // spelling "NIKON Z8" (alias "NIKON Z8" -> "NIKON Z 8") instead of
        // falling back to the bundled NIKON Z 8 profile.
        // The lookup is pointed at a temporary directory so the local profile
        // is visible instead of the bundled one.
        // The assertion fails until local lookup applies the same alias table
        // as bundled().
        let dir = std::env::temp_dir().join(format!("lc-local-z8-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let local = CameraProfile::new("NIKON Z 8", 1, 100, Mat3::IDENTITY, None);
        let path = save(&local, &dir).unwrap();
        assert_eq!(path.file_name().unwrap(), "NIKON_Z_8.json");

        let found = get_from("NIKON Z8", Some(&dir), 1);
        assert!(found.is_some(), "NIKON Z8 should find a NIKON Z 8 profile");
        assert_eq!(found.unwrap().files, 1, "the local NIKON Z 8 profile, not the bundled one, must be used");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_profile_saved_under_the_exif_spelling_is_found() {
        // A profile calibrated from files that report "NIKON Z8" is saved as `NIKON_Z8.json`;
        // asking for the canonical "NIKON Z 8" must find it instead of the bundled profile.
        let dir = std::env::temp_dir().join(format!("lc-local-z8-exif-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let local = CameraProfile::new("NIKON Z8", 2, 100, Mat3::IDENTITY, None);
        let path = save(&local, &dir).unwrap();
        assert_eq!(path.file_name().unwrap(), "NIKON_Z8.json");

        let found = get_from("NIKON Z 8", Some(&dir), 1).expect("a NIKON Z 8 profile");
        assert_eq!(found.files, 2, "the local NIKON Z8 profile, not the bundled NIKON Z 8 one, must be used");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pool_skips_files_that_cannot_contribute() {
        let mut pool = Pool::default();
        assert!(pool.add(b"not a raw file").is_err());
        assert!(pool.fit(1).is_empty());
        assert!(pool.files().is_empty());
    }

    #[test]
    fn local_profile_lookup_uses_normalized_matching_review_regression_2() {
        let dir = std::env::temp_dir().join(format!("lc-local-profile-review-2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // A non-regular file whose name normalizes to the lookup key. The scan must
        // skip it instead of calling `load` on it (a FIFO would block; a directory is
        // not a profile). The name contains a space so it cannot collide with the real
        // profile files on a case-insensitive file system.
        std::fs::create_dir(dir.join("NIKON D5300.json")).unwrap();

        // Two profiles whose names normalize to the same lookup key. The file names
        // differ by separator (not only case) so they stay distinct on case-insensitive
        // file systems; sorted, `nikon-d5300.json` precedes `nikon_d5300.json`.
        let first = CameraProfile::new("nikon d5300", 1, 100, Mat3::IDENTITY, None);
        save(&first, &dir).unwrap();
        let second = CameraProfile::new("nikon-d5300", 2, 100, Mat3::IDENTITY, None);
        save(&second, &dir).unwrap();

        let (tx, rx) = std::sync::mpsc::channel();
        let dir_for_lookup = dir.clone();
        std::thread::spawn(move || {
            let found = get_from("NIKON D5300", Some(&dir_for_lookup), 1);
            let _ = tx.send(found.map(|profile| profile.files));
        });

        let files = rx.recv_timeout(std::time::Duration::from_secs(1)).expect("local profile lookup blocked on a special file");
        assert_eq!(files, Some(2), "local profile selection must not depend on filesystem iteration order");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn external_profile_addition_changes_cache_key() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
        let profiles_dir = std::env::temp_dir().join(format!("lc-camera-profile-external-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&profiles_dir).unwrap();
        let now = Instant::now();
        let before = cache_key_at(Some(&profiles_dir), now);
        let mut external = profile();
        external.model = format!("TESTEXT-{}-{stamp}", std::process::id());
        let path = profiles_dir.join(file_name(&external.model));
        std::fs::write(&path, serde_json::to_vec(&external).unwrap()).unwrap();
        let after = cache_key_at(Some(&profiles_dir), now + RESCAN_EVERY);
        let _ = std::fs::remove_dir_all(&profiles_dir);
        assert_ne!(before, after, "a profile added outside save() must change the render cache key");
    }

    /// CP2: a second-generation profile lives beside the first, is found only for a photo that asks for it, and a
    /// photo that asks for it falls back to the first when its model has no second.
    #[test]
    fn second_generation_profiles_are_separate_from_the_first() {
        let dir = std::env::temp_dir().join(format!("lc-camera-gen2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = profile();
        let second = CameraProfile { generation: 2, files: 99, ..profile() };
        let path = save(&second, &dir).unwrap();
        assert_ne!(path.file_name(), save(&first, &dir).unwrap().file_name(), "the first generation's file is kept");
        assert_eq!(get_from(&first.model, Some(&dir), 1).as_deref(), Some(&first));
        assert_eq!(get_from(&first.model, Some(&dir), 2).as_deref(), Some(&second));
        assert!(serde_json::to_value(&first).unwrap().get("generation").is_none(), "a first-generation file keeps its JSON");
        let mut bad = second.clone();
        bad.generation = 3;
        std::fs::write(dir.join("bad.json"), serde_json::to_vec(&bad).unwrap()).unwrap();
        assert!(load(&dir.join("bad.json")).is_err(), "an unknown generation");
        assert!(get_from("ILCE-7M4", None, 2).is_none() && get_from("ILCE-7M4", None, 1).is_some(), "built-in profiles are first-generation");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// CP2: calibrating refuses a second-generation profile whose table jumps at skin hues (here 0.4 from 20° to 25°), and
    /// says where; a gradual table and a profile without one pass.
    #[test]
    fn calibration_refuses_a_saturation_step_at_skin_hues() {
        let with = |at_20: f32| {
            let mut data = vec![[0.0, 1.0, 1.0]; 72 * 2];
            for (h, scale) in [(1, 0.05), (2, 0.1), (3, 0.15), (4, at_20)] {
                data[h * 2 + 1][1] = 1.0 + scale;
            }
            let table = lightcraft_raw::profile::HsvTable { hue_divisions: 72, sat_divisions: 2, val_divisions: 1, data, srgb_value: true };
            CameraProfile { generation: 2, hue_sat: Some(table), ..profile() }
        };
        let refused = without_skin_step(with(0.4)).unwrap_err();
        assert!(refused.contains("0.400") && refused.contains("at 20°"), "{refused}");
        assert!(without_skin_step(with(0.11)).is_ok());
        assert!(without_skin_step(CameraProfile { generation: 2, hue_sat: None, ..profile() }).is_ok());
    }

    /// CP2: calibrating a model with measured spectral sensitivities keeps their matrix and learns the table only from
    /// camera JPEG colours inside sRGB: a JPEG that clips saturated reds onto the sRGB edge (and so reads as pulling
    /// them down) leaves no cut or turn at the table's edge, while an interior colour the JPEG shifts is learnt.
    #[test]
    fn spectral_calibration_keeps_the_measured_matrix_and_relaxes_the_edge() {
        let model = "Canon EOS 5D Mark III";
        let matrix = spectral_matrix(model).expect("a measured camera");
        assert!(matrix.apply([1.0; 3]).iter().all(|v| (v - 1.0).abs() < 1e-3), "white stays white");
        let to_camera = matrix.inverse().unwrap();
        let mut pairs = Vec::new();
        for i in 0..40_000 {
            let f = |k: u32| ((i * k) % 997) as f64 / 997.0;
            let scene = [0.02 + 0.9 * f(7), 0.02 + 0.9 * f(13), 0.02 + 0.9 * f(31)];
            let mut jpeg = scene;
            // the camera turns greens towards yellow (hue down) inside sRGB
            if scene[1] > scene[0] && scene[1] > scene[2] {
                jpeg[0] = scene[0] + 0.3 * (scene[1] - scene[0]);
            }
            // and clips everything onto the sRGB edge: what lies past it reads as desaturated
            let srgb_lin = lightcraft_color::SRGB.from_xyz().mul(&lightcraft_color::REC2020.to_xyz());
            let clipped = srgb_lin.apply(jpeg).map(|v| v.clamp(0.0, 1.0));
            let jpeg = srgb_lin.inverse().unwrap().apply(clipped).map(|v| v * 0.6);
            pairs.push((to_camera.apply(scene), jpeg));
        }
        let pool = Pool { models: HashMap::from([(model.to_owned(), Model { files: 5, tone_files: 0, pairs, tone: Vec::new() })]) };
        let fitted = pool.fit(5).remove(0).unwrap();
        assert_eq!((fitted.generation, fitted.matrix()), (2, matrix));
        let table = fitted.hue_sat.expect("a table");
        let entry = |hue: f64, sat: usize| {
            let h = (hue / 5.0).round() as usize % table.hue_divisions;
            (0..table.val_divisions).map(|v| table.data[(v * table.hue_divisions + h) * table.sat_divisions + sat]).collect::<Vec<_>>()
        };
        let red = entry(0.0, 4).into_iter().chain(entry(350.0, 4)).collect::<Vec<_>>();
        assert!(red.iter().all(|e| e[0].abs() < 1e-3 && e[1] >= 1.0 - 1e-3), "saturated red not pulled down or turned: {red:?}");
        assert!(entry(120.0, 2).iter().any(|e| e[0] < -1.0), "the interior green's shift is learnt: {:?}", entry(120.0, 2));
        assert!(
            entry(30.0, 2).iter().all(|e| e[0].abs() < 1.0 && (e[1] - 1.0).abs() < 0.05),
            "skin the JPEG leaves alone stays put: {:?}",
            entry(30.0, 2)
        );
    }
}
