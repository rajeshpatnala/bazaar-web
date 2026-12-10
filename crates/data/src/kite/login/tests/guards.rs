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

#[tokio::test]
async fn a_reply_after_the_cutoff_does_not_gain_a_day() {
    let rig = rig_with(ok_response().set_delay(Duration::from_millis(500))).await;
    rig.clock.set(ist(2026, 12, 10, 5, 59, 0));
    let state = rig.start();
    let (error, ()) = tokio::join!(rig.complete(REQUEST_TOKEN, &state), async {
        wait_for_request(&rig.server).await;
        rig.clock.set(ist(2026, 12, 10, 6, 1, 0));
    });
    assert_eq!(error, None);
    assert_eq!(rig.store.held().unwrap().1, ist(2026, 12, 10, 6, 0, 0));
}

#[tokio::test]
async fn a_busy_callback_still_uses_up_the_state() {
    let rig = rig().await;
    let state = rig.start();
    let step = rig.login.step.try_lock().unwrap(); // as `restore` or `logout` would
    assert_eq!(
        rig.complete(REQUEST_TOKEN, &state).await,
        Some(LoginError::Busy)
    );
    drop(step);
    assert_eq!(
        rig.complete(REQUEST_TOKEN, &state).await,
        Some(LoginError::NotStarted)
    );
}
