use super::{
    Archive, Week, read_files,
    sweep::{IssueKind, compress, pack},
};
use flate2::{Compression, write::GzEncoder};
use std::{fs, io::Write, path::PathBuf};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let uuid = crate::private_fs::random_uuid().unwrap();
        let root = std::env::temp_dir().join(format!("chat-archive-{uuid}"));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn snapshot_keeps_its_file_order_and_excludes_later_appends() {
    let f = Fixture::new();
    let archive = Archive::new(f.0.clone());
    let old = Week::parse("2026-W40").unwrap();
    let current = Week::parse("2026-W41").unwrap();
    archive.append(&current, &["current".to_owned()]).unwrap();
    archive.append(&old, &["earlier".to_owned()]).unwrap();
    let reader = read_files(&f.0, false).unwrap();
    archive.append(&old, &["later".to_owned()]).unwrap();
    archive.sweep("2026-10-10", &current).unwrap();
    assert_eq!(
        reader.collect::<Result<Vec<_>, _>>().unwrap(),
        ["earlier\n", "current\n"]
    );
    assert_eq!(
        read_files(&f.0, false).unwrap().next().unwrap().unwrap(),
        "earlier\nlater\n"
    );
    assert_eq!(
        read_files(&f.0, true).unwrap().next().unwrap().unwrap(),
        "current\n"
    );
}

#[test]
fn keeps_the_plain_file_when_an_append_lands_during_compression() {
    let f = Fixture::new();
    let archive = Archive::new(f.0.clone());
    let week = Week::parse("2026-W40").unwrap();
    archive.append(&week, &["one".to_owned()]).unwrap();
    let outcome = pack(&archive, &week.plain(), |source, len, staged| {
        archive.append(&week, &["two".to_owned()])?;
        compress(source, len, staged)
    })
    .unwrap();
    assert_eq!(outcome, Some(IssueKind::Changed));
    assert_eq!(fs::read(f.0.join(week.plain())).unwrap(), b"one\ntwo\n");
    assert_eq!(fs::read_dir(&f.0).unwrap().count(), 1);
}

#[test]
fn an_unresolved_write_fences_publication_of_an_already_staged_week() {
    let f = Fixture::new();
    let archive = Archive::new(f.0.clone());
    let week = Week::parse("2026-W40").unwrap();
    archive.append(&week, &["in doubt".to_owned()]).unwrap();
    let outcome = pack(&archive, &week.plain(), |source, len, staged| {
        compress(source, len, staged)?;
        archive.writer()?.hold_for_recovery();
        Ok(())
    })
    .unwrap();
    assert_eq!(outcome, Some(IssueKind::RecoveryPending));
    assert_eq!(fs::read(f.0.join(week.plain())).unwrap(), b"in doubt\n");
    assert_eq!(fs::read_dir(&f.0).unwrap().count(), 1);
}

#[test]
fn keeps_the_plain_file_when_the_staged_bytes_do_not_match() {
    let f = Fixture::new();
    let archive = Archive::new(f.0.clone());
    let week = Week::parse("2026-W40").unwrap();
    archive.append(&week, &["original".to_owned()]).unwrap();
    let outcome = pack(&archive, &week.plain(), |_, _, staged| {
        let mut encoder = GzEncoder::new(staged, Compression::default());
        encoder.write_all(b"not the original\n")?;
        encoder.finish()?;
        Ok(())
    })
    .unwrap();
    assert_eq!(outcome, Some(IssueKind::Mismatch));
    assert_eq!(fs::read(f.0.join(week.plain())).unwrap(), b"original\n");
    assert_eq!(fs::read_dir(&f.0).unwrap().count(), 1);
}

#[test]
fn publication_never_replaces_a_competing_gzip_name() {
    let f = Fixture::new();
    let archive = Archive::new(f.0.clone());
    let week = Week::parse("2026-W40").unwrap();
    let packed = f.0.join("2026-W40.jsonl.gz");
    archive.append(&week, &["original".to_owned()]).unwrap();
    let outcome = pack(&archive, &week.plain(), |source, len, staged| {
        compress(source, len, staged)?;
        fs::write(&packed, b"competing")
    })
    .unwrap();
    assert_eq!(outcome, Some(IssueKind::AlreadyPacked));
    assert_eq!(fs::read(&packed).unwrap(), b"competing");
    assert_eq!(fs::read(f.0.join(week.plain())).unwrap(), b"original\n");
}
