#![allow(clippy::unwrap_used)]
use bazaar_cli::commands::bhavcopy_kept::read_kept;

#[test]
fn read_kept_refuses_a_directory_and_a_missing_path() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(read_kept(dir.path(), 1 << 20), None, "a folder is no file");
    assert_eq!(read_kept(&dir.path().join("none.zip"), 1 << 20), None);
}

#[cfg(unix)]
#[test]
fn read_kept_refuses_a_symlink_to_a_small_file() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target.zip");
    std::fs::write(&target, b"small").unwrap();
    let link = dir.path().join("link.zip");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    assert_eq!(read_kept(&link, 1 << 20), None, "a symlink is not followed");
    assert_eq!(read_kept(&target, 1 << 20).unwrap(), b"small");
}
