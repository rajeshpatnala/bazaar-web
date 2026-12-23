//! Developer tests for special sessions (AC-506). Same fakes as the parent module.

use super::*;

const MUHURAT_HOURS: &str = "start = \"18:00\"\nend = \"19:00\"\n";

/// The fixture calendar with the muhurat moved from Saturday 7 November to `date`, plus `extra`.
fn muhurat_on(date: &str, extra: &str) -> Hours {
    let from = "date = \"2026-11-07\"";
    assert_eq!(SHORT_DAY.matches(from).count(), 1);
    let toml = SHORT_DAY.replacen(from, &format!("date = \"{date}\""), 1) + extra;
    Hours {
        toml: Box::leak(toml.into_boxed_str()),
        ..SHORT
    }
}

#[tokio::test]
async fn special_session_half_hours_and_holiday_ac506() {
    // Only one of start and end: the calendar is refused, naming the missing one.
    assert_eq!(SHORT_DAY.matches(MUHURAT_HOURS).count(), 1);
    for (given, missing) in [
        ("start = \"18:00\"\n", "end"),
        ("end = \"19:00\"\n", "start"),
    ] {
        let error = parse_str::<CalendarConfig>(&SHORT_DAY.replacen(MUHURAT_HOURS, given, 1))
            .expect_err("refused")
            .to_string();
        let key = format!("special_session[0].{missing}");
        assert!(error.contains(&key), "{given}: {error}");
        assert!(error.contains("2026-11-07"), "{given}: {error}");
    }

    // A Monday listed as a holiday: the special session is its only trading.
    let monday = day(11, 9);
    let holiday = "\n[[holiday]]\ndate = \"2026-11-09\"\nsegments = [\"equity\"]\n\
                   kind = \"trading\"\nname = \"made up\"\n";
    let rig = rig_at(
        muhurat_on("2026-11-09", holiday),
        ist(day(11, 20), 12, 0, 0),
    )
    .await;
    let report = rig.fetch(&daily(monday, monday)).await.unwrap();
    assert_eq!(rig.store.closes(), vec![ist(monday, 19, 0, 0)]);
    assert_eq!(report.gaps, Vec::new());
}

/// A special session that ends before the regular 14:00 close stamps the daily bar with its own end.
#[tokio::test]
async fn special_session_daily_bar_closes_at_early_special_end_ac506() {
    let saturday = day(11, 7);
    assert_eq!(SHORT_DAY.matches(MUHURAT_HOURS).count(), 1);
    let toml = SHORT_DAY.replacen(MUHURAT_HOURS, "start = \"11:00\"\nend = \"12:00\"\n", 1);
    let hours = Hours {
        toml: Box::leak(toml.into_boxed_str()),
        ..SHORT
    };
    let rig = rig_at(hours, ist(day(11, 20), 12, 0, 0)).await;
    let report = rig.fetch(&daily(saturday, saturday)).await.unwrap();
    assert_eq!(rig.store.closes(), vec![ist(saturday, 12, 0, 0)]);
    assert_eq!(report.gaps, Vec::new());
}

/// A second row for a date and segment would silently replace the first one's hours.
#[test]
fn special_session_duplicate_date_refuses_load_ac506() {
    let second = "\n[[special_session]]\ndate = \"2026-11-07\"\nsegments = [\"equity\"]\n\
                  kind = \"other\"\nstart = \"09:00\"\nend = \"10:00\"\nlive_data = true\n\
                  source = \"synthetic\"\nverified_on = \"2026-01-01\"\n";
    let error = parse_str::<CalendarConfig>(&format!("{SHORT_DAY}{second}"))
        .expect_err("refused")
        .to_string();
    assert!(error.contains("special_session[2].date"), "{error}");
    assert!(error.contains("duplicate"), "{error}");
    assert!(error.contains("2026-11-07"), "{error}");
}

/// Only a mock may lack live data; any other such session would be stored as real bars, so the
/// calendar does not load and nothing can be fetched from it.
#[test]
fn special_session_not_live_data_gives_no_bars() {
    let live = "kind = \"muhurat\"\nstart = \"18:00\"\nend = \"19:00\"\nlive_data = true\n";
    assert_eq!(SHORT_DAY.matches(live).count(), 1);
    for kind in ["muhurat", "budget", "other"] {
        let dead = live
            .replace("muhurat", kind)
            .replace("live_data = true", "live_data = false");
        let error = parse_str::<CalendarConfig>(&SHORT_DAY.replacen(live, &dead, 1))
            .expect_err("refused")
            .to_string();
        assert!(error.contains("special_session[0].live_data"), "{error}");
        assert!(error.contains("2026-11-07"), "{error}");
    }
}

/// On a day that also has regular trading, how the two combine is unknown.
#[tokio::test]
async fn special_session_beside_regular_trading_refuses_ac506() {
    let friday = day(11, 6);
    let rig = rig_at(muhurat_on("2026-11-06", ""), ist(day(11, 20), 12, 0, 0)).await;
    let result = rig.fetch(&daily(friday, friday)).await;
    assert!(
        matches!(
            &result,
            Err(CandleFetchError::Calendar(CalendarError::NoSession { date, .. }))
                if *date == friday
        ),
        "{result:?}"
    );
    assert_eq!(rig.requests().await.len(), 0);
}
