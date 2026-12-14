//! Design tokens: every colour and metric the panels use, in three themes that share one style
//! (flat faces with tight corners, line icons, one accent for what is lit, on, chosen or playing)
//! and differ only in their palettes. Charcoal, the default, is cool slate greys with a violet
//! accent (the app icon's colour) and a warm playhead; Dark is the same deeper towards blue-black;
//! Light is cool light greys with dark lettering and a deeper violet. Nothing is sampled from any
//! other application's screens (AGENTS.md §2).

use std::cell::Cell;

use craft_fonts_build::EmbeddedFace;
use egui::{Color32, Stroke};
use loopcraft_engine::Theme;

thread_local! {
    /// The UI is drawn on one thread; apps on threads side by side (tests) each have their own.
    static THEME: Cell<Theme> = const { Cell::new(Theme::Charcoal) };
    /// Settings ▸ General: high contrast, and reduce motion.
    static SIGHT: Cell<(bool, bool)> = const { Cell::new((false, false)) };
}

/// Switches high contrast (the tokens after `=>` in the table below) and reduced motion on or off.
pub fn set_sight(high_contrast: bool, reduce_motion: bool) {
    SIGHT.set((high_contrast, reduce_motion));
}

pub fn high_contrast() -> bool {
    SIGHT.get().0
}

/// Whether things fade and ease (hover lights, falling meters, smooth scrolling): not with reduce motion on.
pub fn eases() -> bool {
    !SIGHT.get().1
}

/// How long something that eases in takes: `secs`, or no time at all with reduce motion on.
pub fn motion(secs: f32) -> f32 {
    if eases() { secs } else { 0.0 }
}

/// Switches every token to `theme`.
pub fn set(theme: Theme) {
    THEME.set(theme);
}

pub fn current() -> Theme {
    THEME.get()
}

/// Each token is a function returning its colour in the active theme: `NAME: charcoal, dark, light;`.
/// A token that high contrast changes says what to after `=>`, again for each theme: lettering
/// goes to the far end, dim lettering and the outlines of controls come up to it, and the
/// mid-toned panels go down, so that lettering reads at 4.5:1 or better and the edge of
/// a control at 3:1 on every panel (the tests below hold the pairs).
macro_rules! tokens {
    ($($name:ident: $charcoal:expr, $dark:expr, $light:expr $(=> $sharp_charcoal:expr, $sharp_dark:expr, $sharp_light:expr)?;)*) => {
        $(
            #[allow(non_snake_case)]
            pub fn $name() -> Color32 {
                let [plain, sharp]: [[(u8, u8, u8); 3]; 2] =
                    tokens!(@both [$charcoal, $dark, $light] $([$sharp_charcoal, $sharp_dark, $sharp_light])?);
                let [charcoal, dark, light] = if high_contrast() { sharp } else { plain };
                let (r, g, b) = match current() {
                    Theme::Charcoal => charcoal,
                    Theme::Dark => dark,
                    Theme::Light => light,
                };
                Color32::from_rgb(r, g, b)
            }
        )*
        /// Every token by name, with its colour in each theme (Charcoal, Dark, Light), plain and in high contrast.
        #[cfg(test)]
        const TOKENS: &[(&str, [[(u8, u8, u8); 3]; 2])] =
            &[$((stringify!($name), tokens!(@both [$charcoal, $dark, $light] $([$sharp_charcoal, $sharp_dark, $sharp_light])?))),*];
    };
    (@both $plain:tt) => { [$plain, $plain] };
    (@both $plain:tt $sharp:tt) => { [$plain, $sharp] };
}

tokens! {
    APP_BAR: (33, 38, 47), (11, 13, 18), (46, 52, 64) => (20, 23, 29), (11, 13, 18), (46, 52, 64);
    APP_BAR_TEXT: (232, 236, 242), (232, 236, 242), (240, 243, 247) => (255, 255, 255), (255, 255, 255), (255, 255, 255);
    BROWSER: (25, 29, 36), (15, 17, 22), (243, 245, 248);
    TOOLBAR: (42, 48, 59), (26, 30, 37), (226, 230, 236) => (26, 30, 37), (16, 18, 23), (240, 242, 246);
    INSET: (33, 38, 47), (21, 24, 30), (234, 237, 242);
    INSET_DARK: (26, 30, 38), (15, 17, 22), (222, 226, 233);
    WORKSPACE: (30, 34, 42), (18, 20, 26), (211, 216, 224) => (22, 25, 31), (12, 14, 18), (232, 235, 240);
    WINDOW: (39, 44, 54), (24, 27, 34), (241, 243, 247);
    WINDOW_TITLE: (46, 52, 63), (31, 35, 43), (229, 233, 239) => (28, 32, 40), (20, 23, 29), (238, 241, 245);
    BORDER: (17, 20, 26), (6, 7, 10), (184, 190, 201) => (148, 156, 170), (138, 146, 160), (92, 100, 116);
    TEXT: (228, 233, 241), (228, 233, 241), (27, 31, 39) => (255, 255, 255), (255, 255, 255), (0, 0, 0);
    TEXT_DIM: (153, 162, 178), (150, 159, 175), (88, 96, 110) => (206, 212, 222), (198, 205, 216), (62, 70, 84);
    TEXT_DARK: (22, 10, 48), (22, 10, 48), (14, 4, 30) => (0, 0, 0), (0, 0, 0), (0, 0, 0);
    ACCENT: (164, 128, 255), (164, 128, 255), (140, 100, 236) => (184, 156, 255), (184, 156, 255), (134, 88, 240);
    FOCUS: (196, 174, 255), (196, 174, 255), (84, 40, 170);
    LED: (164, 128, 255), (164, 128, 255), (140, 100, 236) => (184, 156, 255), (184, 156, 255), (134, 88, 240);
    LED_OFF: (52, 42, 82), (40, 32, 64), (212, 204, 236);
    RECORD: (240, 82, 96), (240, 82, 96), (200, 40, 58);
    RACK: (42, 48, 59), (28, 32, 40), (234, 237, 242) => (28, 32, 40), (18, 20, 26), (240, 242, 246);
    RACK_BUTTON: (57, 64, 77), (40, 45, 55), (219, 224, 231) => (28, 32, 40), (22, 25, 31), (234, 237, 242);
    BUTTON: (57, 64, 77), (40, 45, 55), (219, 224, 231) => (28, 32, 40), (22, 25, 31), (234, 237, 242);
    KNOB: (60, 67, 81), (44, 50, 61), (203, 209, 218);
    KNOB_MARK: (228, 232, 238), (228, 232, 238), (33, 38, 47);
    STEP_A: (64, 72, 87), (48, 54, 66), (206, 212, 221);
    STEP_B: (58, 54, 84), (44, 41, 64), (214, 208, 232);
    STEP_A_ON: (164, 128, 255), (164, 128, 255), (140, 100, 236);
    STEP_B_ON: (138, 104, 232), (138, 104, 232), (118, 80, 214);
    GRID: (33, 37, 45), (20, 23, 29), (247, 248, 250);
    GRID_ALT: (37, 42, 51), (24, 27, 34), (238, 241, 245);
    KEY_WHITE: (232, 236, 241), (220, 225, 232), (252, 252, 253);
    KEY_BLACK: (44, 50, 61), (30, 34, 42), (58, 64, 76);
    GRID_BLACK_KEY: (28, 32, 40), (16, 18, 23), (232, 236, 241);
    GRID_LINE: (26, 30, 37), (13, 15, 20), (223, 227, 234);
    GRID_BAR: (15, 18, 23), (5, 6, 9), (186, 192, 203);
    TRACK_HEADER: (49, 55, 67), (34, 39, 48), (218, 223, 230) => (28, 32, 40), (19, 22, 27), (236, 239, 243);
    RULER: (27, 31, 39), (16, 18, 23), (228, 232, 238);
    PLAYHEAD: (255, 150, 84), (255, 150, 84), (188, 78, 18);
    MIXER: (30, 34, 42), (18, 20, 26), (236, 239, 243);
    MIXER_SELECTED: (44, 50, 61), (30, 34, 42), (222, 227, 234) => (24, 27, 34), (19, 22, 27), (232, 235, 240);
    FADER_SLOT: (20, 23, 29), (9, 10, 14), (200, 206, 215);
    FADER_CAP: (98, 108, 126), (84, 93, 110), (140, 148, 162);
    METER_LOW: (124, 92, 226), (124, 92, 226), (96, 60, 200);
    METER_HIGH: (214, 198, 255), (214, 198, 255), (150, 110, 240);
    // The grey a face goes to under the pointer, the hairline inside a key's edge and a knob's
    // track; and the line between the toolbar's two rows and between its groups.
    HAIRLINE: (90, 100, 118), (74, 83, 99), (172, 179, 191);
    TOOLBAR_LINE: (28, 32, 40), (16, 18, 23), (196, 202, 212);
    // The browser's sections: each kind of content keeps its tint down the tree.
    TREE_PROJECT: (180, 150, 255), (180, 150, 255), (100, 58, 196);
    TREE_PATTERNS: (246, 192, 122), (246, 192, 122), (160, 96, 10);
    TREE_CHANNELS: (148, 188, 255), (148, 188, 255), (36, 92, 180);
    TREE_PLUGINS: (240, 156, 196), (240, 156, 196), (170, 50, 110);
    TREE_EFFECTS: (110, 214, 190), (110, 214, 190), (0, 121, 107);
    TREE_HISTORY: (255, 174, 146), (255, 174, 146), (170, 74, 40);
    TREE_AUTOMATION: (196, 222, 128), (196, 222, 128), (92, 120, 16);
    TREE_FILES: (206, 213, 224), (206, 213, 224), (84, 92, 106);
}

/// Corner radii: of keys, boxes and drop-downs; of small parts (steps, slots, lights, notes); and
/// of panels and floating windows.
pub const RADIUS: f32 = 3.0;
pub const RADIUS_SMALL: f32 = 2.0;
pub const RADIUS_PANEL: f32 = 6.0;

/// Lettering sizes: the body (list and tree rows, menu entries, the main menu's titles, button
/// captions, a channel's name) and the title of a panel or a window.
pub const BODY: f32 = 13.5;
pub const TITLE: f32 = 15.0;

pub const TOOLBAR_H: f32 = 81.0;
pub const BROWSER_W: f32 = 248.0;

pub fn line(color: Color32) -> Stroke {
    Stroke::new(1.0, color)
}

pub fn rgb_of(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

pub fn font(size: f32) -> egui::FontId {
    egui::FontId::proportional(size)
}

/// The medium weight, for headers and displays (the tempo, the song position) only.
pub fn display(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name("display".into()))
}

/// Roboto Condensed (SIL OFL 1.1, see ATTRIBUTION.md), a variable font: one file gives both faces.
const UI_FONT: &[u8] = include_bytes!("../../../assets/fonts/RobotoCondensed-Variable.ttf");

/// The shared craft-fonts faces for other scripts; empty unless built with `CRAFT_FONTS_DIR` (build.rs).
static CRAFT_FONTS: &[EmbeddedFace] = include!(concat!(env!("OUT_DIR"), "/craft_fonts.rs"));

/// Two weights of the same narrow family: regular for labels, lists, menus and buttons, medium
/// for headers and displays. Dense panels need narrow letters.
pub fn install_fonts(ctx: &egui::Context) {
    use egui::epaint::text::{FontTweak, VariationCoords};
    let cut = |weight: f32| {
        let tweak = FontTweak { coords: VariationCoords::new([(b"wght", weight)]), ..FontTweak::default() };
        std::sync::Arc::new(egui::FontData::from_static(UI_FONT).tweak(tweak))
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("label".into(), cut(400.0));
    fonts.font_data.insert("display".into(), cut(500.0));
    // egui's own fonts stay behind ours for the symbols it lacks, and the craft-fonts faces behind
    // those for names in other scripts.
    for face in CRAFT_FONTS {
        fonts.font_data.insert(face.name(), std::sync::Arc::new(egui::FontData { index: face.index, ..egui::FontData::from_static(face.bytes) }));
    }
    let proportional = fonts.families.entry(egui::FontFamily::Proportional).or_default();
    proportional.extend(CRAFT_FONTS.iter().map(EmbeddedFace::name));
    let fallback = proportional.clone();
    proportional.insert(0, "label".into());
    fonts.families.insert(egui::FontFamily::Name("display".into()), std::iter::once("display".to_string()).chain(fallback).collect());
    ctx.set_fonts(fonts);
}

/// Applies the active theme to egui's own widgets (menus, windows, scroll bars).
pub fn install(ctx: &egui::Context) {
    let mut v = if current() == Theme::Light { egui::Visuals::light() } else { egui::Visuals::dark() };
    // The keyboard's place in a text field is ringed in the focus colour; on egui's other widgets
    // (menu entries) `focus` draws the ring, as around ours. A widget pressed with the mouse is
    // outlined as one under the pointer is: the focus colour is the keyboard's alone.
    v.selection.stroke = Stroke::new(2.0, FOCUS());
    v.widgets.active.bg_stroke = v.widgets.hovered.bg_stroke;
    v.panel_fill = WORKSPACE();
    v.window_fill = WINDOW();
    v.window_stroke = line(BORDER());
    v.window_corner_radius = egui::CornerRadius::same(RADIUS_PANEL as u8);
    v.menu_corner_radius = egui::CornerRadius::same(RADIUS_SMALL as u8);
    v.override_text_color = Some(TEXT());
    v.extreme_bg_color = INSET_DARK();
    v.selection.bg_fill = ACCENT().gamma_multiply(0.6);
    v.window_shadow =
        egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(if current() == Theme::Light { 36 } else { 70 }) };
    v.popup_shadow = v.window_shadow;
    v.widgets.noninteractive.bg_fill = WINDOW();
    v.widgets.noninteractive.bg_stroke = line(BORDER());
    v.widgets.inactive.bg_fill = INSET();
    v.widgets.inactive.weak_bg_fill = INSET();
    v.widgets.hovered.bg_fill = WINDOW_TITLE();
    v.widgets.hovered.weak_bg_fill = WINDOW_TITLE();
    v.widgets.active.bg_fill = ACCENT().gamma_multiply(0.5);
    v.widgets.open.bg_fill = WINDOW_TITLE();
    v.widgets.open.weak_bg_fill = WINDOW_TITLE();
    // Popups and menus on the title grey; the row under the pointer a step towards the hairline.
    v.window_fill = WINDOW_TITLE();
    v.window_stroke = line(BORDER());
    v.widgets.hovered.weak_bg_fill = HAIRLINE();
    v.widgets.hovered.bg_fill = HAIRLINE();
    v.widgets.hovered.bg_stroke = Stroke::NONE;
    v.widgets.open.weak_bg_fill = HAIRLINE().gamma_multiply(0.7);
    v.widgets.active.bg_stroke = Stroke::NONE;
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        // Reduce motion: nothing fades or eases, and a list jumps to where it is scrolled.
        s.animation_time = motion(0.1);
        s.scroll_animation = if eases() { egui::style::ScrollAnimation::default() } else { egui::style::ScrollAnimation::none() };
        s.spacing.item_spacing = egui::vec2(6.0, 3.0);
        s.spacing.button_padding = egui::vec2(6.0, 2.0);
        s.spacing.window_margin = egui::Margin::same(0);
        for (style, id) in [
            (egui::TextStyle::Body, font(BODY)),
            (egui::TextStyle::Button, font(BODY)),
            (egui::TextStyle::Small, font(11.5)),
            (egui::TextStyle::Heading, display(TITLE)),
        ] {
            s.text_styles.insert(style, id);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_symbol_the_interface_letters_with_has_a_glyph() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        // Fonts set in a pass are there from the next one.
        for _ in 0..2 {
            ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        }
        // Every character outside ASCII in the interface's lettering. A symbol that is not here
        // (a caret, a check mark) is drawn: see `widgets::caret` and `widgets::icon`.
        let symbols = "\u{b0}\u{b1}\u{b7}\u{d7}\u{e9}\u{2013}\u{2014}\u{2022}\u{2026}\u{2212}\u{2605}";
        for face in [font(12.0), display(12.0)] {
            let missing: String = symbols.chars().filter(|c| !ctx.fonts_mut(|fonts| fonts.has_glyph(&face, *c))).collect();
            assert!(missing.is_empty(), "no glyph for {:?} in {face:?}", missing.escape_unicode().to_string());
        }
        if CRAFT_FONTS.is_empty() {
            assert!(!ctx.fonts_mut(|fonts| fonts.has_glyph(&font(12.0), '\u{25be}')), "the caret is drawn because no bundled UI font has it");
        }
    }

    /// How far apart two colours are in brightness, as WCAG 2 counts it: 1 (not at all) to 21.
    fn contrast(a: (u8, u8, u8), b: (u8, u8, u8)) -> f32 {
        let linear = |c: u8| {
            let c = f32::from(c) / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        let light = |(r, g, b): (u8, u8, u8)| 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
        let (a, b) = (light(a), light(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    const THEMES: [&str; 3] = ["Charcoal", "Dark", "Light"];
    /// What panels and controls are filled with: what lettering, outlines and the focus ring are seen against.
    const GROUNDS: [&str; 15] = [
        "WINDOW",
        "WINDOW_TITLE",
        "BUTTON",
        "INSET",
        "INSET_DARK",
        "TOOLBAR",
        "RACK",
        "RACK_BUTTON",
        "MIXER",
        "MIXER_SELECTED",
        "BROWSER",
        "TRACK_HEADER",
        "WORKSPACE",
        "RULER",
        "GRID",
    ];

    /// The token `name` in each theme, plain or in high contrast.
    fn token(name: &str, sharp: bool) -> [(u8, u8, u8); 3] {
        TOKENS.iter().find(|token| token.0 == name).unwrap_or_else(|| panic!("no token {name}")).1[usize::from(sharp)]
    }

    #[test]
    fn high_contrast_meets_wcag_aa_and_the_focus_ring_shows_on_every_panel() {
        // WCAG 2.1 AA: 4.5:1 for lettering (1.4.3), 3:1 for the edge of a control and for what
        // marks its state (1.4.11). Lettering on the accent is the caption of a lit key.
        let pairs = GROUNDS.iter().flat_map(|on| [("TEXT", *on, 4.5), ("TEXT_DIM", *on, 4.5), ("BORDER", *on, 3.0), ("ACCENT", *on, 3.0), ("LED", *on, 3.0)]);
        for (mark, on, least) in
            pairs.chain([("TEXT_DARK", "ACCENT", 4.5), ("TEXT_DARK", "STEP_A_ON", 4.5), ("APP_BAR_TEXT", "APP_BAR", 4.5), ("KNOB_MARK", "KNOB", 3.0)])
        {
            for (theme, name) in THEMES.into_iter().enumerate() {
                let got = contrast(token(mark, true)[theme], token(on, true)[theme]);
                assert!(got >= least, "high contrast, {name}: {mark} on {on} has a contrast of {got:.1}, under {least}");
            }
        }
        // The ring around the control that has the keyboard, with or without high contrast.
        for (sharp, on) in [false, true].into_iter().flat_map(|sharp| GROUNDS.map(|on| (sharp, on))) {
            for (theme, name) in THEMES.into_iter().enumerate() {
                let got = contrast(token("FOCUS", sharp)[theme], token(on, sharp)[theme]);
                assert!(got >= 3.0, "{name}: the focus ring on {on} has a contrast of {got:.1}");
            }
        }

        // The switch moves the tokens, and reduce motion takes the time out of what eases.
        set_sight(true, true);
        assert_eq!((TEXT(), motion(0.1)), (Color32::WHITE, 0.0));
        set_sight(false, false);
        assert_eq!((TEXT(), motion(0.1)), (Color32::from_rgb(228, 233, 241), 0.1));
    }

    #[test]
    fn lettering_and_marks_stand_out_from_what_they_are_on_in_every_theme() {
        let of = |name: &str| token(name, false);
        for (mark, on, least) in [
            ("KNOB_MARK", "KNOB", 4.5),
            ("TEXT", "WINDOW", 7.0),
            ("TEXT", "BUTTON", 7.0),
            ("TEXT", "INSET_DARK", 7.0),
            ("TEXT_DIM", "WINDOW", 3.0),
            ("TEXT_DARK", "ACCENT", 3.0),
            ("APP_BAR_TEXT", "TEXT_DARK", 7.0),
        ] {
            for (theme, name) in THEMES.into_iter().enumerate() {
                let got = contrast(of(mark)[theme], of(on)[theme]);
                assert!(got >= least, "{name}: {mark} on {on} has a contrast of {got:.1}, under {least}");
            }
        }
    }
}
