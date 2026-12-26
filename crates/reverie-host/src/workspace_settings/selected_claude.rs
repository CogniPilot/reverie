//! Prepare the approved account using its held directory and fixed settings filenames.
use super::{Failure, Workspace, entry, read_settings, replace, same_grant, settings_entry};
use crate::native::Stamp;
use reverie_contracts::cli_launch::selected_claude::{self, CONFIG, InvalidProfile, SETTINGS};
use std::{
    fmt,
    fs::{self, File, Metadata},
    path::Path,
};

const MAXIMUM_DOCUMENT: u64 = 1024 * 1024;

#[derive(Debug)]
pub enum ProfileError {
    Directory,
    Configuration(InvalidProfile),
    Save,
}

impl fmt::Display for ProfileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Directory => formatter.write_str("Selected Claude account directory is unavailable. Sign in to that account again before starting the expert."),
            Self::Configuration(error) => fmt::Display::fmt(error, formatter),
            Self::Save => formatter.write_str("Selected Claude account configuration could not be saved. Check its directory permissions before starting the expert."),
        }
    }
}

struct Document {
    name: &'static str,
    observed: Option<Metadata>,
    wire: Option<String>,
}

impl Document {
    fn read(directory: &File, name: &'static str) -> Result<Self, ProfileError> {
        let invalid = |_| ProfileError::Configuration(InvalidProfile::Document(name));
        let observed = settings_entry(directory, name).map_err(invalid)?;
        let wire = observed
            .as_ref()
            .map(|observed| read_settings(directory, name, observed, Some(MAXIMUM_DOCUMENT)))
            .transpose()
            .map_err(invalid)?;
        Ok(Self {
            name,
            observed,
            wire,
        })
    }

    fn check(&self, directory: &File) -> Result<(), Failure> {
        if entry(directory, self.name)?.as_ref().map(Stamp::of)
            != self.observed.as_ref().map(Stamp::of)
        {
            return Err(Failure::Changed);
        }
        Ok(())
    }

    fn publish(&self, profile: &Workspace<'_>, wire: Option<&str>) -> Result<(), ProfileError> {
        if let Some(wire) = wire {
            replace(
                &profile.root,
                self.name,
                self.observed.as_ref(),
                wire,
                None,
                || same_grant(&profile.stamp, &fs::symlink_metadata(profile.path)?),
            )
            .map_err(|_| ProfileError::Save)?;
        }
        Ok(())
    }
}

pub fn prepare(
    path: &Path,
    working_dir: &[u16],
    bypass_already_selected: bool,
) -> Result<(), ProfileError> {
    let path = path.components().collect::<std::path::PathBuf>();
    let profile = Workspace::open(&path, libc::O_NOFOLLOW).map_err(|_| ProfileError::Directory)?;
    let config = Document::read(&profile.root, CONFIG)?;
    let settings = Document::read(&profile.root, SETTINGS)?;
    let edits = selected_claude::prepare(
        config.wire.as_deref(),
        settings.wire.as_deref(),
        working_dir,
        bypass_already_selected,
    )
    .map_err(ProfileError::Configuration)?;
    config
        .check(&profile.root)
        .map_err(|_| ProfileError::Save)?;
    settings
        .check(&profile.root)
        .map_err(|_| ProfileError::Save)?;
    config.publish(&profile, edits.config.as_deref())?;
    settings.publish(&profile, edits.settings.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

    #[test]
    fn prepares_only_the_selected_directory_and_validates_both_files_before_publication() {
        let mut entropy = [0; 8];
        getrandom::getrandom(&mut entropy).unwrap();
        let root = std::env::temp_dir().join(format!(
            "reverie-selected-claude-{:016x}",
            u64::from_ne_bytes(entropy)
        ));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let directory = root.join("profile");
        fs::create_dir(&directory).unwrap();
        let link = root.join("linked-profile");
        symlink(&directory, &link).unwrap();
        let workspace = "/project path".encode_utf16().collect::<Vec<_>>();
        assert!(matches!(
            prepare(&link, &workspace, false),
            Err(ProfileError::Directory)
        ));

        fs::write(directory.join(SETTINGS), "[]").unwrap();
        assert!(matches!(
            prepare(&directory, &workspace, true),
            Err(ProfileError::Configuration(InvalidProfile::Document(
                SETTINGS
            )))
        ));
        assert!(!directory.join(CONFIG).exists());
        fs::write(directory.join(SETTINGS), "{}").unwrap();
        let credentials = directory.join(".credentials.json");
        fs::write(&credentials, "credential sentinel").unwrap();
        prepare(&directory, &workspace, true).unwrap();
        let config = fs::read_to_string(directory.join(CONFIG)).unwrap();
        assert!(config.contains("/project path"));
        assert_eq!(
            fs::read_to_string(credentials).unwrap(),
            "credential sentinel"
        );
        assert_eq!(
            fs::metadata(directory.join(CONFIG))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        fs::remove_dir_all(root).unwrap();
    }
}
