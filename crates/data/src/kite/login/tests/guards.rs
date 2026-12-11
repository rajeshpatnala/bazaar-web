//! Guards the acceptance tests could not see being removed.
use super::*;

#[test]
fn login_url_with_anything_added_is_refused() {
    for added in ["k/connect/login?x=1", "k/connect/login#f", ":pw@k/"] {
        let mut config = cfg("http://127.0.0.1:9");
        config.login_url = format!("https://{added}").replace('k', "kite.zerodha.com");
        let got = build(&config, &FakeStore::default(), &FakeClock::at(morning()));
        assert_eq!(got.err(), Some(LoginError::BadLoginUrl), "{added}");
    }
}

#[test]
fn login_url_off_the_zerodha_domain_is_refused_even_if_allowlisted() {
    for host in [
        "evil.example",
        "evilzerodha.com",
        "kite.zerodha.com.evil.example",
    ] {
        let mut config = cfg("http://127.0.0.1:9");
        config.allowed_hosts.push(host.to_owned());
        config.login_url = format!("https://{host}/connect/login");
        let got = build(&config, &FakeStore::default(), &FakeClock::at(morning()));
        assert_eq!(got.err(), Some(LoginError::BadLoginUrl), "{host}");
    }
}

#[test]
fn login_url_on_a_zerodha_host_off_the_allowlist_is_refused() {
    let mut config = cfg("http://127.0.0.1:9");
    config.login_url = "https://other.zerodha.com/connect/login".to_owned();
    let got = build(&config, &FakeStore::default(), &FakeClock::at(morning()));
    assert_eq!(got.err(), Some(LoginError::BadLoginUrl));
}

#[tokio::test]
async fn ac64_reply_across_cutoff_gains_no_day() {
    let rig = rig_with(ok_response().set_delay(Duration::from_millis(500))).await;
    rig.clock.set(ist(2026, 12, 10, 5, 59, 0));
    let state = rig.start();
    let (error, ()) = tokio::join!(rig.complete(REQUEST_TOKEN, &state), async {
        wait_for_request(&rig.server).await;
        rig.clock.set(ist(2026, 12, 10, 6, 1, 0));
    });
    assert_eq!(error, None);
    assert_eq!(rig.store.held().unwrap().1, ist(2026, 12, 10, 6, 0, 0));
    assert_eq!(rig.login.status(), LoginStatus::LoggedOut);
}

#[tokio::test]
async fn expires_at_is_given_only_while_the_token_is_valid() {
    let expiry = ist(2026, 12, 11, 6, 0, 0);
    let store = FakeStore::holding(OLD_ACCESS, expiry);
    let clock = FakeClock::at(morning());
    let login = build(&cfg("http://127.0.0.1:9"), &store, &clock).unwrap();
    assert_eq!(login.expires_at(), None, "nothing held yet");
    login.restore().await.unwrap();
    assert_eq!(login.expires_at(), Some(expiry));
    clock.set(expiry);
    assert_eq!(login.expires_at(), None, "expired");
}

#[tokio::test]
async fn a_busy_callback_still_uses_up_the_state() {
    let rig = rig().await;
    let state = rig.start();
    let step = rig.login.step.try_lock().unwrap(); // as `restore` or `logout` would
    let busy = rig.complete(REQUEST_TOKEN, &state).await;
    assert_eq!(busy, Some(LoginError::Busy));
    drop(step);
    let again = rig.complete(REQUEST_TOKEN, &state).await;
    assert_eq!(again, Some(LoginError::NotStarted));
}
