// SPDX-License-Identifier: GPL-3.0-only

//! ICC profiles of SDR outputs.
//!
//! `icc_outputs` (in `com.system76.CosmicComp`) names a profile file per
//! display, keyed like `hdr_outputs`. An output that has a usable profile and
//! is not in HDR mode is drawn the way an HDR output is — into the half-float
//! intermediate and from there through the output shader — and the shader
//! converts for the display the profile describes: to its primaries, through
//! its tone curves backwards, through its calibration (`vcgt`).
//!
//! Only matrix profiles are taken (three colorants, three curves), which is
//! what a display profile is unless it was made as a LUT profile on purpose;
//! those are refused, and the reason is reported with the `hdr_state` key.
//!
//! A file is read when the config names it for the first time and not again:
//! whoever replaces a profile gives the new one another name (`cosmic-hdr
//! profile` copies the file to a name with its checksum in it).

use std::{
    collections::HashMap,
    fs::File,
    io::Read,
    sync::{
        Arc, LazyLock, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

use cosmic_comp_color::{
    description::ImageDescription,
    icc::{IccProfile, MAX_PROFILE_SIZE},
    pipeline::IccEncode,
    primaries::{BT709, Chromaticities},
};
use cosmic_comp_config::IccOutputState;
use smithay::output::Output;
use tracing::{info, warn};

use super::hdr;

/// A profile, as far as drawing for its display needs it.
#[derive(Debug)]
pub struct IccOutput {
    /// The profile's own description.
    pub description: Option<String>,
    /// The display's primaries and white.
    pub primaries: Chromaticities,
    /// The output shader's `gamut_matrix`: linear intermediate (BT.709) ->
    /// the display's primaries, column-major.
    pub matrix: [f32; 9],
    /// The output shader's `icc_lut`.
    pub lut: Vec<[f32; 9]>,
}

impl IccOutput {
    /// What clients are told the output is: the display's primaries with the
    /// compositor's own transfer function and SDR luminances. What they draw
    /// for that reaches the display's primaries unchanged.
    pub fn description(&self) -> ImageDescription {
        ImageDescription {
            primaries: self.primaries,
            ..ImageDescription::srgb()
        }
    }
}

/// Why a file is not used, in a sentence for the user.
fn load(path: &str) -> Result<IccOutput, String> {
    if !std::path::Path::new(path).is_absolute() {
        return Err("is not named with its whole path".into());
    }
    let file = File::open(path).map_err(|err| format!("cannot be opened: {err}"))?;
    let metadata = file
        .metadata()
        .map_err(|err| format!("cannot be read: {err}"))?;
    if !metadata.is_file() {
        return Err("is not a file".into());
    }
    if metadata.len() > MAX_PROFILE_SIZE as u64 {
        return Err("is too large to be a display profile".into());
    }
    let mut data = Vec::new();
    // the length was looked at above, but a file can grow
    file.take(MAX_PROFILE_SIZE as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|err| format!("cannot be read: {err}"))?;

    let profile = IccProfile::parse(&data).map_err(|err| err.to_string())?;
    let encode = IccEncode::new(&profile, &BT709)
        .ok_or_else(|| "describes primaries that are not a colour space".to_string())?;
    // Nobody is asked whether the picture is fine once a profile is in use,
    // so one that would leave nothing to read is not used at all.
    if !encode.legible() {
        return Err("would leave the screen too dark to read".into());
    }
    Ok(IccOutput {
        description: profile.description.clone(),
        primaries: encode.primaries,
        matrix: encode.matrix.to_cols_f32(),
        lut: encode.lut_uniform(),
    })
}

type Loaded = Result<Arc<IccOutput>, String>;

#[derive(Default)]
struct Profiles {
    /// `icc_outputs`: connector name or display id -> path.
    config: HashMap<String, String>,
    /// Every path the config names, read once.
    loaded: HashMap<String, Loaded>,
}

static PROFILES: LazyLock<RwLock<Profiles>> = LazyLock::new(Default::default);

/// The output shader's ICC variant did not compile on some renderer: no
/// profile is used anywhere (see `init_shaders`).
static SHADER_MISSING: AtomicBool = AtomicBool::new(false);

pub fn set_shader_missing() {
    SHADER_MISSING.store(true, Ordering::SeqCst);
}

/// Replaces the configured profiles and reads the files that are new.
/// Returns whether anything changed.
pub fn set_config(config: &HashMap<String, String>) -> bool {
    let mut profiles = PROFILES.write().unwrap();
    if profiles.config == *config {
        return false;
    }
    profiles.config = config.clone();
    let mut loaded = std::mem::take(&mut profiles.loaded);
    loaded.retain(|path, _| config.values().any(|named| named == path));
    for path in config.values() {
        if loaded.contains_key(path) {
            continue;
        }
        let result = load(path).map(Arc::new);
        match &result {
            Ok(profile) => info!(
                target: "cosmic_comp::hdr",
                path,
                description = ?profile.description,
                primaries = ?profile.primaries,
                "ICC profile read"
            ),
            Err(reason) => warn!(
                target: "cosmic_comp::hdr",
                path,
                "ICC profile not used: the file {reason}"
            ),
        }
        loaded.insert(path.clone(), result);
    }
    profiles.loaded = loaded;
    true
}

/// The profile the config names for `output`, under its connector name or
/// else under its display's id, and what reading it gave.
fn configured(output: &Output) -> Option<(String, Loaded)> {
    let id = hdr::capability(output).and_then(|capability| capability.display_id());
    let profiles = PROFILES.read().unwrap();
    let path = profiles
        .config
        .get(&output.name())
        .or_else(|| id.and_then(|id| profiles.config.get(&id)))?;
    let loaded = profiles
        .loaded
        .get(path)
        .cloned()
        .unwrap_or_else(|| Err("was not read".into()));
    Some((path.clone(), loaded))
}

/// The profile `output` is to be drawn with while it is not in HDR mode.
pub fn desired(output: &Output) -> Option<Arc<IccOutput>> {
    if SHADER_MISSING.load(Ordering::SeqCst) {
        return None;
    }
    configured(output)?.1.ok()
}

/// Whether two profiles are the same reading of the same file.
pub(super) fn same(a: Option<&Arc<IccOutput>>, b: Option<&Arc<IccOutput>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// What the thread of an output does with its profile.
#[derive(Default)]
struct Drawn {
    /// Frames are converted with it.
    active: Option<Arc<IccOutput>>,
    /// Frames could not be drawn with the profile the config names.
    refused: bool,
}

type Active = Mutex<Drawn>;

/// The profile frames of `output` are being converted with. This is what
/// clients are told.
pub fn active(output: &Output) -> Option<Arc<IccOutput>> {
    output
        .user_data()
        .get::<Active>()
        .and_then(|drawn| drawn.lock().unwrap().active.clone())
}

/// Records what the output's thread draws with, and whether it gave up on the
/// configured profile. Returns whether either changed.
pub(super) fn set_active(output: &Output, profile: Option<&Arc<IccOutput>>, refused: bool) -> bool {
    let drawn = output.user_data().get_or_insert_threadsafe(Active::default);
    let mut drawn = drawn.lock().unwrap();
    let unchanged = same(drawn.active.as_ref(), profile) && drawn.refused == refused;
    if !unchanged {
        drawn.active = profile.cloned();
        drawn.refused = refused;
    }
    !unchanged
}

/// What is reported about the output's profile; None when the config names
/// none for it.
pub(super) fn output_state(output: &Output) -> Option<IccOutputState> {
    let (path, loaded) = configured(output)?;
    let shader_missing = SHADER_MISSING.load(Ordering::SeqCst);
    let refused = output
        .user_data()
        .get::<Active>()
        .is_some_and(|drawn| drawn.lock().unwrap().refused);
    Some(IccOutputState {
        path,
        description: loaded
            .as_ref()
            .ok()
            .and_then(|profile| profile.description.clone()),
        active: active(output).is_some(),
        error: match loaded {
            Err(reason) => Some(format!("the file {reason}")),
            Ok(_) if shader_missing => {
                Some("the graphics driver does not take the conversion".into())
            }
            Ok(_) if refused => Some("frames could not be drawn with it".into()),
            Ok(_) => None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_is_a_reason_not_a_panic() {
        let reason = load("/nonexistent/profile.icc").unwrap_err();
        assert!(reason.starts_with("cannot be opened"), "{reason}");
    }

    #[test]
    fn a_directory_is_refused() {
        assert_eq!(load("/").unwrap_err(), "is not a file");
    }

    #[test]
    fn a_path_from_wherever_the_compositor_was_started_is_refused() {
        assert_eq!(
            load("profile.icc").unwrap_err(),
            "is not named with its whole path"
        );
    }

    fn fixture(name: &str) -> String {
        format!(
            "{}/cosmic-comp-color/tests/data/icc/{name}",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    #[test]
    fn a_display_profile_gives_what_the_shader_needs() {
        let profile = load(&fixture("p3-v2-gamma22.icc")).unwrap();
        assert_eq!(
            profile.lut.len(),
            cosmic_comp_color::pipeline::ICC_LUT_MATRICES
        );
        assert!(profile.matrix.iter().all(|value| value.is_finite()));
        // wider than BT.709: its red is further out
        assert!(profile.primaries.r[0] > BT709.r[0]);
        assert_eq!(profile.description().primaries, profile.primaries);
        assert_eq!(profile.description().tf, ImageDescription::srgb().tf);
    }

    #[test]
    fn files_that_are_not_matrix_display_profiles_are_refused_with_a_reason() {
        for name in [
            "invalid-cmyk.icc",
            "invalid-lut-only.icc",
            "invalid-truncated.icc",
            "invalid-tag-out-of-bounds.icc",
            "invalid-size-field.icc",
        ] {
            let reason = load(&fixture(name)).unwrap_err();
            // it is shown after "the file"
            assert!(
                reason.starts_with("is ") || reason.starts_with("has "),
                "{name}: {reason}"
            );
        }
        assert!(
            load(&fixture("invalid-lut-only.icc"))
                .unwrap_err()
                .starts_with("is a LUT profile")
        );
    }

    #[test]
    fn the_same_reading_of_a_file_is_told_from_another() {
        let a = Arc::new(load(&fixture("srgb-v4-para.icc")).unwrap());
        let b = Arc::new(load(&fixture("srgb-v4-para.icc")).unwrap());
        assert!(same(Some(&a), Some(&a.clone())));
        assert!(!same(Some(&a), Some(&b)));
        assert!(!same(Some(&a), None));
        assert!(same(None, None));
    }

    #[test]
    fn a_file_that_is_no_profile_is_refused_with_the_parsers_words() {
        let reason = load("/proc/self/cmdline").unwrap_err();
        assert!(!reason.is_empty());
    }
}
