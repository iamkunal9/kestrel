//! "0.2% · 11.4 MB" readout for the popover header and settings footer.
//! Sampled only while one of those windows is open.

use kestrel_platform::ProcessSample;

pub struct Telemetry {
    prev: ProcessSample,
    pub cpu_percent: f32,
    pub footprint_bytes: u64,
}

impl Telemetry {
    pub fn new() -> Self {
        let s = ProcessSample::now();
        Self {
            prev: s,
            cpu_percent: 0.0,
            footprint_bytes: s.footprint_bytes,
        }
    }

    pub fn tick(&mut self) {
        let now = ProcessSample::now();
        self.cpu_percent = now.cpu_percent_since(&self.prev);
        self.footprint_bytes = now.footprint_bytes;
        self.prev = now;
    }

    pub fn cpu_text(&self) -> String {
        format!("{:.1}%", self.cpu_percent)
    }

    pub fn mem_text(&self) -> String {
        kestrel_core::format::megabytes(self.footprint_bytes)
    }
}

pub const INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
