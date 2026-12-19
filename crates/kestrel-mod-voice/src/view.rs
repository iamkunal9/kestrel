//! Popover card and the "Voice & Models" settings pane (designs: QuipBarMenuPopover,
//! QuipBarSettings). The design's "WhisperFlow Wrapper" card is "Cloud
//! (OpenAI-compatible)" (ADR-0032).

use crate::dictation::{self, DownloadView, KeyState};
use crate::engine::{KEYCHAIN_ACCOUNT, KEYCHAIN_SERVICE, engine_label};
use crate::models::{self, CATALOG};
use crate::settings::{
    DEFAULT_BASE_URL, DEFAULT_CLOUD_MODEL, EngineKind, VoiceSettings, set_voice_settings,
    voice_settings,
};
use crate::{TOGGLE_DEFAULT, TOGGLE_HOTKEY, globe};
use gpui::{
    AnyElement, App, AppContext, Entity, Global, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, WindowId, div,
    prelude::FluentBuilder, px,
};
use kestrel_module_api::shell;
use kestrel_platform::{Permission, permissions, voice};
use kestrel_ui::components::{
    ButtonKind, Tone, badge, button, card, checkbox, choice_card, icon_tile, keycap, list_group,
    list_row, muted, pane_header, section_title,
};
use kestrel_ui::text_field::TextField;
use kestrel_ui::theme::space;
use kestrel_ui::{Theme, Typography};

pub const WHISPER_BUILT: bool = cfg!(feature = "whisper");

fn shortcut_label(cx: &App) -> String {
    shell::hotkey_label(TOGGLE_HOTKEY, cx).unwrap_or_else(|| {
        kestrel_platform::Chord::parse(TOGGLE_DEFAULT).map_or_else(String::new, |c| c.label())
    })
}

pub fn card_view(_window: &mut Window, cx: &mut App) -> AnyElement {
    let t = Theme::get(cx);
    let c = t.colors;
    let s = voice_settings(cx);
    let busy = dictation::is_busy(cx);
    let listening = dictation::is_listening(cx);
    let key = if s.hold_fn {
        "fn".to_owned()
    } else {
        shortcut_label(cx)
    };
    card(&t)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(space::XS)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::XS)
                        .child(icon_tile(&t, "mic", 24., true))
                        .child(div().t_title_md().text_color(c.on_surface).child("Voice")),
                )
                .child(keycap(&t, key)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(space::XS)
                .pt(space::XS)
                .child(div().min_w_0().truncate().child(muted(
                    &t,
                    dictation::status_text(cx).unwrap_or_else(|| engine_label(&s)),
                )))
                .child(
                    div()
                        .id("voice-dictate")
                        .flex_none()
                        .t_label_sm()
                        .text_color(c.action)
                        .cursor_pointer()
                        .when(busy && !listening, |d| d.opacity(0.5))
                        .child(if listening { "Stop" } else { "Dictate" })
                        .on_click(|_, _, cx| {
                            shell::close_popover(cx);
                            dictation::toggle(cx);
                        }),
                ),
        )
        .into_any_element()
}

// ------------------------------------------------------------------ settings pane

/// Text fields belong to one settings window; recreated when a new window opens.
struct Fields {
    window: WindowId,
    base: Entity<TextField>,
    model: Entity<TextField>,
    key: Entity<TextField>,
}
impl Global for Fields {}

/// Result of the last Globe-key / API-key action, shown under the section.
#[derive(Default)]
struct PaneNote(Option<String>);
impl Global for PaneNote {}

fn note(text: impl Into<String>, cx: &mut App) {
    cx.set_global(PaneNote(Some(text.into())));
    cx.refresh_windows();
}

fn fields(
    window: &mut Window,
    cx: &mut App,
) -> (Entity<TextField>, Entity<TextField>, Entity<TextField>) {
    let id = window.window_handle().window_id();
    if let Some(f) = cx.try_global::<Fields>().filter(|f| f.window == id) {
        return (f.base.clone(), f.model.clone(), f.key.clone());
    }
    let s = voice_settings(cx);
    let base = cx.new(|cx| {
        TextField::new(window, cx, s.cloud_base_url.clone(), DEFAULT_BASE_URL).on_commit(
            |text, _, cx| {
                let text = text.trim();
                let text = if text.is_empty() {
                    DEFAULT_BASE_URL
                } else {
                    text
                };
                // https:// only (http:// for a server on this Mac), ADR-0059.
                if let Err(e) = crate::cloud::origin(text) {
                    let current = voice_settings(cx).cloud_base_url;
                    if let Some(f) = cx.try_global::<Fields>().map(|f| f.base.clone()) {
                        f.update(cx, |f, cx| f.set_text(current, cx));
                    }
                    return note(format!("Not saved: {e}"), cx);
                }
                let text = text.to_owned();
                set_voice_settings(cx, |s| s.cloud_base_url = text);
                // The key is bound to the old origin: show whether it still applies.
                dictation::refresh_key(cx);
            },
        )
    });
    let model = cx.new(|cx| {
        TextField::new(window, cx, s.cloud_model.clone(), DEFAULT_CLOUD_MODEL).on_commit(
            |text, _, cx| {
                let text = text.trim().to_owned();
                set_voice_settings(cx, |s| {
                    s.cloud_model = if text.is_empty() {
                        DEFAULT_CLOUD_MODEL.into()
                    } else {
                        text
                    }
                })
            },
        )
    });
    let key = cx.new(|cx| {
        TextField::new(window, cx, "", "Paste API key, then press Return")
            .masked(true)
            .on_commit(|text, _, cx| {
                let text = text.trim();
                if text.is_empty() {
                    return;
                }
                save_key(text.to_owned(), cx);
                if let Some(f) = cx.try_global::<Fields>().map(|f| f.key.clone()) {
                    f.update(cx, |f, cx| f.set_text("", cx));
                }
            })
    });
    cx.set_global(Fields {
        window: id,
        base: base.clone(),
        model: model.clone(),
        key: key.clone(),
    });
    (base, model, key)
}

/// Keychain writes can block on a system prompt: run them off the main thread, then
/// re-read whether a key exists (H6). The key is stored bound to the current base URL's
/// origin and is never sent anywhere else (ADR-0059).
fn save_key(text: String, cx: &mut App) {
    let origin = match crate::cloud::origin(&voice_settings(cx).cloud_base_url) {
        Ok(o) => o,
        Err(e) => return note(format!("Key not saved: {e}"), cx),
    };
    if !crate::cloud::valid_key(&text) {
        return note(
            "Key not saved: it contains spaces or control characters",
            cx,
        );
    }
    let value = crate::cloud::bind_key(&origin, &text);
    keychain_op(
        move || voice::secret_set(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT, &value),
        "API key saved to the Keychain",
        cx,
    );
}

fn delete_key(cx: &mut App) {
    keychain_op(
        || voice::secret_delete(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT),
        "API key removed from the Keychain",
        cx,
    );
}

fn keychain_op(
    op: impl FnOnce() -> Result<(), kestrel_platform::PlatformError> + Send + 'static,
    done: &'static str,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        let result = cx.background_spawn(async move { op() }).await;
        cx.update(|cx| {
            match result {
                Ok(()) => note(done, cx),
                Err(e) => note(e.to_string(), cx),
            }
            dictation::refresh_key(cx);
        });
    })
    .detach();
}

/// The settings window the pane last rendered in and when: a new window re-reads the
/// Keychain; a reopened pane re-reads model files and the Globe key off the main thread.
struct PaneWindow(WindowId, std::time::Instant);
impl Global for PaneWindow {}

fn engine_card(
    t: &Theme,
    kind: EngineKind,
    s: &VoiceSettings,
    title: &'static str,
    tag: &'static str,
    body: &'static str,
    enabled: bool,
) -> impl IntoElement {
    let selected = s.engine == kind;
    let c = t.colors;
    // Zero basis width: GPUI text reports its unwrapped width as min-content, which would
    // otherwise widen the row (and the settings scroll area) past the window.
    choice_card(t, SharedString::from(format!("engine-{kind:?}")), selected)
        .w(px(0.))
        .p(space::MD)
        .gap(space::XS)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(space::XS)
                .child(
                    div()
                        .min_w_0()
                        .t_title_md()
                        .text_color(c.on_surface)
                        .child(title),
                )
                .child(if selected {
                    badge(t, "Active", Tone::Accent)
                } else {
                    badge(t, tag, Tone::Neutral)
                }),
        )
        .child(muted(t, body))
        .when(!enabled, |d| d.opacity(0.5).cursor_default())
        .when(enabled, |d| {
            d.on_click(move |_, _, cx| set_voice_settings(cx, |s| s.engine = kind))
        })
}

fn check_row(
    t: &Theme,
    id: &'static str,
    first: bool,
    (label, note): (&'static str, Option<&'static str>),
    checked: bool,
    enabled: bool,
    toggle: impl Fn(&mut VoiceSettings) + 'static,
) -> impl IntoElement {
    let c = t.colors;
    div()
        .id(id)
        .when(enabled, |d| {
            d.cursor_pointer().on_click(move |_, _, cx| {
                set_voice_settings(cx, &toggle);
                dictation::retry_fn_monitor(cx);
            })
        })
        .child(
            list_row(t, first)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .w(px(0.)) // wrap instead of widening the pane
                        .child(div().t_body_md().text_color(c.on_surface).child(label))
                        .children(note.map(|n| muted(t, n))),
                )
                .child(checkbox(t, checked, enabled)),
        )
}

fn field_row(t: &Theme, first: bool, label: &'static str, field: impl IntoElement) -> gpui::Div {
    list_row(t, first)
        .child(
            div()
                .w(space::SECTION * 3.)
                .flex_none()
                .t_body_md()
                .text_color(t.colors.on_surface)
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(field))
}

fn model_action(
    t: &Theme,
    spec: &'static models::ModelSpec,
    s: &VoiceSettings,
    cx: &App,
) -> AnyElement {
    let c = t.colors;
    let id = |what: &str| SharedString::from(format!("model-{what}-{}", spec.id));
    match dictation::download_view(spec.id, cx) {
        DownloadView::Running { received } => {
            let pct = (received as f64 / spec.bytes as f64 * 100.0).min(100.0);
            return div()
                .flex()
                .items_center()
                .gap(space::SM)
                .child(
                    div()
                        .t_mono_sm()
                        .text_color(c.on_surface_variant)
                        .child(format!("{pct:.0}%")),
                )
                .child(
                    button(t, id("cancel"), "Cancel", ButtonKind::Secondary)
                        .on_click(move |_, _, cx| dictation::cancel_download(spec.id, cx)),
                )
                .into_any_element();
        }
        DownloadView::Failed(err) => {
            return div()
                .flex()
                .items_center()
                .gap(space::SM)
                .child(div().t_body_sm().text_color(c.error).truncate().child(err))
                .child(
                    button(t, id("retry"), "Retry", ButtonKind::Secondary)
                        .on_click(move |_, _, cx| dictation::start_download(spec, cx)),
                )
                .into_any_element();
        }
        DownloadView::None => {}
    }
    let disk = dictation::model_disk(spec.id, cx);
    if disk.installed {
        let active = s.whisper_model == spec.id;
        return div()
            .flex()
            .items_center()
            .gap(space::SM)
            .child(if active {
                badge(t, "Active", Tone::Accent).into_any_element()
            } else {
                button(t, id("use"), "Use", ButtonKind::Secondary)
                    .on_click(move |_, _, cx| {
                        set_voice_settings(cx, |s| s.whisper_model = spec.id.into())
                    })
                    .into_any_element()
            })
            .child(badge(t, "Installed", Tone::Neutral))
            .child(
                button(t, id("delete"), "Delete", ButtonKind::Secondary)
                    .on_click(move |_, _, cx| dictation::delete_model(spec, cx)),
            )
            .into_any_element();
    }
    let label = if disk.partial > 0 {
        "Resume"
    } else {
        "Download"
    };
    button(t, id("download"), label, ButtonKind::Secondary)
        .on_click(move |_, _, cx| dictation::start_download(spec, cx))
        .into_any_element()
}

/// A paragraph that wraps to the pane instead of widening it.
fn para(el: impl IntoElement) -> gpui::Div {
    div().flex().child(div().flex_1().w(px(0.)).child(el))
}

/// Computed once: `$HOME` and the data dir do not change while running.
fn models_dir_label() -> SharedString {
    static LABEL: std::sync::OnceLock<SharedString> = std::sync::OnceLock::new();
    LABEL
        .get_or_init(|| {
            let dir = models::dir().display().to_string();
            match std::env::var("HOME") {
                Ok(home) if dir.starts_with(&home) => format!("~{}", &dir[home.len()..]),
                _ => dir,
            }
            .into()
        })
        .clone()
}

/// The pane counts as (re)opened when it renders in a new settings window or after not
/// rendering for longer than the shell's 2 s telemetry tick.
const PANE_GAP: std::time::Duration = std::time::Duration::from_secs(3);

pub fn pane_view(window: &mut Window, cx: &mut App) -> AnyElement {
    let t = Theme::get(cx);
    let c = t.colors;
    let s = voice_settings(cx);
    let window_id = window.window_handle().window_id();
    let now = std::time::Instant::now();
    let seen = cx.try_global::<PaneWindow>().map(|w| (w.0, w.1));
    if seen.is_none_or(|(w, _)| w != window_id) {
        dictation::refresh_key(cx);
        dictation::refresh_speech(cx);
    }
    if seen.is_none_or(|(w, at)| w != window_id || now - at > PANE_GAP) {
        // Background work; the results re-render the pane.
        dictation::refresh_disk(cx);
    }
    cx.set_global(PaneWindow(window_id, now));
    // `None` while the background check runs: show the card as available meanwhile.
    let apple = dictation::speech_engine(cx);
    let fn_ok = kestrel_module_api::permissions::granted(Permission::InputMonitoring, cx)
        || kestrel_module_api::permissions::granted(Permission::Accessibility, cx);
    let pane_note = cx.try_global::<PaneNote>().and_then(|n| n.0.clone());
    let last_error = cx
        .try_global::<dictation::Voice>()
        .and_then(|v| v.last_error.clone());

    let apple_body = match apple {
        None => "Apple's on-device recognizer. Checking this Mac…",
        Some(voice::SpeechEngine::Transcriber) => {
            "Apple SpeechTranscriber in a system service: no download, no model RAM in Kestrel."
        }
        Some(voice::SpeechEngine::Legacy) => {
            "On-device SFSpeechRecognizer (macOS 26 adds the newer, more accurate model)."
        }
        Some(voice::SpeechEngine::Unavailable) => {
            "On-device speech recognition is unavailable on this Mac."
        }
    };
    let engines = div()
        .flex()
        .gap(space::SM)
        .child(engine_card(
            &t,
            EngineKind::Apple,
            &s,
            "Apple On-Device",
            "Default · Private",
            apple_body,
            apple != Some(voice::SpeechEngine::Unavailable),
        ))
        .child(engine_card(
            &t,
            EngineKind::Whisper,
            &s,
            "Local whisper.cpp",
            if WHISPER_BUILT {
                "Offline · Metal"
            } else {
                "Not in this build"
            },
            "Zero cloud calls. Runs quantized GGML models on the Apple Silicon GPU.",
            WHISPER_BUILT,
        ))
        .child(engine_card(
            &t,
            EngineKind::Cloud,
            &s,
            "Cloud (OpenAI-compatible)",
            "Network",
            "OpenAI, Groq or any /audio/transcriptions endpoint. Key kept in the Keychain.",
            true,
        ));

    let cloud = (s.engine == EngineKind::Cloud).then(|| {
        let (base, model, key) = fields(window, cx);
        let has_key = dictation::has_key(cx);
        div()
            .flex()
            .flex_col()
            .gap(space::SM)
            .child(section_title(&t, "Cloud Provider"))
            .child(
                list_group(&t)
                    .child(field_row(&t, true, "Base URL", base))
                    .child(field_row(&t, false, "Model", model))
                    .child(field_row(&t, false, "API key", key).child(if has_key
                        == Some(KeyState::Ready)
                    {
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .child(badge(&t, "In Keychain", Tone::Neutral))
                            .child(
                                button(&t, "voice-key-remove", "Remove", ButtonKind::Secondary)
                                    .on_click(|_, _, cx| delete_key(cx)),
                            )
                            .into_any_element()
                    } else if has_key == Some(KeyState::OtherProvider) {
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .child(badge(&t, "Saved for another URL", Tone::Neutral))
                            .child(
                                button(&t, "voice-key-remove", "Remove", ButtonKind::Secondary)
                                    .on_click(|_, _, cx| delete_key(cx)),
                            )
                            .into_any_element()
                    } else if has_key.is_none() {
                        badge(&t, "Checking…", Tone::Neutral).into_any_element()
                    } else {
                        badge(&t, "No key", Tone::Neutral).into_any_element()
                    })),
            )
            .child(para(muted(
                &t,
                "Groq: https://api.groq.com/openai/v1 with whisper-large-v3-turbo. HTTPS only (http:// for a server on this Mac). The key is used only with the URL it was saved for. Audio is uploaded when you finish or retry a dictation.",
            )))
    });

    let model_rows = list_group(&t).children(CATALOG.iter().enumerate().map(|(i, spec)| {
        list_row(&t, i == 0)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .w(px(0.)) // wrap instead of widening the pane
                    .min_w_0()
                    .child(
                        div()
                            .t_title_md()
                            .text_color(c.on_surface)
                            .child(format!("whisper-{}", spec.id)),
                    )
                    .child(
                        div()
                            .t_mono_sm()
                            .text_color(c.on_surface_variant)
                            .child(format!(
                                "{} · {}",
                                models::size_label(spec.bytes),
                                spec.note
                            )),
                    ),
            )
            .child(model_action(&t, spec, &s, cx))
    }));

    let (globe_now, globe_backup) = globe::cached().unwrap_or((None, None));
    let globe_row = list_row(&t, true)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .w(px(0.)) // wrap instead of widening the pane
                .child(div().t_body_md().text_color(c.on_surface).child("Globe (fn) key action"))
                .child(muted(
                    &t,
                    format!(
                        "{}. A short press runs it; set Do Nothing so taps never open the emoji picker.",
                        globe::label(globe_now)
                    ),
                )),
        )
        .child(
            div()
                .flex()
                .gap(space::SM)
                .flex_none()
                .when(globe_now != Some(globe::DO_NOTHING), |d| {
                    d.child(
                        button(&t, "globe-set", "Set Globe key to Do Nothing", ButtonKind::Primary)
                            .on_click(|_, _, cx| match globe::set_do_nothing() {
                                Ok(true) => note("Globe key set to Do Nothing", cx),
                                Ok(false) => note("Saved. Takes effect after you log out and back in", cx),
                                Err(e) => note(e, cx),
                            }),
                    )
                })
                .children(globe_backup.map(|orig| {
                    button(
                        &t,
                        "globe-restore",
                        format!("Restore {}", globe::label(orig)),
                        ButtonKind::Secondary,
                    )
                    .on_click(|_, _, cx| match globe::restore() {
                        Ok(true) => note("Globe key restored", cx),
                        Ok(false) => note("Restored. Takes effect after you log out and back in", cx),
                        Err(e) => note(e, cx),
                    })
                })),
        );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(space::LG)
        .child(pane_header(
            &t,
            "Voice & Models",
            "Hold fn to dictate, release to paste at the cursor. Audio stays in RAM.",
            Some(keycap(&t, "Hold fn").into_any_element()),
        ))
        .when(s.hold_fn && !fn_ok, |d| {
            d.child(
                list_group(&t).child(
                    list_row(&t, true)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .w(px(0.)) // wrap instead of widening the pane
                                .child(div().t_body_md().text_color(c.on_surface).child("Hold fn needs Input Monitoring"))
                                .child(muted(&t, "Kestrel only listens for the fn key and never changes your typing.")),
                        )
                        .child(
                            button(&t, "voice-im", "Grant…", ButtonKind::Primary).on_click(|_, _, _| {
                                permissions::request(Permission::InputMonitoring);
                                permissions::open_settings(Permission::InputMonitoring);
                            }),
                        ),
                ),
            )
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(space::SM)
                .child(section_title(&t, "Transcription Engine"))
                .child(engines),
        )
        .children(cloud)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(space::SM)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(section_title(&t, "On-Device Models"))
                        .child(div().t_mono_sm().text_color(c.on_surface_variant).child(models_dir_label())),
                )
                .child(model_rows)
                .when(!WHISPER_BUILT, |d| {
                    d.child(para(muted(&t, "Used by Local whisper.cpp, which this build leaves out (cargo feature `whisper`).")))
                }),
        )
        .child(
            list_group(&t)
                .child(check_row(&t, "voice-hold-fn", true, ("Hold fn key to dictate (release to paste)", None), s.hold_fn, true, |s| s.hold_fn = !s.hold_fn))
                .child(check_row(&t, "voice-restore", false, ("Restore clipboard after pasting", Some("Otherwise the dictation stays on the clipboard")), s.restore_clipboard, true, |s| s.restore_clipboard = !s.restore_clipboard))
                .child(check_row(&t, "voice-metal", false, ("Use Apple Silicon Metal GPU acceleration", Some("Local whisper.cpp only")), s.metal, WHISPER_BUILT, |s| s.metal = !s.metal))
                .child(
                    list_row(&t, false)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .w(px(0.)) // wrap instead of widening the pane
                                .child(div().t_body_md().text_color(c.on_surface).child("Toggle dictation shortcut"))
                                .child(muted(&t, "For keyboards without fn. Change it in General.")),
                        )
                        .child(keycap(&t, shortcut_label(cx))),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(space::SM)
                .child(section_title(&t, "Globe Key"))
                .child(list_group(&t).child(globe_row)),
        )
        .children(pane_note.map(|n| para(muted(&t, n))))
        .children(last_error.map(|e| {
            div()
                .flex()
                .items_center()
                .gap(space::SM)
                .child(
                    div()
                        .flex_1()
                        .w(px(0.)) // wrap instead of widening the pane
                        .t_body_sm()
                        .text_color(c.error)
                        .child(format!("Last dictation failed: {e}")),
                )
                .when(dictation::can_retry(cx), |d| {
                    d.child(
                        button(&t, "voice-retry", "Retry", ButtonKind::Secondary)
                            .on_click(|_, _, cx| dictation::retry(cx)),
                    )
                })
        }))
        .into_any_element()
}
