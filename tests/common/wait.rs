//! Waiting in tests. The tests in `src` use this file too.

/// Waits while the condition is true. After a minute the test fails and says which
/// condition that was, instead of waiting forever. That is a real minute, also in tests
/// with a paused clock.
macro_rules! wait_while {
    (@ $condition:expr, $pause:expr) => {{
        let longest = std::time::Duration::from_secs(60);
        let began = std::time::Instant::now();
        while $condition {
            assert!(
                began.elapsed() < longest,
                "still true after {longest:?}: {}",
                stringify!($condition)
            );
            $pause;
        }
    }};
    (sync: $condition:expr) => {
        wait_while!(@ $condition, std::thread::sleep(std::time::Duration::from_millis(5)))
    };
    ($condition:expr, $pause:expr) => {
        wait_while!(@ $condition, tokio::time::sleep($pause).await)
    };
    ($condition:expr) => {
        wait_while!($condition, std::time::Duration::from_millis(5))
    };
}
