//! "0.2% · 11.4 MB" readout for the popover header and settings footer.
//! Sampled only while one of those windows is open and focused, and only when
//! "Show live CPU and RAM telemetry" is on (ADR-0048).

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

/// The sampled numbers, ticking every [`INTERVAL`] while the owning window is focused and
/// "Show live CPU and RAM telemetry" is on. Views are notified only when the text they
/// show would change, so an idle app redraws nothing (ADR-0048).
pub struct TelemetryModel {
    pub data: Telemetry,
    /// `show_metrics` setting.
    pub enabled: bool,
    /// The owning window is key.
    active: bool,
    /// Last (cpu, mem) text views were notified for.
    shown: (String, String),
    ticker: Option<Task<()>>,
}

impl TelemetryModel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_activation(window, |this, window, cx| {
            this.active = window.is_window_active();
            this.update_ticker(cx);
        })
        .detach();
        cx.observe_global::<kestrel_module_api::AppSettings>(|this, cx| {
            let enabled = show_metrics(cx);
            if enabled != this.enabled {
                this.enabled = enabled;
                this.update_ticker(cx);
                cx.notify();
            }
        })
        .detach();
        let data = Telemetry::new();
        let mut this = Self {
            shown: (data.cpu_text(), data.mem_text()),
            data,
            enabled: show_metrics(cx),
            // A window being opened with focus becomes key right after; deactivation
            // pauses it.
            active: true,
            ticker: None,
        };
        this.update_ticker(cx);
        this
    }

    /// Run the ticker only while sampling is wanted; dropping the task stops it.
    fn update_ticker(&mut self, cx: &mut Context<Self>) {
        let want = self.enabled && self.active;
        if want == self.ticker.is_some() {
            return;
        }
        if !want {
            self.ticker = None;
            return;
        }
        // Restart the CPU window so a pause is not averaged into the next figure.
        self.data.prev = ProcessSample::now();
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(INTERVAL).await;
                let alive = this.update(cx, |this, cx| {
                    this.data.tick();
                    if this.take_changed() {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    /// Whether the shown text changed since the last call.
    fn take_changed(&mut self) -> bool {
        let now = (self.data.cpu_text(), self.data.mem_text());
        if now == self.shown {
            return false;
        }
        self.shown = now;
        true
    }
}

fn show_metrics(cx: &gpui::App) -> bool {
    kestrel_module_api::settings_ref(cx).is_none_or(|s| s.show_metrics)
}

/// How a [`TelemetryText`] spells the numbers.
#[derive(Clone, Copy)]
pub enum TelemetryFormat {
    /// "0.2% · 11.4 MB" (popover header).
    CpuMem,
    /// "11.4 MB RAM · 0.2% CPU" (settings sidebar).
    MemCpu,
    /// "0.2% CPU · 11.4 MB RAM" (launcher footer).
    CpuMemLabeled,
}

/// A ticking "0.2% CPU · 11 MB RAM" view for a module window's footer
/// (`shell::telemetry_view`); `None` when telemetry is turned off.
pub fn footer_view(window: &mut Window, cx: &mut gpui::App) -> Option<gpui::AnyView> {
    use gpui::AppContext;
    if !show_metrics(cx) {
        return None;
    }
    let model = cx.new(|cx| TelemetryModel::new(window, cx));
    Some(
        cx.new(|cx| TelemetryText::new(model, TelemetryFormat::CpuMemLabeled, cx))
            .into(),
    )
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
        let model = self.model.read(cx);
        if !model.enabled {
            return div();
        }
        let t = &model.data;
        let text = match self.format {
            TelemetryFormat::CpuMem => format!("{} · {}", t.cpu_text(), t.mem_text()),
            TelemetryFormat::MemCpu => format!("{} RAM · {} CPU", t.mem_text(), t.cpu_text()),
            TelemetryFormat::CpuMemLabeled => {
                format!("{} CPU · {} RAM", t.cpu_text(), t.mem_text())
            }
        };
        div()
            .t_mono_sm()
            .text_color(c.on_surface_variant)
            .child(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_text_does_not_notify() {
        let mut data = Telemetry::new();
        data.cpu_percent = 0.0;
        data.footprint_bytes = 10 << 20;
        let mut m = TelemetryModel {
            shown: (data.cpu_text(), data.mem_text()),
            data,
            enabled: true,
            active: true,
            ticker: None,
        };
        assert!(!m.take_changed());
        // A few KB more is still "10.0 MB": no redraw.
        m.data.footprint_bytes += 4096;
        assert!(!m.take_changed());
        m.data.cpu_percent = 0.3;
        assert!(m.take_changed());
        assert!(!m.take_changed());
    }
}
