//! The ONLY place modules are registered (ADR-0005). Order = popover card order and
//! settings sidebar order. To add a module: create `crates/kestrel-mod-x`, add a cargo
//! feature in this crate's Cargo.toml, and add one line here.

use kestrel_module_api::ModuleRegistry;

pub fn register_all(registry: &mut ModuleRegistry) {
    #[cfg(feature = "voice")]
    registry.register(kestrel_mod_voice::VoiceModule);
    #[cfg(feature = "capture")]
    registry.register(kestrel_mod_capture::CaptureModule);
    #[cfg(feature = "awake")]
    registry.register(kestrel_mod_awake::AwakeModule);
    #[cfg(feature = "clipboard")]
    registry.register(kestrel_mod_clipboard::ClipboardModule);
    #[cfg(feature = "launcher")]
    registry.register(kestrel_mod_launcher::LauncherModule);
    let _ = registry;
}
