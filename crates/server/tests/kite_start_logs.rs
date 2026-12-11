//! LIVE slice 7b, AC-77: what server start logs about a bad key or token file.
//! Alone in its own test binary, so the global subscriber sees every task and thread.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;
mod kite_start_rig;

use std::sync::{Arc, Mutex};

use common::body_bytes;
use kite_start_rig::{
    CALLBACK, Dir, KEY, KEY_FILE, LOGIN_URL, SECRET, SECRET_FILE, STATUS, TOKEN, TOKEN_FILE, app,
    bad_cases, chmod, clock, ist, start,
};
use tracing_subscriber::{EnvFilter, fmt::MakeWriter};

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl Buf {
    fn take(&self) -> String {
        String::from_utf8_lossy(&std::mem::take(&mut *self.0.lock().unwrap())).into_owned()
    }
}

impl std::io::Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Buf {
    type Writer = Buf;
    fn make_writer(&'a self) -> Buf {
        self.clone()
    }
}

/// Not the whole value and not its first eight characters.
fn assert_no_value(text: &str, case: &str) {
    for value in [KEY, SECRET, TOKEN] {
        assert!(
            !text.contains(&value[..8]),
            "{case}: leaked {value}:\n{text}"
        );
    }
}

/// One line, visible at the default `info` level, that names `file` (if any) and `rule`.
fn assert_names(out: &str, file: Option<&str>, rule: &str, case: &str) {
    let named = out.lines().any(|line| {
        let visible = [" INFO ", " WARN ", " ERROR "]
            .iter()
            .any(|level| line.contains(level));
        let squashed = line.to_lowercase().replace('_', "");
        visible && squashed.contains(rule) && file.is_none_or(|f| line.contains(f))
    });
    assert!(named, "{case}: no line names {file:?} and {rule}:\n{out}");
}

#[tokio::test]
async fn server_start_bad_key_file_logs_no_value() {
    let buf = Buf::default();
    tracing_subscriber::fmt()
        .with_writer(buf.clone())
        .with_ansi(false)
        .with_env_filter(EnvFilter::new("trace"))
        .init();

    for bad in bad_cases() {
        let case = bad.name;
        let dir = Dir::new();
        dir.token(ist(6, 6, 0));
        (bad.broken)(&dir);
        buf.take();
        let clock = clock();
        let kite = start(&dir.path, &clock).await;
        let out = buf.take();
        assert!(kite.is_none(), "{case}");
        assert_names(&out, bad.file, bad.rule, case);
        // Only the file at fault is blamed.
        if let Some(file) = bad.file
            && case != "both missing"
        {
            let other = if file == KEY_FILE {
                SECRET_FILE
            } else {
                KEY_FILE
            };
            assert!(!out.contains(other), "{case}: also names {other}:\n{out}");
        }
        assert_no_value(&out, case);

        let app = app(kite, &clock);
        let cookie = app.login().await;
        for (route, session) in [
            (STATUS, Some(cookie.as_str())),
            (LOGIN_URL, Some(cookie.as_str())),
            (CALLBACK, None),
        ] {
            let body = body_bytes(app.get(route, session).await).await;
            assert_no_value(&String::from_utf8_lossy(&body), case);
        }
        assert_no_value(&buf.take(), case);
    }

    // A value that is itself the reason for the refusal: too long to be a key.
    let dir = Dir::new();
    dir.write(SECRET_FILE, &SECRET.repeat(300));
    buf.take();
    assert!(start(&dir.path, &clock()).await.is_none(), "oversized");
    let out = buf.take();
    assert_names(&out, Some(SECRET_FILE), "toolarge", "oversized secret");
    assert_no_value(&out, "oversized secret");

    // Good keys: nothing about them is logged, and a refused token is named without its value.
    let tokens: [(&str, Option<&str>, fn(&Dir)); 5] = [
        ("good token", None, |d| d.token(ist(6, 6, 0))),
        ("expired token", None, |d| d.token(ist(5, 6, 0))),
        ("token not json", Some("badjson"), |d| {
            d.write(TOKEN_FILE, TOKEN);
        }),
        ("token wrong version", Some("version"), |d| {
            let body = format!(r#"{{"version":9,"access_token":"{TOKEN}"}}"#);
            d.write(TOKEN_FILE, &body);
        }),
        ("token too open", Some("filemode"), |d| {
            d.token(ist(6, 6, 0));
            chmod(&d.path.join(TOKEN_FILE), 0o644);
        }),
    ];
    for (case, rule, prepare) in tokens {
        let dir = Dir::new();
        prepare(&dir);
        buf.take();
        assert!(start(&dir.path, &clock()).await.is_some(), "{case}");
        let out = buf.take();
        if let Some(rule) = rule {
            assert_names(&out, Some(TOKEN_FILE), rule, case);
        }
        assert_no_value(&out, case);
    }
}
