//! Retained custody of the configuration supplied by the installed Office image.
use crate::{
    error::{Result, StoreError, StoreFault, finalized, need},
    private_fs::{CloseRole, Stamp, close, uid},
};
use reverie_contracts::boxed_runtime::{Configuration, MAX_BYTES};
use std::{
    cell::Cell,
    fs::{File, Metadata, OpenOptions, symlink_metadata},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub struct BoxedConfiguration {
    path: PathBuf,
    file: Option<File>,
    original: Identity,
    selected_url: Option<String>,
    configuration: Configuration,
    revoked: Cell<bool>,
    close_error: Option<StoreError>,
}

#[derive(Debug, PartialEq, Eq)]
struct Identity {
    file: Stamp,
    group: u32,
}

impl BoxedConfiguration {
    pub fn open(path: &Path, selected_url: Option<String>) -> Result<Self> {
        let path = std::path::absolute(path).map_err(StoreError::io)?;
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)
            .map_err(StoreError::io)?;
        let (original, configuration) = match acquire(&path, &mut file, selected_url.as_deref()) {
            Ok(result) => result,
            Err(error) => return finalized(Err(error), close(file, CloseRole::Data, &path)),
        };
        Ok(Self {
            path,
            file: Some(file),
            original,
            selected_url,
            configuration,
            revoked: Cell::new(false),
            close_error: None,
        })
    }

    pub fn current(&self, selected_url: Option<&str>) -> bool {
        if self.revoked.get() {
            return false;
        }
        let current = self.selected_url.as_deref() == selected_url
            && self
                .file
                .as_ref()
                .is_some_and(|file| self.original.current(&self.path, file));
        self.revoked.set(!current);
        current
    }

    pub fn projection(&self) -> String {
        self.configuration.projection()
    }

    pub fn configuration(&self) -> &Configuration {
        &self.configuration
    }

    /// Names the observed document for restart diagnostics. It cannot restore custody.
    pub fn stamp(&self) -> String {
        Identity::named(&self.path)
            .map_or_else(|_| "unreadable".to_owned(), |stamp| format!("{stamp:?}"))
    }

    pub fn close(&mut self) -> std::result::Result<(), &StoreError> {
        self.revoked.set(true);
        if let Some(file) = self.file.take() {
            self.close_error = close(file, CloseRole::Data, &self.path).err();
        }
        self.close_error.as_ref().map_or(Ok(()), Err)
    }
}

fn acquire(
    path: &Path,
    file: &mut File,
    selected_url: Option<&str>,
) -> Result<(Identity, Configuration)> {
    let stat = file.metadata().map_err(StoreError::io)?;
    need(
        stat.is_file()
            && stat.nlink() == 1
            && stat.mode() & 0o022 == 0
            && (stat.uid() == 0 || stat.uid() == uid()),
        StoreFault::PrivateFile,
    )?;
    need(stat.len() <= MAX_BYTES as u64, StoreFault::StoreBound)?;
    let original = Identity::from(&stat);
    need(Identity::named(path)? == original, StoreFault::Changed)?;
    let mut wire = String::new();
    (&mut *file)
        .take(MAX_BYTES as u64 + 1)
        .read_to_string(&mut wire)
        .map_err(StoreError::io)?;
    need(wire.len() <= MAX_BYTES, StoreFault::StoreBound)?;
    let invalid = |source| StoreError::io(io::Error::new(io::ErrorKind::InvalidData, source));
    let mut configuration = Configuration::parse(&wire).map_err(invalid)?;
    configuration
        .use_office_url(selected_url)
        .map_err(invalid)?;
    need(original.current(path, file), StoreFault::Changed)?;
    Ok((original, configuration))
}

impl Identity {
    fn from(stat: &Metadata) -> Self {
        Self {
            file: Stamp::from_metadata(stat),
            group: stat.gid(),
        }
    }

    fn named(path: &Path) -> Result<Self> {
        symlink_metadata(path)
            .map(|stat| Self::from(&stat))
            .map_err(StoreError::io)
    }

    fn current(&self, path: &Path, file: &File) -> bool {
        file.metadata().is_ok_and(|stat| Self::from(&stat) == *self)
            && Self::named(path).is_ok_and(|named| named == *self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
        sync::atomic::{AtomicUsize, Ordering},
    };

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "rbc-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            let fixture = Self(path);
            let sha = format!("sha256:{}", "a".repeat(64));
            let wire = serde_json::json!({
                "version":1, "purpose":"reverie-boxed-runtime-v1", "deployment":"office",
                "workerImageId":sha, "clientManifestDigest":"b".repeat(64),
                "sourceImageIds":[sha], "helperImageId":sha, "apiUrl":"http://office:3000"
            });
            fs::write(fixture.path(), wire.to_string()).unwrap();
            fs::set_permissions(fixture.path(), fs::Permissions::from_mode(0o444)).unwrap();
            fixture
        }

        fn path(&self) -> PathBuf {
            self.0.join("boxed-runtime.json")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn identical_replacement_revokes_the_original_descriptor_permanently() {
        let fixture = Fixture::new();
        let path = fixture.path();
        let original = BoxedConfiguration::open(&path, None).unwrap();
        assert!(original.current(None));
        let kept = fixture.0.join("original");
        fs::rename(&path, &kept).unwrap();
        fs::copy(&kept, &path).unwrap();
        assert!(!original.current(None));
        fs::rename(&kept, &path).unwrap();
        assert!(!original.current(None));
        assert!(BoxedConfiguration::open(&path, None).unwrap().current(None));
    }

    #[test]
    fn refuses_links_and_group_writes_and_revokes_a_changed_url() {
        let fixture = Fixture::new();
        let path = fixture.path();
        let link = fixture.0.join("link");
        symlink(&path, &link).unwrap();
        assert!(BoxedConfiguration::open(&link, None).is_err());
        fs::remove_file(&link).unwrap();
        fs::hard_link(&path, &link).unwrap();
        assert!(BoxedConfiguration::open(&path, None).is_err());
        fs::remove_file(&link).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o664)).unwrap();
        assert!(BoxedConfiguration::open(&path, None).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        let url = "https://office:4000";
        let mut original = BoxedConfiguration::open(&path, Some(url.into())).unwrap();
        assert!(original.current(Some(url)));
        assert!(!original.current(None));
        assert!(!original.current(Some(url)));
        original.close().unwrap();
        original.close().unwrap();
    }
}
