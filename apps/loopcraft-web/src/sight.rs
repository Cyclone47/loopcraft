//! The browser's accessibility preferences, which interface scale, high contrast and reduce
//! motion follow unless the user set them in Settings: `prefers-reduced-motion`, and
//! `forced-colors` or `prefers-contrast: more` for high contrast. Browsers report no text size of
//! the system's, so the interface scale stays as it comes. Each media query wakes the app when it
//! changes; reading one costs nothing, so they are read on the interface thread.

use std::cell::Cell;
use std::rc::Rc;

use loopcraft_ui_egui::{SystemSettingsHost, SystemSight};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::MediaQueryList;

pub struct BrowserSight {
    reduce_motion: Option<MediaQueryList>,
    forced_colors: Option<MediaQueryList>,
    more_contrast: Option<MediaQueryList>,
    /// Something changed since the last answer (true at first: the first answer is owed).
    changed: Rc<Cell<bool>>,
    /// Kept alive for as long as the queries call them.
    _listeners: Vec<Closure<dyn FnMut()>>,
}

impl BrowserSight {
    pub fn new(ctx: eframe::egui::Context) -> Self {
        let window = web_sys::window();
        let query = |media: &str| window.as_ref().and_then(|w| w.match_media(media).ok().flatten());
        let (reduce_motion, forced_colors, more_contrast) =
            (query("(prefers-reduced-motion: reduce)"), query("(forced-colors: active)"), query("(prefers-contrast: more)"));
        let changed = Rc::new(Cell::new(true));
        let mut listeners = Vec::new();
        for list in [&reduce_motion, &forced_colors, &more_contrast].into_iter().flatten() {
            let (changed, ctx) = (changed.clone(), ctx.clone());
            let listener = Closure::<dyn FnMut()>::new(move || {
                changed.set(true);
                ctx.request_repaint();
            });
            if list.add_event_listener_with_callback("change", listener.as_ref().unchecked_ref()).is_ok() {
                listeners.push(listener);
            }
        }
        BrowserSight { reduce_motion, forced_colors, more_contrast, changed, _listeners: listeners }
    }
}

impl SystemSettingsHost for BrowserSight {
    fn poll(&mut self) -> Option<SystemSight> {
        if !self.changed.replace(false) {
            return None;
        }
        let matches = |list: &Option<MediaQueryList>| list.as_ref().map(MediaQueryList::matches);
        let high_contrast = match (matches(&self.forced_colors), matches(&self.more_contrast)) {
            (None, None) => None,
            (forced, more) => Some(forced.unwrap_or(false) || more.unwrap_or(false)),
        };
        Some(SystemSight { high_contrast, text_scale: None, reduce_motion: matches(&self.reduce_motion), text_scale_in_window: false })
    }
}
