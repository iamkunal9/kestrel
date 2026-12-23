//! App icons for launcher rows: rendered by the OS off the main thread, decoded to a
//! `RenderImage` (never GPUI's asset cache, which is never evicted) and kept in a small
//! LRU. Files and folders get their system icon too, never a content thumbnail (ADR-0076).

use gpui::{App, AppContext, Global, RenderImage};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// About two screens of app rows; 64×64 BGRA ≈ 16 KB each.
const CAPACITY: usize = 32;

enum Slot {
    Loading,
    Ready(Arc<RenderImage>),
    Missing,
}

#[derive(Default)]
pub struct Icons {
    slots: HashMap<PathBuf, Slot>,
    /// Least recently used first.
    order: VecDeque<PathBuf>,
}
impl Global for Icons {}

impl Icons {
    fn touch(&mut self, path: &Path) {
        if let Some(i) = self.order.iter().position(|p| p == path)
            && let Some(p) = self.order.remove(i)
        {
            self.order.push_back(p);
        }
    }

    fn insert(&mut self, path: PathBuf, slot: Slot) {
        if !self.slots.contains_key(&path) {
            self.order.push_back(path.clone());
        }
        self.slots.insert(path, slot);
        while self.order.len() > CAPACITY {
            if let Some(old) = self.order.pop_front() {
                self.slots.remove(&old);
            }
        }
    }
}

/// The system icon of the item at `path` if it is loaded; otherwise starts loading it and
/// calls `loaded` on the main thread when it is ready.
pub fn app_icon(
    path: &Path,
    loaded: impl FnOnce(&mut App) + 'static,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let icons = cx.default_global::<Icons>();
    match icons.slots.get(path) {
        Some(Slot::Ready(img)) => {
            let img = img.clone();
            icons.touch(path);
            return Some(img);
        }
        Some(Slot::Loading | Slot::Missing) => return None,
        None => {}
    }
    icons.insert(path.to_path_buf(), Slot::Loading);
    let owned = path.to_path_buf();
    let px = kestrel_ui::theme::launcher::APP_ICON_PX;
    cx.spawn(async move |cx| {
        let p = owned.clone();
        let image = cx
            .background_spawn(async move {
                let png = kestrel_platform::fsindex::icon_png(&p, px)?;
                let (w, h, bgra) = kestrel_platform::clipboard::thumbnail(&png, px)?;
                let buf = image::RgbaImage::from_raw(w, h, bgra)?;
                Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
            })
            .await;
        cx.update(|cx| {
            let icons = cx.default_global::<Icons>();
            // Still wanted (not evicted or cleared meanwhile)?
            if matches!(icons.slots.get(&owned), Some(Slot::Loading)) {
                icons.slots.insert(
                    owned,
                    match image {
                        Some(img) => Slot::Ready(img),
                        None => Slot::Missing,
                    },
                );
                loaded(cx);
            }
        });
    })
    .detach();
    None
}

/// Drop every cached icon (the launcher has been closed for a while).
pub fn clear(cx: &mut App) {
    if cx.has_global::<Icons>() {
        cx.set_global(Icons::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_keeps_the_most_recent() {
        let mut icons = Icons::default();
        for i in 0..CAPACITY {
            icons.insert(PathBuf::from(format!("/A{i}.app")), Slot::Missing);
        }
        icons.touch(Path::new("/A0.app"));
        icons.insert(PathBuf::from("/new.app"), Slot::Loading);
        assert_eq!(icons.slots.len(), CAPACITY);
        assert!(icons.slots.contains_key(Path::new("/A0.app")), "touched");
        assert!(!icons.slots.contains_key(Path::new("/A1.app")), "evicted");
        assert!(icons.slots.contains_key(Path::new("/new.app")));
    }
}
