// SPDX-License-Identifier: GPL-3.0-only

//! ICC profiles of SDR outputs: the `icc_outputs` key of the compositor's
//! config, the copies of the profile files, and the checks the compositor
//! makes before it uses a profile (the same checks, with the same wording).

use crate::settings::{self, Ids};
use cosmic_comp_color::icc::{IccProfile, MAX_PROFILE_SIZE};
use cosmic_comp_color::pipeline::IccEncode;
use cosmic_comp_color::primaries::BT709;
use cosmic_config::{Config, ConfigGet, ConfigSet};
use std::collections::HashMap;
use std::env;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process;

/// connector name or display id -> path of the profile file
pub type Profiles = HashMap<String, String>;

pub const CONFIG_KEY: &str = "icc_outputs";

/// Longest stem of a stored file name, in characters.
const MAX_STEM: usize = 48;

fn shown_path() -> String {
    settings::key_file(CONFIG_KEY).map_or_else(
        || "no config directory".to_owned(),
        |path| path.display().to_string(),
    )
}

/// The profiles. A missing key or directory is an empty map; a file that
/// cannot be read or parsed is an error, so that it is never overwritten.
pub fn load() -> Result<Profiles, String> {
    let result = Config::new(settings::CONFIG_ID, settings::CONFIG_VERSION)
        .and_then(|config| config.get::<Profiles>(CONFIG_KEY));
    match result {
        Ok(profiles) => Ok(profiles),
        Err(err) if !err.is_err() => Ok(Profiles::new()),
        Err(err) => Err(format!(
            "cannot read the profiles ({}): {err}",
            shown_path()
        )),
    }
}

pub fn save(profiles: &Profiles) -> Result<(), String> {
    let config = Config::new(settings::CONFIG_ID, settings::CONFIG_VERSION)
        .map_err(|err| format!("cannot write the profiles ({}): {err}", shown_path()))?;
    config
        .set(CONFIG_KEY, profiles)
        .map_err(|err| format!("cannot write the profiles ({}): {err}", shown_path()))
}

/// The compositor's checks on a profile's contents, in its order. Gives the
/// description, when there is one; an error gives the reason, which goes
/// after "the file".
pub fn check(data: &[u8]) -> Result<Option<String>, String> {
    if data.len() > MAX_PROFILE_SIZE {
        return Err("is too large to be a display profile".into());
    }
    let profile = IccProfile::parse(data).map_err(|err| err.to_string())?;
    let encode = IccEncode::new(&profile, &BT709)
        .ok_or_else(|| "describes primaries that are not a colour space".to_owned())?;
    // Nobody is asked whether the picture is fine once a profile is in use.
    if !encode.legible() {
        return Err("would leave the screen too dark to read".into());
    }
    Ok(profile.description)
}

/// The bytes of the profile file at `path`. A file that is not a regular
/// file, or is larger than MAX_PROFILE_SIZE, is refused without being read
/// whole. Errors name the file, as "{path}: the file {reason}".
pub fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let fail = |reason: String| format!("{}: the file {reason}", path.display());
    let file = File::open(path).map_err(|err| fail(format!("cannot be opened: {err}")))?;
    let meta = file
        .metadata()
        .map_err(|err| fail(format!("cannot be read: {err}")))?;
    if !meta.is_file() {
        return Err(fail("is not a file".into()));
    }
    if meta.len() > MAX_PROFILE_SIZE as u64 {
        return Err(fail("is too large to be a display profile".into()));
    }
    let mut data = Vec::new();
    // the length was looked at above, but a file can grow
    file.take(MAX_PROFILE_SIZE as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|err| fail(format!("cannot be read: {err}")))?;
    if data.len() > MAX_PROFILE_SIZE {
        return Err(fail("is too large to be a display profile".into()));
    }
    Ok(data)
}

/// Where copies of profiles go: `$XDG_DATA_HOME/cosmic-hdr/profiles`, else
/// `$HOME/.local/share/cosmic-hdr/profiles`. None when neither is absolute.
pub fn data_dir() -> Option<PathBuf> {
    data_dir_from(env::var_os("XDG_DATA_HOME"), env::var_os("HOME"))
}

fn data_dir_from(xdg: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let absolute =
        |value: Option<OsString>| value.map(PathBuf::from).filter(|path| path.is_absolute());
    let base =
        absolute(xdg).or_else(|| absolute(home).map(|home| home.join(".local").join("share")))?;
    Some(base.join("cosmic-hdr").join("profiles"))
}

/// The 64-bit FNV-1a hash of `data`.
fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// `<stem>-<hash>.icc`: the file name a profile is stored under. The stem is
/// the original's, cleaned up; the hash is of the contents, so different
/// contents never share a name and the same contents always do.
pub fn stored_name(original: &Path, data: &[u8]) -> String {
    let stem: String = original
        .file_stem()
        .map(|stem| {
            stem.to_string_lossy()
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .take(MAX_STEM)
                .collect()
        })
        .unwrap_or_default();
    let stem = if stem.is_empty() {
        "profile".to_owned()
    } else {
        stem
    };
    format!("{stem}-{:016x}.icc", fnv1a(data))
}

/// Copies `data` into `dir` under its stored name, unless that copy is there
/// already. The copy is written beside it and renamed into place, so a copy
/// is never half written. Returns the copy's path.
pub fn store(original: &Path, data: &[u8], dir: &Path) -> Result<PathBuf, String> {
    let fail = |err: io::Error| format!("cannot store the profile in {}: {err}", dir.display());
    fs::create_dir_all(dir).map_err(&fail)?;
    let name = stored_name(original, data);
    let target = dir.join(&name);
    if target.to_str().is_none() {
        return Err(format!("{}: the path is not text", target.display()));
    }
    if fs::read(&target).is_ok_and(|existing| existing == data) {
        return Ok(target);
    }
    let temp = dir.join(format!(".{name}.{}.tmp", process::id()));
    let written = fs::write(&temp, data).and_then(|()| fs::rename(&temp, &target));
    if let Err(err) = written {
        let _ = fs::remove_file(&temp);
        return Err(fail(err));
    }
    Ok(target)
}

/// The key the config stores connector `name`'s profile under: its display's
/// id when there is one, else the connector name.
pub fn key_for(name: &str, ids: &Ids) -> String {
    ids.get(name).cloned().unwrap_or_else(|| name.to_owned())
}

/// Sets connector `name`'s profile to `path`, or to none. Entries under both
/// the connector name and the display id are removed first: an entry under
/// the name would shadow one under the id.
pub fn set(profiles: &mut Profiles, name: &str, ids: &Ids, path: Option<&Path>) {
    profiles.remove(name);
    if let Some(id) = ids.get(name) {
        profiles.remove(id);
    }
    if let Some(path) = path {
        profiles.insert(key_for(name, ids), path.to_string_lossy().into_owned());
    }
}

/// The profile for connector `name`, looked up the way the compositor does:
/// under the connector name first, then under its display's id.
pub fn lookup<'a>(profiles: &'a Profiles, name: &str, ids: &Ids) -> Option<&'a str> {
    profiles
        .get(name)
        .or_else(|| ids.get(name).and_then(|id| profiles.get(id)))
        .map(String::as_str)
}

/// The output a profile command is for. A profile belongs to one display, so
/// it is never guessed from the settings: the given name, else the only
/// connected output.
pub fn pick_output(given: Option<&str>, connected: &[String]) -> Result<String, String> {
    if let Some(name) = given.filter(|name| !name.is_empty()) {
        return Ok(name.to_owned());
    }
    if let [only] = connected {
        return Ok(only.clone());
    }
    let list = if connected.is_empty() {
        "none found".to_owned()
    } else {
        connected.join(", ")
    };
    Err(format!(
        "which output? connected: {list}; a profile belongs to one display, so name the output"
    ))
}

/// A profile's file name, for messages.
pub fn file_label(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn fixture(name: &str) -> String {
        format!(
            "{}/../cosmic-comp-color/tests/data/icc/{name}",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    fn ids(pairs: &[(&str, &str)]) -> Ids {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn profiles(pairs: &[(&str, &str)]) -> Profiles {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn fnv1a_known_vectors() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn stored_name_cleans_odd_characters() {
        assert_eq!(
            stored_name(Path::new("my profile (v2).icc"), b""),
            "my_profile__v2_-cbf29ce484222325.icc"
        );
    }

    #[test]
    fn stored_name_of_an_empty_stem_is_profile() {
        assert!(stored_name(Path::new(""), b"").starts_with("profile-"));
        assert!(stored_name(Path::new("/"), b"").starts_with("profile-"));
    }

    #[test]
    fn stored_name_cuts_a_long_stem() {
        let long = "a".repeat(100);
        let name = stored_name(Path::new(&format!("{long}.icc")), b"");
        assert_eq!(name, format!("{}-cbf29ce484222325.icc", "a".repeat(48)));
    }

    #[test]
    fn stored_name_follows_the_contents() {
        let path = Path::new("p.icc");
        assert_eq!(stored_name(path, b"one"), stored_name(path, b"one"));
        assert_ne!(stored_name(path, b"one"), stored_name(path, b"two"));
    }

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    /// A directory no other test or run uses.
    fn scratch_dir() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        env::temp_dir().join(format!("cosmic-hdr-profile-test-{}-{n}", process::id()))
    }

    #[test]
    fn store_creates_the_directory_and_is_idempotent() {
        let dir = scratch_dir().join("nested");
        let original = Path::new("p3.icc");
        let first = store(original, b"contents", &dir).expect("stored");
        assert!(first.is_absolute());
        assert_eq!(fs::read(&first).unwrap(), b"contents");
        let second = store(original, b"contents", &dir).expect("stored again");
        assert_eq!(first, second);
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec![file_label(&first)]);
        let _ = fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn store_leaves_no_temporary_file_behind() {
        let dir = scratch_dir();
        store(Path::new("p.icc"), b"x", &dir).expect("stored");
        let leftover = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"));
        assert!(!leftover);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_accepts_a_display_profile() {
        let data = fs::read(fixture("p3-v2-gamma22.icc")).unwrap();
        assert!(check(&data).is_ok());
    }

    #[test]
    fn check_refuses_what_the_compositor_refuses() {
        for name in [
            "invalid-cmyk.icc",
            "invalid-lut-only.icc",
            "invalid-truncated.icc",
        ] {
            let data = fs::read(fixture(name)).unwrap();
            assert!(check(&data).is_err(), "{name} accepted");
        }
        assert!(check(&[]).is_err());
    }

    #[test]
    fn check_gives_reasons_that_go_on_from_the_file() {
        let reason = |name: &str| check(&fs::read(fixture(name)).unwrap()).unwrap_err();
        assert_eq!(
            reason("invalid-lut-only.icc"),
            "is a LUT profile; only matrix profiles (three colorants, three curves) are used"
        );
        assert!(
            reason("invalid-cmyk.icc").starts_with("is not the profile of an RGB display"),
            "{}",
            reason("invalid-cmyk.icc")
        );
        assert_eq!(
            check(&[]).unwrap_err(),
            "is too short or too long to be an ICC profile"
        );
    }

    #[test]
    fn data_dir_prefers_an_absolute_xdg_data_home() {
        let want = Some(PathBuf::from("/x/cosmic-hdr/profiles"));
        assert_eq!(
            data_dir_from(Some("/x".into()), Some("/home/a".into())),
            want
        );
        assert_eq!(
            data_dir_from(Some("relative".into()), Some("/home/a".into())),
            Some(PathBuf::from("/home/a/.local/share/cosmic-hdr/profiles"))
        );
        assert_eq!(
            data_dir_from(Some("".into()), Some("/home/a".into())),
            Some(PathBuf::from("/home/a/.local/share/cosmic-hdr/profiles"))
        );
        assert_eq!(data_dir_from(None, Some("home".into())), None);
        assert_eq!(data_dir_from(None, None), None);
    }

    #[test]
    fn set_without_an_id_uses_the_connector_name() {
        let mut stored = Profiles::new();
        set(
            &mut stored,
            "DP-3",
            &Ids::new(),
            Some(Path::new("/p/a.icc")),
        );
        assert_eq!(stored["DP-3"], "/p/a.icc");
        assert_eq!(key_for("DP-3", &Ids::new()), "DP-3");
        assert_eq!(lookup(&stored, "DP-3", &Ids::new()), Some("/p/a.icc"));
    }

    #[test]
    fn set_with_an_id_stores_under_the_id_and_drops_the_name() {
        let known = ids(&[("DP-3", "GSM")]);
        let mut stored = profiles(&[("DP-3", "/p/old.icc")]);
        set(&mut stored, "DP-3", &known, Some(Path::new("/p/new.icc")));
        assert_eq!(stored, profiles(&[("GSM", "/p/new.icc")]));
        assert_eq!(lookup(&stored, "DP-3", &known), Some("/p/new.icc"));
    }

    #[test]
    fn set_none_clears_both_keys() {
        let known = ids(&[("DP-3", "GSM")]);
        let mut stored = profiles(&[
            ("DP-3", "/p/a.icc"),
            ("GSM", "/p/b.icc"),
            ("DP-4", "/p/c.icc"),
        ]);
        set(&mut stored, "DP-3", &known, None);
        assert_eq!(stored, profiles(&[("DP-4", "/p/c.icc")]));
    }

    #[test]
    fn lookup_prefers_the_connector_name() {
        let known = ids(&[("DP-3", "GSM")]);
        let stored = profiles(&[("DP-3", "/p/name.icc"), ("GSM", "/p/id.icc")]);
        assert_eq!(lookup(&stored, "DP-3", &known), Some("/p/name.icc"));
        let only_id = profiles(&[("GSM", "/p/id.icc")]);
        assert_eq!(lookup(&only_id, "DP-3", &known), Some("/p/id.icc"));
        assert_eq!(lookup(&only_id, "DP-4", &known), None);
    }

    #[test]
    fn pick_given_name_wins() {
        assert_eq!(
            pick_output(Some("DP-3"), &["HDMI-A-1".to_owned()]),
            Ok("DP-3".to_owned())
        );
        assert_eq!(
            pick_output(Some(""), &["HDMI-A-1".to_owned()]),
            Ok("HDMI-A-1".to_owned())
        );
    }

    #[test]
    fn pick_the_one_connected_output() {
        assert_eq!(
            pick_output(None, &["DP-3".to_owned()]),
            Ok("DP-3".to_owned())
        );
    }

    #[test]
    fn pick_must_be_named_otherwise() {
        let two = ["DP-3".to_owned(), "HDMI-A-1".to_owned()];
        assert_eq!(
            pick_output(None, &two),
            Err("which output? connected: DP-3, HDMI-A-1; a profile belongs to one display, so name the output".to_owned())
        );
        assert_eq!(
            pick_output(None, &[]),
            Err("which output? connected: none found; a profile belongs to one display, so name the output".to_owned())
        );
    }
}
