use super::super::*;

#[tokio::test(start_paused = true)]
async fn slots_are_spaced_by_the_rate_per_bucket() {
    let limiter = Limiter::new(2, 10, 4, 8).unwrap();
    let start = Instant::now();
    for _ in 0..3 {
        limiter.acquire(Bucket::Historical).await.unwrap();
    }
    assert_eq!(start.elapsed(), Duration::from_millis(1002));
    let start = Instant::now();
    for _ in 0..5 {
        limiter.acquire(Bucket::Quote).await.unwrap();
    }
    assert_eq!(start.elapsed(), Duration::from_millis(1004));
    let start = Instant::now();
    for _ in 0..11 {
        limiter.acquire(Bucket::Default).await.unwrap();
    }
    assert_eq!(start.elapsed(), Duration::from_millis(1010));
}

#[tokio::test(start_paused = true)]
async fn the_queue_is_bounded_and_a_dropped_caller_frees_its_place() {
    let limiter = Limiter::new(1, 1, 1, 2).unwrap();
    limiter.acquire(Bucket::Default).await.unwrap();
    let waiters: Vec<_> = (0..2)
        .map(|_| {
            let limiter = Arc::clone(&limiter);
            tokio::spawn(async move { limiter.acquire(Bucket::Default).await })
        })
        .collect();
    tokio::task::yield_now().await;
    assert_eq!(limiter.acquire(Bucket::Default).await, Err(KiteError::Busy));
    // The other bucket is unaffected.
    limiter.acquire(Bucket::Historical).await.unwrap();
    waiters[0].abort();
    tokio::task::yield_now().await;
    assert!(limiter.acquire(Bucket::Default).await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn repeated_cancels_do_not_push_the_next_slot_ahead() {
    let limiter = Limiter::new(1, 1, 1, 8).unwrap();
    limiter.acquire(Bucket::Default).await.unwrap();
    let start = Instant::now();
    for _ in 0..5 {
        let l = Arc::clone(&limiter);
        let waiter = tokio::spawn(async move { l.acquire(Bucket::Default).await });
        tokio::task::yield_now().await;
        // The waiter really reserved a slot before it is cancelled.
        assert_eq!(lock(&limiter.default).waiting, 1);
        waiter.abort();
        let _ = waiter.await;
    }
    limiter.acquire(Bucket::Default).await.unwrap();
    // One interval (1.001 s) after the first call, not six.
    assert!(
        start.elapsed() <= Duration::from_millis(1002),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn zero_rate_or_queue_is_refused() {
    assert!(Limiter::new(0, 1, 1, 1).is_err());
    assert!(Limiter::new(1, 0, 1, 1).is_err());
    assert!(Limiter::new(1, 1, 0, 1).is_err());
    assert!(Limiter::new(1, 1, 1, 0).is_err());
}

#[test]
fn historical_paths_use_their_own_bucket() {
    assert_eq!(
        Bucket::for_path("/instruments/historical/1/day"),
        Bucket::Historical
    );
    assert_eq!(Bucket::for_path("/instruments"), Bucket::Default);
}

#[tokio::test(start_paused = true)]
async fn historical_rate_three_never_starts_four_calls_within_one_second() {
    let limiter = Limiter::new(3, 10, 1, 8).unwrap();
    let start = Instant::now();
    for _ in 0..4 {
        limiter.acquire(Bucket::Historical).await.unwrap();
    }
    // Three intervals of ceil(1e9/3) ns + 1 ms guard, on tokio's 1 ms timer: 1.004 s.
    // Without the guard the same run ends at 1.001 s.
    assert_eq!(start.elapsed(), Duration::from_millis(1004));
}

#[tokio::test(start_paused = true)]
async fn default_rate_ten_never_starts_eleven_calls_within_one_second() {
    let limiter = Limiter::new(3, 10, 1, 16).unwrap();
    let start = Instant::now();
    for _ in 0..11 {
        limiter.acquire(Bucket::Default).await.unwrap();
    }
    assert!(start.elapsed() > Duration::from_secs(1));
}
