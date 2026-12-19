//! "0.2% · 11.4 MB" readout for the popover header and settings footer.
//! Sampled only while one of those windows is open.

use gpui::{Context, Entity, IntoElement, ParentElement, Render, Styled, Task, Window, div};
use kestrel_platform::ProcessSample;
use kestrel_ui::{Theme, Typography};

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

/// The sampled numbers, ticking every [`INTERVAL`] for as long as the owning window lives.
pub struct TelemetryModel {
    pub data: Telemetry,
    _ticker: Task<()>,
}

impl TelemetryModel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(INTERVAL).await;
                let alive = this.update(cx, |this, cx| {
                    this.data.tick();
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        Self {
            data: Telemetry::new(),
            _ticker: ticker,
        }
    }
}

/// How a [`TelemetryText`] spells the numbers.
#[derive(Clone, Copy)]
pub enum TelemetryFormat {
    /// "0.2% · 11.4 MB" (popover header).
    CpuMem,
    /// "11.4 MB RAM · 0.2% CPU" (settings sidebar).
    MemCpu,
    /// "11.4 MB footprint · 0 background webviews" (General pane).
    Footprint,
}

/// A small view of its own, so a tick re-renders only this text and the window root;
/// sibling views drawn with `Entity::cached` are reused (ADR-0048).
pub struct TelemetryText {
    model: Entity<TelemetryModel>,
    format: TelemetryFormat,
}

impl TelemetryText {
    pub fn new(
        model: Entity<TelemetryModel>,
        format: TelemetryFormat,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        Self { model, format }
    }
}

impl Render for TelemetryText {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = Theme::get(cx).colors;
        let t = &self.model.read(cx).data;
        let text = match self.format {
            TelemetryFormat::CpuMem => format!("{} · {}", t.cpu_text(), t.mem_text()),
            TelemetryFormat::MemCpu => format!("{} RAM · {} CPU", t.mem_text(), t.cpu_text()),
            TelemetryFormat::Footprint => {
                format!("{} footprint · 0 background webviews", t.mem_text())
            }
        };
        div()
            .t_mono_sm()
            .text_color(c.on_surface_variant)
            .child(text)
    }
}
