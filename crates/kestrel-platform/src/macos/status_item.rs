//! Menu-bar icon via `NSStatusItem` (hand-rolled, ~80 LOC instead of `tray-icon`; ADR-0012).

use crate::{MenuEntry, StatusClick, StatusItemConfig};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{
    AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSImage, NSScreen, NSStatusBar, NSStatusItem, NSVariableStatusItemLength, NSWindow,
};
use objc2_foundation::{NSData, NSObjectProtocol, NSRect, NSSize, NSString, ns_string};

struct TargetIvars {
    clicks: async_channel::Sender<StatusClick>,
    picks: async_channel::Sender<u32>,
}

const EVENT_RIGHT_MOUSE_UP: usize = 4;
const MODIFIER_CONTROL: usize = 1 << 18;

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = TargetIvars]
    struct StatusTarget;

    unsafe impl NSObjectProtocol for StatusTarget {}

    impl StatusTarget {
        #[unsafe(method(clicked:))]
        fn clicked(&self, sender: &AnyObject) {
            // SAFETY: the sender is the NSStatusBarButton; `window` is a plain getter.
            let window: Option<Retained<NSWindow>> = unsafe { msg_send![sender, window] };
            if let Some(mut click) = window.and_then(|w| click_for(&w.frame(), self.mtm())) {
                click.secondary = is_secondary_click();
                let _ = self.ivars().clicks.try_send(click);
            }
        }

        #[unsafe(method(menuPicked:))]
        fn menu_picked(&self, sender: &AnyObject) {
            // SAFETY: the sender is the NSMenuItem we created; `tag` is a plain getter.
            let tag: isize = unsafe { msg_send![sender, tag] };
            let _ = self.ivars().picks.try_send(tag as u32);
        }
    }
);

/// Right mouse button, or a left click with Control held (the macOS convention).
fn is_secondary_click() -> bool {
    let Some(app) = objc2::runtime::AnyClass::get(c"NSApplication") else {
        return false;
    };
    // SAFETY: documented getters on the shared application and its current event.
    unsafe {
        let app: Option<Retained<AnyObject>> = msg_send![app, sharedApplication];
        let Some(app) = app else { return false };
        let event: Option<Retained<AnyObject>> = msg_send![&*app, currentEvent];
        let Some(event) = event else { return false };
        let kind: usize = msg_send![&*event, type];
        let flags: usize = msg_send![&*event, modifierFlags];
        kind == EVENT_RIGHT_MOUSE_UP || flags & MODIFIER_CONTROL != 0
    }
}

/// Convert the button's global (bottom-left origin) frame into display-local coords.
fn click_for(button: &NSRect, mtm: MainThreadMarker) -> Option<StatusClick> {
    let mid_x = button.origin.x + button.size.width / 2.0;
    NSScreen::screens(mtm).iter().find_map(|s| {
        let f = s.frame();
        (mid_x >= f.origin.x && mid_x < f.origin.x + f.size.width).then(|| {
            let top = f.origin.y + f.size.height;
            StatusClick {
                display_id: super::displays::screen_number(&s),
                button_x: (button.origin.x - f.origin.x) as f32,
                button_width: button.size.width as f32,
                menu_bar_bottom: (top - button.origin.y) as f32,
                display_width: f.size.width as f32,
                secondary: false,
            }
        })
    })
}

pub struct StatusItem {
    item: Retained<NSStatusItem>,
    _target: Retained<StatusTarget>,
}

impl StatusItem {
    pub fn install(
        config: StatusItemConfig,
        clicks: async_channel::Sender<StatusClick>,
        picks: async_channel::Sender<u32>,
    ) -> Self {
        let mtm = MainThreadMarker::new().expect("StatusItem::install must run on the main thread");
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let target = StatusTarget::alloc(mtm).set_ivars(TargetIvars { clicks, picks });
        // SAFETY: plain NSObject init on a freshly allocated instance.
        let target: Retained<StatusTarget> = unsafe { msg_send![super(target), init] };
        if let Some(button) = item.button(mtm) {
            BUTTON.with(|b| *b.borrow_mut() = objc2::rc::Weak::from_retained(&button));
            // Decode each SVG once; `set_active` swaps between the stored images.
            let normal = template_image(config.icon_svg);
            match &normal {
                Some(img) => button.setImage(Some(img)),
                None => button.setTitle(&NSString::from_str("K")),
            }
            if let (Some(n), Some(a)) = (normal, template_image(config.active_icon_svg)) {
                IMAGES.with(|i| *i.borrow_mut() = Some((n, a)));
            }
            button.setToolTip(Some(&NSString::from_str(config.tooltip)));
            // Tell a dev build apart from the installed app at a glance (ADR-0071).
            if crate::flavor::IS_DEV && button.image().is_some() {
                button.setTitle(ns_string!("dev"));
                button.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageLeft);
            }
            // SAFETY: target outlives the button (both owned by `StatusItem`).
            unsafe {
                button.setTarget(Some(&target));
                button.setAction(Some(sel!(clicked:)));
                // Fire on right-button release too, so right-click can show the menu.
                let mask: usize = (1 << 2) | (1 << 4); // LeftMouseUp | RightMouseUp
                let _: isize = msg_send![&*button, sendActionOn: mask];
            }
        }
        Self {
            item,
            _target: target,
        }
    }
}

impl StatusItem {
    /// Native context menu under the icon. Uses the standard "attach menu, click, detach"
    /// pattern so it opens exactly where system menu-bar menus open; runs modally and
    /// returns when the menu closes. Choices arrive on the picks channel.
    pub fn show_menu(&self, entries: &[MenuEntry]) {
        use objc2_app_kit::{NSControlStateValueOff, NSControlStateValueOn, NSMenu, NSMenuItem};
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let menu = NSMenu::initWithTitle(
            NSMenu::alloc(mtm),
            &NSString::from_str(crate::flavor::APP_NAME),
        );
        menu.setAutoenablesItems(false);
        for entry in entries {
            let item = match entry {
                MenuEntry::Separator => NSMenuItem::separatorItem(mtm),
                MenuEntry::Item {
                    tag,
                    title,
                    key,
                    checked,
                    enabled,
                } => {
                    // SAFETY: `menuPicked:` is implemented by StatusTarget, which outlives the
                    // menu (owned by `self`; the menu is detached before returning).
                    let item = unsafe {
                        NSMenuItem::initWithTitle_action_keyEquivalent(
                            NSMenuItem::alloc(mtm),
                            &NSString::from_str(title),
                            Some(sel!(menuPicked:)),
                            &NSString::from_str(key.unwrap_or("")),
                        )
                    };
                    // SAFETY: plain setters on a fresh item.
                    unsafe { item.setTarget(Some(&self._target)) };
                    item.setTag(*tag as isize);
                    // SAFETY: framework constants.
                    item.setState(if *checked {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    item.setEnabled(*enabled);
                    item
                }
            };
            menu.addItem(&item);
        }
        self.item.setMenu(Some(&menu));
        if let Some(button) = self.item.button(mtm) {
            // SAFETY: performClick with nil sender opens the attached menu (modal).
            unsafe { button.performClick(None) };
        }
        self.item.setMenu(None);
    }

    /// Current button position, for opening the popover from a hotkey.
    pub fn anchor(&self) -> Option<StatusClick> {
        let mtm = MainThreadMarker::new()?;
        let window = self.item.button(mtm)?.window()?;
        click_for(&window.frame(), mtm)
    }
}

impl Drop for StatusItem {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}

/// SVG → template NSImage (NSImage decodes SVG on macOS 14+); falls back to an SF Symbol.
fn template_image(svg: &[u8]) -> Option<Retained<NSImage>> {
    let data = NSData::with_bytes(svg);
    let img = NSImage::initWithData(NSImage::alloc(), &data).or_else(|| {
        NSImage::imageWithSystemSymbolName_accessibilityDescription(
            ns_string!("bird"),
            Some(ns_string!("Kestrel")),
        )
    })?;
    img.setSize(NSSize::new(18.0, 18.0));
    img.setTemplate(true);
    Some(img)
}

thread_local! {
    static BUTTON: std::cell::RefCell<objc2::rc::Weak<objc2_app_kit::NSStatusBarButton>> =
        std::cell::RefCell::new(objc2::rc::Weak::default());
    /// (normal, active) template images.
    static IMAGES: std::cell::RefCell<Option<(Retained<NSImage>, Retained<NSImage>)>> =
        const { std::cell::RefCell::new(None) };
}

/// Swap to the filled template glyph while something is active (e.g. a Keep Awake
/// session). Template images keep adapting to light/dark menu bars. Main thread only;
/// a no-op before `install`.
pub fn set_active(active: bool) {
    let Some(button) = BUTTON.with(|b| b.borrow().load()) else {
        return;
    };
    IMAGES.with(|i| {
        if let Some((normal, filled)) = &*i.borrow() {
            button.setImage(Some(if active { filled } else { normal }));
        }
    });
}

/// The user's accent colour (`NSColor.controlAccentColor`) as 0xRRGGBB in sRGB.
pub fn system_accent() -> Option<u32> {
    use objc2::runtime::AnyClass;
    let ns_color = AnyClass::get(c"NSColor")?;
    let space_cls = AnyClass::get(c"NSColorSpace")?;
    // SAFETY: documented class getters and conversions; all return autoreleased objects.
    unsafe {
        let accent: Option<Retained<AnyObject>> = msg_send![ns_color, controlAccentColor];
        let srgb: Option<Retained<AnyObject>> = msg_send![space_cls, sRGBColorSpace];
        let rgb: Option<Retained<AnyObject>> = msg_send![&*accent?, colorUsingColorSpace: &*srgb?];
        let rgb = rgb?;
        let ch = |v: f64| ((v.clamp(0.0, 1.0) * 255.0).round() as u32) & 0xFF;
        let r: f64 = msg_send![&*rgb, redComponent];
        let g: f64 = msg_send![&*rgb, greenComponent];
        let b: f64 = msg_send![&*rgb, blueComponent];
        Some(ch(r) << 16 | ch(g) << 8 | ch(b))
    }
}
