// Profiles keep the save data of the people sharing a system apart. A profile is a directory of
// saves/ named after it in lower case, saves/<name>/, holding the save data of each game it played
// and its icon, org.kazeta.icon.png, named so it cannot clash with a game's save data. Games run with
// the saves of the active profile, whose name is kept in state/.profile.
// External storage is shared by all profiles, like a memory card: copying a save there and back
// moves it from one profile to another.
//
// saves/default/, where all saves were kept before there were profiles, is a profile of its own
// named default, so those saves stay where they are. There is always at least one profile: with
// none, a profile named default is made, so a new system starts out like an older one.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::icons;
use crate::save;

/// Names are made of letters and digits, at most this many
pub const MAX_NAME_LEN: usize = 12;
/// The profile made when there are none, named like the one saves were kept in before profiles
const FIRST_NAME: &str = "default";
/// A profile's icon, among its save data
pub const ICON_FILE: &str = "org.kazeta.icon.png";

#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    /// also the name of its directory
    pub name: String,
}

/// The icon a profile is saved with
pub enum IconChoice {
    /// one of the icons drawn by the bios, by its index in `icons::ICONS`
    Builtin(usize),
    /// a copy of this image file, such as a game's icon
    Image(PathBuf),
    /// whatever icon the profile has now
    Keep,
}

pub fn is_valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME_LEN && name.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Names differ by more than case: they are shown in capitals, and a directory made by hand might
/// not be in lower case
pub fn same_name(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// The profiles by name, the first profile created if there are none
pub fn list() -> Vec<Profile> {
    list_in(&save::get_kazeta_data_dir())
}

/// The profile games are played with
pub fn active() -> Profile {
    active_in(&save::get_kazeta_data_dir())
}

pub fn set_active(name: &str) -> io::Result<()> {
    set_active_in(&save::get_kazeta_data_dir(), name)
}

/// Where the saves of a profile are kept on internal storage
pub fn save_dir(name: &str) -> PathBuf {
    save_dir_in(&save::get_kazeta_data_dir(), name)
}

pub fn icon_path(name: &str) -> PathBuf {
    save_dir(name).join(ICON_FILE)
}

/// Create a profile when `current` is `None`, otherwise change the profile named `current`,
/// renaming its directory when its name changes
pub fn save(current: Option<&str>, name: &str, icon: IconChoice) -> io::Result<Profile> {
    save_in(&save::get_kazeta_data_dir(), current, name, icon)
}

/// Delete a profile with all of its save data. The active profile cannot be deleted, and so neither
/// can the last one.
pub fn delete(name: &str) -> io::Result<()> {
    delete_in(&save::get_kazeta_data_dir(), name)
}

/// How many games a profile has save data for
pub fn save_count(name: &str) -> usize {
    fs::read_dir(save_dir(name))
        .map(|entries| entries.filter_map(|entry| entry.ok()).filter(|entry| entry.file_name() != ICON_FILE).count())
        .unwrap_or(0)
}

fn active_file(base: &Path) -> PathBuf {
    base.join("state/.profile")
}

fn save_dir_in(base: &Path, name: &str) -> PathBuf {
    base.join("saves").join(name)
}

/// Write a built-in icon, in one go so a profile is never left with half an icon
fn write_builtin_icon(path: &Path, index: usize) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, icons::ICONS[index].png)?;
    fs::rename(&tmp, path)
}

fn list_in(base: &Path) -> Vec<Profile> {
    let mut profiles: Vec<Profile> = fs::read_dir(base.join("saves"))
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .filter(|entry| entry.path().is_dir())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| is_valid_name(name))
                .map(|name| Profile { name })
                .collect()
        })
        .unwrap_or_default();
    if profiles.is_empty() {
        let dir = save_dir_in(base, FIRST_NAME);
        if let Err(e) = fs::create_dir_all(&dir).and_then(|_| write_builtin_icon(&dir.join(ICON_FILE), 0)) {
            eprintln!("Failed to create the first profile: {}", e);
        }
        profiles.push(Profile { name: FIRST_NAME.to_string() });
    }
    profiles.sort_by_key(|profile| profile.name.to_uppercase());
    profiles
}

fn active_in(base: &Path) -> Profile {
    let profiles = list_in(base);
    let name = fs::read_to_string(active_file(base)).unwrap_or_default();
    profiles.iter()
        .find(|profile| profile.name == name.trim())
        .unwrap_or(&profiles[0])
        .clone()
}

fn set_active_in(base: &Path, name: &str) -> io::Result<()> {
    let path = active_file(base);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, format!("{}\n", name))
}

fn save_in(base: &Path, current: Option<&str>, name: &str, icon: IconChoice) -> io::Result<Profile> {
    // the keyboard types capitals; directories are in lower case
    let name = name.to_lowercase();
    if !is_valid_name(&name) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid profile name"));
    }
    let profiles = list_in(base);
    if profiles.iter().any(|profile| Some(profile.name.as_str()) != current && same_name(&profile.name, &name)) {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "a profile has this name"));
    }
    let dir = save_dir_in(base, &name);
    match current {
        Some(current) => {
            if !profiles.iter().any(|profile| profile.name == current) {
                return Err(io::Error::new(io::ErrorKind::NotFound, "no such profile"));
            }
            if current != name {
                let was_active = active_in(base).name == current;
                fs::rename(save_dir_in(base, current), &dir)?;
                if was_active {
                    set_active_in(base, &name)?;
                }
            }
        },
        None => fs::create_dir_all(&dir)?,
    }

    let icon_path = dir.join(ICON_FILE);
    match icon {
        IconChoice::Builtin(index) => write_builtin_icon(&icon_path, index)?,
        IconChoice::Image(source) => {
            let tmp = icon_path.with_extension("tmp");
            fs::copy(&source, &tmp)?;
            fs::rename(&tmp, &icon_path)?;
        },
        IconChoice::Keep => {},
    }
    Ok(Profile { name })
}

fn delete_in(base: &Path, name: &str) -> io::Result<()> {
    if !list_in(base).iter().any(|profile| profile.name == name) {
        return Err(io::Error::new(io::ErrorKind::NotFound, "no such profile"));
    }
    if active_in(base).name == name {
        return Err(io::Error::new(io::ErrorKind::Other, "the active profile cannot be deleted"));
    }
    fs::remove_dir_all(save_dir_in(base, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_base(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kazeta-profile-test-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn names_are_short_and_alphanumeric() {
        assert!(is_valid_name("PLAYER1"));
        assert!(is_valid_name("ABCDEFGHIJKL"));
        assert!(!is_valid_name(""));
        assert!(!is_valid_name("ABCDEFGHIJKLM"));
        assert!(!is_valid_name("TWO WORDS"));
        assert!(!is_valid_name("../X"));
    }

    #[test]
    fn creates_a_first_profile_with_an_icon() {
        let base = temp_base("first");
        let profiles = list_in(&base);
        assert_eq!(profiles, vec![Profile { name: "default".to_string() }]);
        assert_eq!(active_in(&base).name, "default");
        let icon = fs::read(base.join("saves/default/org.kazeta.icon.png")).unwrap();
        assert!(icon.starts_with(b"\x89PNG"));
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn keeps_the_saves_from_before_profiles() {
        let base = temp_base("default");
        fs::create_dir_all(base.join("saves/default/game")).unwrap();
        assert_eq!(list_in(&base), vec![Profile { name: "default".to_string() }]);
        assert_eq!(save_dir_in(&base, &active_in(&base).name), base.join("saves/default"));
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn creates_renames_and_deletes_profiles() {
        let base = temp_base("edit");
        fs::create_dir_all(base.join("saves/default")).unwrap();
        // typed in capitals, kept in lower case
        let alice = save_in(&base, None, "ALICE", IconChoice::Builtin(1)).unwrap();
        assert_eq!(alice.name, "alice");
        assert!(base.join("saves/alice/org.kazeta.icon.png").is_file());
        // names are unique, whatever their case
        assert!(save_in(&base, None, "Alice", IconChoice::Keep).is_err());
        assert!(save_in(&base, None, "DEFAULT", IconChoice::Keep).is_err());
        assert!(save_in(&base, None, "A B", IconChoice::Keep).is_err());

        // renaming moves the saves and keeps the profile active
        fs::create_dir_all(base.join("saves/alice/game")).unwrap();
        set_active_in(&base, "alice").unwrap();
        let source = base.join("game.png");
        fs::write(&source, b"png").unwrap();
        save_in(&base, Some("alice"), "BOB", IconChoice::Image(source)).unwrap();
        assert!(!base.join("saves/alice").exists());
        assert!(base.join("saves/bob/game").is_dir());
        assert_eq!(fs::read(base.join("saves/bob/org.kazeta.icon.png")).unwrap(), b"png");
        assert_eq!(active_in(&base).name, "bob");

        // the active profile stays
        assert!(delete_in(&base, "bob").is_err());
        set_active_in(&base, "default").unwrap();
        delete_in(&base, "bob").unwrap();
        assert!(!base.join("saves/bob").exists());
        // and so does the last one, which is always the active one
        assert!(delete_in(&base, "default").is_err());
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn has_no_limit_on_the_number_of_profiles() {
        let base = temp_base("many");
        for i in 1..=30 {
            save_in(&base, None, &format!("P{}", i), IconChoice::Keep).unwrap();
        }
        assert_eq!(list_in(&base).len(), 31);
        let _ = fs::remove_dir_all(base);
    }
}
