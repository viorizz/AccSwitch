//! Telemetry seam. Disabled by default. This is intentionally a trait with a
//! no-op default implementation so an open-source, self-hostable backend
//! (Umami / Plausible CE) can be wired in later without touching core logic.
//!
//! v1 contract: no telemetry is ever emitted. The compiler is the witness —
//! there is no network call anywhere in the crate except inside this file's
//! future `Sink` impl, which is feature-gated and off by default.

#[allow(dead_code)]
pub trait Telemetry {
    fn record_switch(&self, platform: &str);
    fn enabled(&self) -> bool {
        false
    }
}

/// The default, always-off telemetry sink. Emits nothing, sends nothing.
pub struct Disabled;

impl Telemetry for Disabled {
    fn record_switch(&self, _platform: &str) {}
    fn enabled(&self) -> bool {
        false
    }
}
