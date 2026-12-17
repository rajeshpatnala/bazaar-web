#![allow(clippy::unwrap_used)]
use super::{keep, newest_kept_bhavcopy_date};

#[test]
fn newest_kept_date_counts_only_regular_zips_in_their_own_year_folder() {
    let data = tempfile::tempdir().unwrap();
    assert_eq!(newest_kept_bhavcopy_date(data.path()).unwrap(), None);
    let put = |year: &str, name: &str| {
        let dir = data.path().join("bhavcopy").join(year);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), b"x").unwrap();
    };
    put("2026", "BhavCopy_20260304_F.csv.zip");
    put("2026", "BhavCopy_20260305_F.csv.zip.tmp"); // stray temp
    put("2025", "BhavCopy_20260306_F.csv.zip"); // wrong year folder
    assert_eq!(
        newest_kept_bhavcopy_date(data.path()).unwrap(),
        chrono::NaiveDate::from_ymd_opt(2026, 3, 4)
    );
}

#[test]
fn keep_refuses_existing_target() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("kept.zip");
    std::fs::write(&real, b"already here").unwrap();

    let err = keep(&real, b"new bytes").unwrap_err();

    assert!(err.contains("already taken"), "names the rule: {err}");
    assert_eq!(
        std::fs::read(&real).unwrap(),
        b"already here",
        "never replaced"
    );
    let left: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["kept.zip"], "our temp file is removed");
}

#[test]
fn keep_uses_the_next_temp_name_and_gives_up_after_the_last() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("kept.zip");
    let stray = |n: u32| {
        let name = if n == 0 {
            "kept.zip.tmp".to_owned()
        } else {
            format!("kept.zip.{n}.tmp")
        };
        dir.path().join(name)
    };
    for n in 0..super::TMP_TRIES - 1 {
        std::fs::write(stray(n), b"stray").unwrap();
    }
    // One name left: it is used, then removed; the strays stay.
    keep(&real, b"new bytes").unwrap();
    assert_eq!(std::fs::read(&real).unwrap(), b"new bytes");
    std::fs::remove_file(&real).unwrap();
    // Every name taken: refused, nothing at the real name, strays untouched.
    std::fs::write(stray(super::TMP_TRIES - 1), b"stray").unwrap();
    let err = keep(&real, b"new bytes").unwrap_err();
    assert!(err.contains("temp file cannot be created"), "{err}");
    assert!(!real.exists());
    for n in 0..super::TMP_TRIES {
        assert_eq!(std::fs::read(stray(n)).unwrap(), b"stray");
    }
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        super::TMP_TRIES as usize
    );
}

#[test]
fn read_kept_refuses_a_file_over_the_download_cap() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kept.zip");
    std::fs::write(&path, [0_u8; 10]).unwrap();
    assert_eq!(super::read_kept(&path, 10).unwrap().len(), 10);
    assert!(super::read_kept(&path, 9).is_none());
}

#[test]
fn keep_writes_whole_file_when_name_is_free() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("kept.zip");
    keep(&real, b"new bytes").unwrap();
    assert_eq!(std::fs::read(&real).unwrap(), b"new bytes");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}
