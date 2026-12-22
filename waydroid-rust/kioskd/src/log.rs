use std::sync::OnceLock;
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();

/// Seconds since the supervisor started; every line carries it so the log
/// doubles as a boot profile.
pub fn elapsed() -> f64 {
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

#[macro_export]
macro_rules! info {
    ($($t:tt)*) => { println!("[{:8.2}s] {}", $crate::log::elapsed(), format_args!($($t)*)) };
}
#[macro_export]
macro_rules! warn {
    ($($t:tt)*) => { println!("[{:8.2}s] WARNING: {}", $crate::log::elapsed(), format_args!($($t)*)) };
}
