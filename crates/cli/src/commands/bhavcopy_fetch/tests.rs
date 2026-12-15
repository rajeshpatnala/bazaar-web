#![allow(clippy::unwrap_used)]
use super::check_name_free;
use chrono::NaiveDate;

fn day() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 3, 5).unwrap()
}

#[test]
fn name_check_gives_an_accurate_reason_and_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    // Nothing there: free.
    assert!(check_name_free(&dir.path().join("a.zip"), day()).is_ok());
    // A file there: the already-kept rule.
    std::fs::write(dir.path().join("b.zip"), b"x").unwrap();
    let err = check_name_free(&dir.path().join("b.zip"), day()).unwrap_err();
    assert_eq!(err.step(), "keep");
    assert!(err.to_string().contains("already kept"), "{err}");
    // A regular file where the year folder should be: the path rule, not "already kept".
    std::fs::write(dir.path().join("year"), b"x").unwrap();
    let err = check_name_free(&dir.path().join("year").join("c.zip"), day()).unwrap_err();
    assert_eq!(err.step(), "keep");
    assert!(err.to_string().contains("not a plain folder"), "{err}");
    assert!(!err.to_string().contains("already kept"), "{err}");
}

#[test]
fn name_check_fails_closed_on_any_other_error() {
    // A NUL byte in the path makes the probe fail with InvalidInput, not NotFound.
    let err = check_name_free(std::path::Path::new("bad\0name.zip"), day()).unwrap_err();
    assert_eq!(err.step(), "keep");
    assert!(err.to_string().contains("could not be checked"), "{err}");
    assert!(!err.to_string().contains("already kept"), "{err}");
}
