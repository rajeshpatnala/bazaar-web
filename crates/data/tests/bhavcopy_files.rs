//! Slice 11a2 acceptance tests, public API: URL (AC-111) and unzip bounds (AC-112); parse is `bhavcopy_parse.rs`.
//! No network at all. The HTTP side is in `src/bhavcopy/tests/download.rs`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    // Names in errors are compared through `to_string`, so any bounded text type works.
    clippy::cmp_owned,
    clippy::implicit_clone,
    unreachable_pub,
    dead_code
)]

#[path = "common/bhavcopy_kit.rs"]
mod kit;

use bazaar_core::config::NseSection;
use bazaar_data::bhavcopy::{BhavcopyError, MAX_UNZIPPED_BYTES, bhavcopy_url, unzip_bhavcopy};
use kit::{CSV, ENTRY, Member, day, file_date};

const HOST: &str = "archive.example.test";

fn nse(template: &str) -> NseSection {
    NseSection {
        allowed_hosts: vec![HOST.to_owned()],
        bhavcopy_url_template: template.to_owned(),
        banlist_url_template: format!("https://{HOST}/ban_{{ddmmyyyy}}.csv"),
        request_timeout_secs: 5,
        max_download_bytes: 1 << 20,
    }
}

#[test]
fn bhavcopy_url_from_template_only_ac111() {
    let cfg = nse("https://archive.example.test/x/cm_{yyyymmdd}_F.csv.zip");
    let url = bhavcopy_url(&cfg, day(2026, 3, 5)).unwrap();
    assert_eq!(
        url.to_string(),
        "https://archive.example.test/x/cm_20260305_F.csv.zip"
    );
    // A different template gives a different URL: nothing about the path is built in.
    let cfg = nse("https://archive.example.test/other/{yyyymmdd}.zip");
    let url = bhavcopy_url(&cfg, day(2027, 12, 31)).unwrap();
    assert_eq!(
        url.to_string(),
        "https://archive.example.test/other/20271231.zip"
    );
}

#[test]
fn bhavcopy_url_from_template_only_refuses_host_not_allowed_ac111() {
    for template in [
        "https://evil.example.test/{yyyymmdd}.zip",
        "https://archive.example.test.evil.test/{yyyymmdd}.zip",
        "https://sub.archive.example.test/{yyyymmdd}.zip",
        "https://archive.example.test@evil.example.test/{yyyymmdd}.zip",
        "https://user:pw@archive.example.test/{yyyymmdd}.zip",
        "https://archive.example.test:8443/{yyyymmdd}.zip",
        "http://archive.example.test/{yyyymmdd}.zip",
        "file:///etc/{yyyymmdd}.zip",
        "not a url {yyyymmdd}",
    ] {
        let got = bhavcopy_url(&nse(template), file_date());
        assert!(
            matches!(got, Err(BhavcopyError::DisallowedUrl { .. })),
            "{template}: {got:?}"
        );
    }
    let mut none_allowed = nse("https://archive.example.test/{yyyymmdd}.zip");
    none_allowed.allowed_hosts.clear();
    let got = bhavcopy_url(&none_allowed, file_date());
    assert!(
        matches!(got, Err(BhavcopyError::DisallowedUrl { .. })),
        "{got:?}"
    );
}

fn unzip(bytes: &[u8]) -> Result<Vec<u8>, BhavcopyError> {
    unzip_bhavcopy(bytes, ENTRY)
}

fn deflated(data: &[u8], declared: Option<u32>) -> Vec<u8> {
    kit::zip(&[Member {
        name: ENTRY,
        data,
        declared,
        deflate: true,
    }])
}

fn max_unzipped() -> usize {
    usize::try_from(MAX_UNZIPPED_BYTES).unwrap()
}

#[test]
fn bhavcopy_limits_are_finite_and_roomy_ac112() {
    // A real daily file is a few MB and a few thousand rows.
    assert!((4 << 20..=256 << 20).contains(&max_unzipped()));
}

#[test]
fn bhavcopy_download_and_unzip_bounded_size_at_cap_and_one_over_ac112() {
    let mut data = vec![b'a'; max_unzipped()];
    assert_eq!(unzip(&deflated(&data, None)).unwrap().len(), data.len());
    data.push(b'a');
    let got = unzip(&deflated(&data, None)).map(|v| v.len());
    assert!(
        matches!(got, Err(BhavcopyError::UncompressedTooLarge { .. })),
        "{got:?}"
    );
}

#[test]
fn bhavcopy_download_and_unzip_bounded_real_bytes_not_declared_size_ac112() {
    let big = vec![b'a'; max_unzipped() + 1];
    let got = unzip(&deflated(&big, Some(10))).map(|v| v.len());
    assert!(
        matches!(got, Err(BhavcopyError::UncompressedTooLarge { .. })),
        "{got:?}"
    );
}

#[test]
fn bhavcopy_unzip_reads_stored_and_deflated_entries_ac112() {
    // The real archive is deflated; stored-only support would refuse every real file.
    for zip in [kit::zipped(CSV), deflated(CSV.as_bytes(), None)] {
        assert_eq!(unzip(&zip).unwrap(), CSV.as_bytes());
    }
}

#[test]
fn bhavcopy_download_and_unzip_bounded_refuses_extra_entries_ac112() {
    let two = kit::zip(&[
        Member::stored(ENTRY, CSV.as_bytes()),
        Member::stored("second.csv", b"x\n"),
    ]);
    let got = unzip(&two);
    assert!(
        matches!(got, Err(BhavcopyError::TooManyEntries { .. })),
        "{got:?}"
    );
}

#[test]
fn bhavcopy_unzip_refuses_duplicate_entry_names() {
    // Two entries with the expected name but different contents: refused by the entry-count rule,
    // never "first wins" or "last wins".
    let dup = kit::zip(&[
        Member::stored(ENTRY, CSV.as_bytes()),
        Member::stored(ENTRY, b"other,content\n"),
    ]);
    let got = unzip(&dup);
    assert!(
        matches!(got, Err(BhavcopyError::TooManyEntries { .. })),
        "{got:?}"
    );
}

#[test]
fn fake_end_record_in_comment_is_refused() {
    // A real two-entry archive whose comment holds a complete fake end record claiming one entry.
    // A parser that scans backwards for the end marker would believe the fake and never see the
    // second record. The rule: the end marker counts only if eocd + 22 + comment_len == zip.len(),
    // and a non-empty comment is refused. The refusal is the entry-count rule (TooManyEntries).
    let real = kit::zip(&[
        Member::stored(ENTRY, CSV.as_bytes()),
        Member::stored("second.csv", b"x\n"),
    ]);
    let fake = kit::zip(&[Member::stored(ENTRY, CSV.as_bytes())]);
    let fake_eocd = fake[fake.len() - 22..].to_vec();
    assert_eq!(&fake_eocd[..4], &[0x50, 0x4b, 0x05, 0x06]);
    let mut crafted = real.clone();
    let at = crafted.len() - 2;
    crafted[at..].copy_from_slice(&u16::try_from(fake_eocd.len()).unwrap().to_le_bytes());
    crafted.extend_from_slice(&fake_eocd);
    let got = unzip(&crafted);
    assert!(
        matches!(got, Err(BhavcopyError::TooManyEntries { .. })),
        "{got:?}"
    );
}

#[test]
fn bhavcopy_unzip_refuses_nonempty_comment_and_trailing_bytes() {
    // Rule: the end marker counts only if eocd + 22 + comment_len == zip.len(), and a non-empty
    // comment is refused. Both cases are refused as BadZip (not accepted, not another variant).
    let good = kit::zipped(CSV);
    assert!(unzip(&good).is_ok(), "control");

    // (a) a plain, non-empty archive comment: length field says 5 and 5 bytes follow.
    let mut commented = good.clone();
    let at = commented.len() - 2;
    commented[at..].copy_from_slice(&5u16.to_le_bytes());
    commented.extend_from_slice(b"hello");
    let got = unzip(&commented);
    assert!(
        matches!(got, Err(BhavcopyError::BadZip { .. })),
        "comment: {got:?}"
    );

    // (b) extra bytes after the end record, comment length still 0.
    let mut trailing = good.clone();
    trailing.extend_from_slice(b"junk");
    let got = unzip(&trailing);
    assert!(
        matches!(got, Err(BhavcopyError::BadZip { .. })),
        "trailing: {got:?}"
    );
}

#[test]
fn bhavcopy_unzip_refuses_duplicate_hidden_behind_comment_end_record() {
    // The real attack: two entries with the SAME name; the real end record's comment holds a fake
    // end record (total 1) whose directory offset points at the SECOND directory record. A
    // backwards scan believes the fake and sees one entry with the right name. Must be refused.
    let real = kit::zip(&[
        Member::stored(ENTRY, CSV.as_bytes()),
        Member::stored(ENTRY, b"other,content\n"),
    ]);
    let eocd_at = real.len() - 22;
    assert_eq!(&real[eocd_at..eocd_at + 4], &[0x50, 0x4b, 0x05, 0x06]);
    let rec = u32::try_from(46 + ENTRY.len()).unwrap();
    let cd_off = u32::from_le_bytes(real[eocd_at + 16..eocd_at + 20].try_into().unwrap());
    let mut fake = real[eocd_at..].to_vec();
    fake[8..10].copy_from_slice(&1u16.to_le_bytes());
    fake[10..12].copy_from_slice(&1u16.to_le_bytes());
    fake[12..16].copy_from_slice(&rec.to_le_bytes());
    fake[16..20].copy_from_slice(&(cd_off + rec).to_le_bytes());
    let mut crafted = real.clone();
    let at = crafted.len() - 2;
    crafted[at..].copy_from_slice(&22u16.to_le_bytes());
    crafted.extend_from_slice(&fake);
    // Refused by the directory-end rule (BadZip: the end record carries a non-empty comment),
    // not accepted via the fake record.
    let got = unzip(&crafted);
    assert!(matches!(got, Err(BhavcopyError::BadZip { .. })), "{got:?}");
}

#[test]
fn bhavcopy_unzip_refuses_fake_end_record_library_would_skip() {
    // A real two-entry archive whose end record's comment holds a fake end marker copied from the
    // real one ("files on this disk" 1 but total 2). Our own scan believes the fake and refuses
    // it first (the real end record is not the last 22 bytes): BadZip. This test does NOT reach
    // the library-view checks; the duplicate-behind-fake test below does.
    let real = kit::zip(&[
        Member::stored(ENTRY, CSV.as_bytes()),
        Member::stored("other.csv", b"other,content\n"),
    ]);
    assert!(
        unzip(&real).is_err(),
        "control: two entries are refused anyway"
    );
    let eocd_at = real.len() - 22;
    assert_eq!(&real[eocd_at..eocd_at + 4], &[0x50, 0x4b, 0x05, 0x06]);
    let mut fake = real[eocd_at..].to_vec();
    fake[8..10].copy_from_slice(&1u16.to_le_bytes()); // files on this disk (wrong: total is 2)
    let mut crafted = real.clone();
    let at = crafted.len() - 2;
    crafted[at..].copy_from_slice(&22u16.to_le_bytes());
    crafted.extend_from_slice(&fake);
    let got = unzip(&crafted);
    assert!(matches!(got, Err(BhavcopyError::BadZip { .. })), "{got:?}");
}

#[test]
fn bhavcopy_unzip_refuses_duplicate_behind_fake_end_record_library_skips() {
    // Two entries with the SAME name. The real end record's comment holds a fake end record that
    // passes our own scan (total 1, the directory from the second record to the fake, comment 0)
    // but fails the zip library's checks (files on this disk 2, total 1), so the library skips it
    // and reads the real two-entry directory. Only the checks on the end record the library
    // settled on (non-empty comment, or a directory start that differs from our scan) refuse this:
    // BadZip, not accepted, not another variant.
    let real = kit::zip(&[
        Member::stored(ENTRY, CSV.as_bytes()),
        Member::stored(ENTRY, b"other,content\n"),
    ]);
    let eocd_at = real.len() - 22;
    assert_eq!(&real[eocd_at..eocd_at + 4], &[0x50, 0x4b, 0x05, 0x06]);
    let rec = 46 + ENTRY.len();
    let cd_off = usize::try_from(u32::from_le_bytes(
        real[eocd_at + 16..eocd_at + 20].try_into().unwrap(),
    ))
    .unwrap();
    let second = cd_off + rec;
    let fake_at = eocd_at + 22;
    let mut fake = real[eocd_at..].to_vec();
    fake[8..10].copy_from_slice(&2u16.to_le_bytes()); // files on this disk: library skips
    fake[10..12].copy_from_slice(&1u16.to_le_bytes()); // total
    fake[12..16].copy_from_slice(&u32::try_from(fake_at - second).unwrap().to_le_bytes());
    fake[16..20].copy_from_slice(&u32::try_from(second).unwrap().to_le_bytes());
    fake[20..22].copy_from_slice(&0u16.to_le_bytes());
    let mut crafted = real.clone();
    let at = crafted.len() - 2;
    crafted[at..].copy_from_slice(&22u16.to_le_bytes());
    crafted.extend_from_slice(&fake);
    let got = unzip(&crafted);
    assert!(matches!(got, Err(BhavcopyError::BadZip { .. })), "{got:?}");
}

#[test]
fn bhavcopy_unzip_refuses_bad_archives_ac112() {
    let good = kit::zipped(CSV);
    assert!(unzip(&good).is_ok(), "control");
    // One data byte flipped: the CRC no longer matches.
    let mut bad_crc = good.clone();
    bad_crc[30 + ENTRY.len() + 5] ^= 1;
    let cases: [(&str, Vec<u8>); 5] = [
        ("empty input", Vec::new()),
        ("html error page", b"<html>blocked</html>".to_vec()),
        ("cut in half", good[..good.len() / 2].to_vec()),
        ("no entries", kit::zip(&[])),
        ("bad crc", bad_crc),
    ];
    for (what, bytes) in cases {
        let got = unzip(&bytes);
        assert!(
            matches!(got, Err(BhavcopyError::BadZip { .. })),
            "{what}: {got:?}"
        );
    }
}

#[test]
fn bhavcopy_entry_name_never_a_path_ac112() {
    for name in [
        "../../escape.csv".to_owned(),
        format!("../{ENTRY}"),
        format!("/tmp/{ENTRY}"),
        format!("dir/{ENTRY}"),
        format!("dir\\{ENTRY}"),
        format!("..\\{ENTRY}"),
        format!("{ENTRY}\0.txt"),
        format!("\0{ENTRY}"),
        "other.csv".to_owned(),
        "run.sh".to_owned(),
    ] {
        let got = unzip(&kit::zip(&[Member::stored(&name, CSV.as_bytes())]));
        assert!(
            matches!(got, Err(BhavcopyError::BadEntryName { .. })),
            "{name}: {got:?}"
        );
    }
}

#[test]
fn bhavcopy_entry_name_error_never_echoes_input_ac112() {
    for name in ["Z".repeat(60_000), "\u{1b}[2J\ngone.csv".to_owned()] {
        let got = unzip(&kit::zip(&[Member::stored(&name, CSV.as_bytes())]));
        let Err(e @ BhavcopyError::BadEntryName { .. }) = got else {
            panic!("not refused by the entry-name rule");
        };
        for shown in [e.to_string(), format!("{e:?}")] {
            assert!(shown.len() < 500, "{} bytes", shown.len());
            assert!(!shown.chars().any(char::is_control), "{shown:?}");
        }
    }
}
