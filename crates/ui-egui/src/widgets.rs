//! Custom-painted controls. Every one goes through [`hit`], which registers the control's
//! automation id (so agents can find and click it) and its hint-bar text. The painting helpers
//! draw them flat: a key ([`raised`]) is a rounded face with a hairline just inside its edge, a
//! well ([`sunken`]) a fill with an outline a little darker, and only what is on is lit, in the
//! accent, lighter towards the top ([`lit`]).

use egui::accesskit::{Node, Role};
use egui::{Align2, Color32, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};
use loopcraft_project::Rgb;

use crate::theme::{self as t, font, line};
use crate::{LoopcraftApp, focus};

/// The least a control's hit area measures either way, where its neighbours leave it the room.
pub const MIN_HIT: f32 = 20.0;

/// Interaction for a painted control: registers `id` for automation and shows `hint` on hover.
/// The control can take the keyboard ([`focus`]), and assistive technology is told of it as a
/// button named by the hint's leading words; [`access`] says more.
pub fn hit(app: &mut LoopcraftApp, ui: &Ui, id: &str, rect: Rect, sense: Sense, hint: &str) -> Response {
    app.register_in(ui, id, rect);
    let resp = ui.interact(rect, egui::Id::new(id), sense);
    app.focus.control(ui, &resp);
    access(app, ui, resp.id, |node| focus::describe(node, id, hint, sense));
    if hint.is_empty() {
        app.unhinted.push(app.widgets.len().saturating_sub(1));
    } else if resp.hovered() {
        app.hint = hint.to_string();
    }
    if resp.drag_started() {
        app.gesture += 1;
    }
    resp
}

/// Tells assistive technology more about the control `id` (a [`Response::id`]) than [`hit`] works
/// out: its role, a name that says which of many it is (`Kick, step 5`), its state, its value in
/// its own units. `tell` runs only while a screen reader is listening, so what it formats costs
/// nothing otherwise. What it sets replaces what `hit` and the helper that drew the control set.
/// In the frame that answers `ui.widgets` it runs too, and the value it tells is noted for agents.
pub fn access(app: &LoopcraftApp, ui: &Ui, id: egui::Id, tell: impl FnOnce(&mut Node)) {
    let reading = app.focus.reading;
    let value = if app.focus.heard {
        ui.ctx().accesskit_node_builder(id, |node| {
            tell(node);
            node.value().filter(|_| reading).map(str::to_owned)
        })
    } else if reading {
        let mut node = Node::new(Role::Unknown);
        tell(&mut node);
        Some(node.value().map(str::to_owned))
    } else {
        return;
    };
    if let Some(value) = value.flatten() {
        app.focus.note(id, value);
    }
}

/// A group of controls as assistive technology is told of one (a channel rack row, a mixer strip, a
/// window's page): the controls registered through the `Ui` this returns are its children in the
/// tree, so their names say only what they are within it ("Volume" in the group "Kick, channel 1").
/// `salt` tells it from its siblings; `name` runs only while a screen reader is listening. The
/// group lays nothing out: `ui` goes on where it was, and automation ids are the controls' own.
pub fn group(app: &LoopcraftApp, ui: &mut Ui, salt: egui::Id, rect: Rect, name: impl FnOnce() -> String) -> Ui {
    let group = ui.new_child(egui::UiBuilder::new().id_salt(salt).max_rect(rect));
    // The tree knows a `Ui` by its unique id.
    access(app, &group, group.unique_id(), |node| {
        node.set_role(Role::Group);
        node.set_label(name());
        node.set_bounds(focus::bounds(rect));
    });
    group
}

/// Something costly to make that the frames after this one need again (a waveform's envelope, a
/// pattern's miniature): kept in egui's memory under `name` and `key`, and let go once a whole
/// frame has passed without it being asked for. A key that names its source by address keeps the
/// source in the value, so the address cannot pass to another while the entry lives.
pub fn cached<K, V>(ctx: &egui::Context, name: &'static str, key: K, make: impl FnOnce() -> V) -> V
where
    K: std::hash::Hash + Eq + Clone + Send + Sync + 'static,
    V: Clone + Send + Sync + 'static,
{
    type Kept<K, V> = std::collections::HashMap<K, (V, u64)>;
    let (id, frame) = (egui::Id::new(name), ctx.cumulative_frame_nr());
    let kept = ctx.data_mut(|d| {
        let all = d.get_temp_mut_or_default::<Kept<K, V>>(id);
        all.retain(|_, (_, asked)| *asked + 1 >= frame);
        all.get_mut(&key).map(|(value, asked)| {
            *asked = frame;
            value.clone()
        })
    });
    // Made outside egui's lock: making it may need the context.
    kept.unwrap_or_else(|| {
        let made = make();
        ctx.data_mut(|d| d.get_temp_mut_or_default::<Kept<K, V>>(id).insert(key, (made.clone(), frame)));
        made
    })
}

/// A tool window as all of them are: a fixed size, a title bar with a close button, kept on the
/// workspace, starting `at`. Returns whether it stays open: its close button closes it, and so
/// does Escape while it is the window in front ([`LoopcraftApp::escaped`]). On a workspace too
/// small for it (a large interface scale, a small app window) its body scrolls.
pub fn window(
    app: &mut LoopcraftApp,
    ctx: &egui::Context,
    id: egui::Id,
    title: &str,
    at: Pos2,
    workspace: Rect,
    frame: egui::Frame,
    body: impl FnOnce(&mut LoopcraftApp, &mut Ui),
) -> bool {
    let mut open = true;
    app.focus.window(id);
    // What the window measures with its body whole, and what of that is not body: known from the
    // frame before, so a window scrolls from its second frame on.
    let sized = id.with("sized");
    let (whole, around) = ctx.data(|d| d.get_temp::<(egui::Vec2, egui::Vec2)>(sized)).unwrap_or_default();
    let room = (workspace.size() - around).max(egui::Vec2::splat(MIN_HIT));
    let scrolls = whole.x > workspace.width() || whole.y > workspace.height();
    let mut window = egui::Window::new(title).id(id).open(&mut open).default_pos(at).constrain_to(workspace).collapsible(false).resizable(false).frame(frame);
    if scrolls {
        // (A window keeps the size its body once had: it is told to give it up.)
        window = window.max_size(workspace.size());
    }
    let shown = window.show(ctx, |ui| {
        if !scrolls {
            return ui.scope(|ui| body(app, ui)).response.rect.size();
        }
        // (Its bars are solid ones that stay in sight: they are all that says there is more.)
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        egui::ScrollArea::both().max_width(room.x).max_height(room.y).show(ui, |ui| body(app, ui)).content_size
    });
    if let Some((outer, Some(inner))) = shown.map(|shown| (shown.response.rect.size(), shown.inner)) {
        // (Scrolling, the window is smaller than its body: the measure of the rest is kept.)
        let around = if scrolls { around } else { outer - inner };
        ctx.data_mut(|d| d.insert_temp(sized, (inner + around, around)));
    }
    open && !app.escaped(ctx, id)
}

/// A read-out that is no control: registered as `id` so that agents find it, and told to
/// assistive technology as a line of text, `name` and the `value` it shows. `hint` says what it
/// measures.
pub fn readout(app: &mut LoopcraftApp, ui: &Ui, id: &str, rect: Rect, name: &str, value: &str, hint: &str) {
    let resp = hit(app, ui, id, rect, Sense::hover(), hint);
    access(app, ui, resp.id, |node| {
        // (Text that is no control's name is a label, and a label's text is its value.)
        node.set_role(Role::Label);
        node.set_bounds(focus::bounds(rect));
        node.clear_label();
        node.set_value(format!("{name}: {value}"));
    });
}

/// A hint that names the shortcut of the command `id` as the user has it bound: `Undo (Ctrl+Z)`,
/// or the label alone when the command has none.
pub fn shortcut_hint(label: &str, id: &str) -> String {
    match loopcraft_engine::prefs::shortcut_of(id).as_str() {
        "" => label.to_string(),
        shortcut => format!("{label} ({shortcut})"),
    }
}

/// An entry of an open menu that agents can click as `<menu>.<item>`; choosing it closes the
/// menu. Greyed out unless `enabled`.
pub fn menu_item(app: &mut LoopcraftApp, ui: &mut Ui, menu: &str, item: &str, label: &str, enabled: bool) -> bool {
    menu_entry(app, ui, menu, item, label, MenuRow::new(label), enabled)
}

/// [`menu_item`] for an entry that is more than its label (a shortcut, a tick, lettering of its
/// own): `row` is drawn as it comes, and `label` is what the keyboard finds it by.
pub fn menu_entry(app: &mut LoopcraftApp, ui: &mut Ui, menu: &str, item: &str, label: &str, row: MenuRow<'_>, enabled: bool) -> bool {
    let button = ui.add_enabled_ui(enabled, |ui| menu_row(ui, row, Sense::click())).inner;
    app.register_in(ui, &format!("{menu}.{item}"), button.rect);
    access(app, ui, button.id, |node| node.set_role(Role::MenuItem));
    app.focus.entry(&button, label, focus::Menu::Item);
    reveal_focused(ui, &button);
    if button.clicked() {
        ui.close();
    }
    button.clicked()
}

/// A menu entry the keyboard has just moved to is scrolled into sight, when its menu (or a list
/// in it) scrolls and it was out of sight.
fn reveal_focused(ui: &Ui, entry: &Response) {
    if entry.gained_focus() && !ui.clip_rect().contains_rect(entry.rect) {
        ui.scroll_to_rect(entry.rect, None);
    }
}

/// A menu's contents in a scroll area at most `height` tall, which opens at its top, where the
/// keyboard's first entry is: where it scrolled to when it closed, or was still scrolling
/// towards, is forgotten.
pub fn menu_scroll<R>(ui: &mut Ui, key: &str, height: f32, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let scroll_id = egui::Id::new(("menu.scroll", key));
    if menu_opened(ui, key)
        && let Some(id) = ui.data(|d| d.get_temp::<egui::Id>(scroll_id))
    {
        ui.data_mut(|d| d.remove::<egui::scroll_area::State>(id));
    }
    let output = egui::ScrollArea::vertical().id_salt(key).max_height(height).show(ui, add_contents);
    ui.data_mut(|d| d.insert_temp(scroll_id, output.id));
    output.inner
}

/// Whether the menu laid out under `key` opens this frame (it was not shown the frame before).
fn menu_opened(ui: &Ui, key: &str) -> bool {
    let id = egui::Id::new(("menu.shown", key));
    let frame = ui.ctx().cumulative_frame_nr();
    let shown = ui.data_mut(|d| {
        let shown = d.get_temp::<u64>(id);
        d.insert_temp(id, frame);
        shown
    });
    shown.is_none_or(|shown| shown + 1 < frame)
}

/// A row `item` of a long list in an open menu that makes only the rows in sight
/// (`ScrollArea::show_rows`): a [`menu_item`] whose keyboard the list moves itself
/// ([`focus::Menu::Row`]). Lay it out under an id of the row's own (`Ui::push_id`), so that it
/// keeps the keyboard as the list scrolls. Returns its response.
pub fn list_item(app: &mut LoopcraftApp, ui: &mut Ui, menu: &str, item: &str, label: &str) -> Response {
    let row = menu_row(ui, MenuRow::new(label), Sense::click());
    app.register_in(ui, &format!("{menu}.{item}"), row.rect);
    access(app, ui, row.id, |node| node.set_role(Role::MenuItem));
    app.focus.entry(&row, label, focus::Menu::Row);
    if row.clicked() {
        ui.close();
    }
    row
}

/// The entry `entry` of an open menu opens a submenu (it is what [`sub_menu`] gave back there):
/// registers it as `id`, and tells the keyboard of it.
pub fn submenu(app: &mut LoopcraftApp, ui: &Ui, id: &str, label: &str, entry: &Response) {
    app.register_in(ui, id, entry.rect);
    app.focus.entry(entry, label, focus::Menu::Sub);
    reveal_focused(ui, entry);
}

/// An entry of an open menu that opens the submenu `content` while the pointer is on it (or it is
/// clicked); register it with [`submenu`].
pub fn sub_menu(ui: &mut Ui, label: &str, content: impl FnOnce(&mut Ui)) -> Response {
    let entry = menu_row(ui, MenuRow::new(label).sub(), Sense::click());
    egui::containers::menu::SubMenu::new().show(ui, &entry, content);
    entry
}

/// What a menu row shows before its label: nothing, a tick (when on) or a radio dot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mark {
    #[default]
    None,
    Tick(bool),
    Radio(bool),
}

/// One row of a menu, a context menu or a drop-down list ([`menu_row`]).
pub struct MenuRow<'a> {
    pub label: egui::WidgetText,
    pub shortcut: &'a str,
    pub mark: Mark,
    /// It opens a submenu: an arrow at its right end.
    pub sub: bool,
}

impl<'a> MenuRow<'a> {
    pub fn new(label: impl Into<egui::WidgetText>) -> Self {
        MenuRow { label: label.into(), shortcut: "", mark: Mark::None, sub: false }
    }

    pub fn shortcut(self, shortcut: &'a str) -> Self {
        MenuRow { shortcut, ..self }
    }

    pub fn mark(self, mark: Mark) -> Self {
        MenuRow { mark, ..self }
    }

    pub fn sub(self) -> Self {
        MenuRow { sub: true, ..self }
    }
}

/// The measures of a menu row: its height; where its label starts and how far from the right
/// end it is cut off; the right margin of its shortcut (on a row with a submenu, and on any
/// other); the middle of its tick or radio from the left, and of its submenu arrow from the right.
pub const MENU_ROW_H: f32 = 22.0;
pub const MENU_LABEL_X: f32 = 20.0;
pub const MENU_LABEL_CLIP: f32 = 24.0;
pub const MENU_SHORTCUT_PAD: (f32, f32) = (16.0, 8.0);
pub const MENU_MARK_X: f32 = 10.0;
pub const MENU_ARROW_X: f32 = 11.0;

/// A row of any menu: the label in the body size from 20 px in, cut off 24 px from the right end; its
/// shortcut in italics at the right; a tick or a radio dot before it, or a submenu's arrow after
/// it; and under the pointer (or the keyboard, or with its submenu open) a rounded bar inset from
/// the sides. Dimmed in a disabled `ui`. As wide as it needs, or as the menu when that is wider.
pub fn menu_row(ui: &mut Ui, row: MenuRow<'_>, sense: Sense) -> Response {
    let label = row.label.into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, font(t::BODY));
    let shortcut = (!row.shortcut.is_empty()).then(|| {
        let mut job = egui::text::LayoutJob::default();
        job.append(row.shortcut, 0.0, egui::TextFormat { font_id: font(t::BODY), color: t::TEXT_DIM(), italics: true, ..Default::default() });
        ui.painter().layout_job(job)
    });
    let pad = if row.sub { MENU_SHORTCUT_PAD.0 } else { MENU_SHORTCUT_PAD.1 };
    let wide = MENU_LABEL_X + label.size().x + MENU_LABEL_CLIP + shortcut.as_ref().map_or(0.0, |s| s.size().x + pad);
    let (rect, resp) = ui.allocate_at_least(vec2(wide, MENU_ROW_H), sense);
    let enabled = ui.is_enabled();
    let text = label.text().to_string();
    resp.widget_info(|| match row.mark {
        Mark::Tick(on) | Mark::Radio(on) => egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, on, &text),
        Mark::None => egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &text),
    });
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let open = row.sub
        && egui::containers::menu::MenuState::from_ui(ui, |state, _| state.open_item == Some(egui::containers::menu::SubMenu::id_from_widget_id(resp.id)));
    let p = ui.painter();
    if enabled && (resp.hovered() || resp.has_focus() || open) {
        p.rect_filled(rect.shrink2(vec2(3.0, 0.0)), 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let ink = if enabled { t::TEXT() } else { t::TEXT_DIM().gamma_multiply(0.6) };
    let y = rect.center().y;
    p.with_clip_rect(rect.with_max_x(rect.right() - MENU_LABEL_CLIP)).galley(pos2(rect.left() + MENU_LABEL_X, y - label.size().y / 2.0), label, ink);
    if let Some(shortcut) = shortcut {
        p.galley(pos2(rect.right() - pad - shortcut.size().x, y - shortcut.size().y / 2.0), shortcut, ink);
    }
    let mark = pos2(rect.left() + MENU_MARK_X, y);
    match row.mark {
        Mark::Tick(true) => {
            p.add(Shape::line(vec![mark + vec2(-3.0, 0.0), mark + vec2(-1.0, 2.5), mark + vec2(3.0, -2.5)], Stroke::new(1.5, ink)));
        }
        Mark::Radio(true) => {
            p.circle_filled(mark, 3.0, ink);
        }
        Mark::Radio(false) => {
            p.circle_stroke(mark, 3.5, Stroke::new(1.0, ink));
        }
        Mark::Tick(false) | Mark::None => {}
    }
    if row.sub {
        let tip = pos2(rect.right() - MENU_ARROW_X + 1.75, y);
        p.add(Shape::line(vec![tip + vec2(-3.5, -3.5), tip, tip + vec2(-3.5, 3.5)], Stroke::new(1.2, ink)));
    }
    resp
}

/// A section's header in a menu: 12 px lettering, dim, lined up with the labels.
pub fn menu_header(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_at_least(vec2(MENU_LABEL_X + 60.0, 18.0), Sense::hover());
    ui.painter().text(rect.left_center() + vec2(MENU_LABEL_X, 1.0), Align2::LEFT_CENTER, text, font(12.0), t::TEXT_DIM());
}

/// A menu label as the item part of its automation id: `Rotate left` → `rotateLeft`.
pub fn menu_id(label: &str) -> String {
    let mut id = String::with_capacity(label.len());
    for word in label.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()) {
        let mut chars = word.chars();
        match chars.next() {
            Some(first) if id.is_empty() => id.extend(first.to_lowercase()),
            Some(first) => id.extend(first.to_uppercase()),
            None => {}
        }
        id.extend(chars.flat_map(char::to_lowercase));
    }
    id
}

/// Colours offered for a channel or a mixer track: one muted tone around the wheel, so every name
/// stays readable.
pub const SWATCHES: [Rgb; 12] = [
    [178, 84, 88],
    [190, 128, 78],
    [184, 164, 80],
    [130, 162, 84],
    [88, 150, 118],
    [78, 154, 160],
    [84, 132, 178],
    [100, 108, 184],
    [142, 108, 170],
    [176, 98, 150],
    [128, 136, 150],
    [150, 124, 104],
];

/// The "Color…" entry of the right-click menu `menu`: a grid of the [`SWATCHES`] (`<menu>.color<n>`)
/// with a dot on the `current` one. Returns the one picked, as the `#rrggbb` the commands take.
pub fn color_menu(app: &mut LoopcraftApp, ui: &mut Ui, menu: &str, current: Rgb, hint: &str) -> Option<String> {
    let mut picked = None;
    let entry = sub_menu(ui, "Color…", |ui| {
        let (grid, _) = ui.allocate_exact_size(vec2(6.0 * 24.0 - 4.0, 2.0 * 24.0 - 4.0), Sense::hover());
        for (k, rgb) in SWATCHES.iter().enumerate() {
            let r = Rect::from_min_size(grid.min + vec2((k % 6) as f32, (k / 6) as f32) * 24.0, vec2(20.0, 20.0));
            let resp = hit(app, ui, &format!("{menu}.color{k}"), r, Sense::click(), hint);
            // To the keyboard the swatches are the entries of this menu, one after the other.
            app.focus.entry(&resp, "", focus::Menu::Item);
            button_face(ui.painter(), r, &resp, t::rgb_of(*rgb), false);
            if *rgb == current {
                ui.painter().circle_filled(r.center(), 2.5, Color32::WHITE);
            }
            if resp.clicked() {
                picked = Some(format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]));
                ui.close();
            }
        }
    });
    submenu(app, ui, &format!("{menu}.color"), "Color", &entry);
    picked
}

/// Vertical-drag value change as a fraction of `range_px` (up is positive); Shift is fine control.
pub fn drag_amount(ui: &Ui, resp: &Response, range_px: f32) -> Option<f32> {
    let dy = resp.drag_delta().y;
    (resp.dragged() && dy != 0.0).then(|| -dy / range_px * if ui.input(|i| i.modifiers.shift) { 0.1 } else { 1.0 })
}

/// `a` blended towards `b` by `amount` (0..1).
pub fn mix(a: Color32, b: Color32, amount: f32) -> Color32 {
    let ch = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * amount.clamp(0.0, 1.0)) as u8;
    Color32::from_rgb(ch(a.r(), b.r()), ch(a.g(), b.g()), ch(a.b(), b.b()))
}

/// Lettering that reads on `fill` in any theme: dark on a light fill, light on a dark one. For
/// what is written on a colour the user or the project chose, not on a token of the theme.
pub fn ink(fill: Color32) -> Color32 {
    let luma = 0.299 * f32::from(fill.r()) + 0.587 * f32::from(fill.g()) + 0.114 * f32::from(fill.b());
    if luma > 150.0 { t::TEXT_DARK() } else { t::APP_BAR_TEXT() }
}

/// `color` moved towards white (`amount` > 0) or black (`amount` < 0); -1..1.
pub fn tint(color: Color32, amount: f32) -> Color32 {
    mix(color, if amount >= 0.0 { Color32::WHITE } else { Color32::BLACK }, amount.abs())
}

/// A vertical gradient over `rect`, as a shape.
pub fn shade_shape(rect: Rect, top: Color32, bottom: Color32) -> Shape {
    let mut mesh = egui::Mesh::default();
    for (pos, color) in [(rect.left_top(), top), (rect.right_top(), top), (rect.right_bottom(), bottom), (rect.left_bottom(), bottom)] {
        mesh.colored_vertex(pos, color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    Shape::mesh(mesh)
}

/// A vertical gradient over `rect`.
pub fn shade(p: &egui::Painter, rect: Rect, top: Color32, bottom: Color32) {
    p.add(shade_shape(rect, top, bottom));
}

/// The corner of a face that `radius` asks for: a key's (3 and over) or a small part's, never
/// more than half the face.
fn corner(rect: Rect, radius: f32) -> f32 {
    (if radius >= 3.0 { t::RADIUS } else { t::RADIUS_SMALL }).min(rect.width().min(rect.height()) / 2.0)
}

/// A rounded face shading from `top` to `bottom`: solid corners, the gradient between them.
pub fn gradient(p: &egui::Painter, rect: Rect, radius: f32, top: Color32, bottom: Color32) {
    let r = radius.min(rect.height() / 2.0);
    p.rect_filled(rect, r, bottom);
    p.rect_filled(Rect::from_min_size(rect.min, vec2(rect.width(), r * 2.0)), egui::CornerRadius { nw: r as u8, ne: r as u8, sw: 0, se: 0 }, top);
    let middle = Rect::from_x_y_ranges(rect.x_range(), rect.top() + r..=rect.bottom() - r);
    if middle.height() > 0.5 {
        shade(p, middle, top, bottom);
    }
}

/// The accent's highlight: the top of what is lit, and what is lit under the pointer.
pub fn accent_light() -> Color32 {
    tint(t::ACCENT(), 0.5)
}

/// A face that is on: the accent, lighter towards the top, and lighter still under the pointer.
pub fn lit(p: &egui::Painter, rect: Rect, radius: f32, near: f32) {
    // Flat: the accent, a step lighter under the pointer, with a thin lighter rim along the top.
    let (main, light) = (t::ACCENT(), accent_light());
    let r = corner(rect, radius);
    p.rect_filled(rect, r, mix(main, light, 0.3 * near));
    if rect.height() > 6.0 {
        let rim = Rect::from_min_size(rect.min + vec2(r, 0.0), vec2((rect.width() - 2.0 * r).max(0.0), 1.0));
        p.rect_filled(rim, 0.0, mix(main, light, 0.6));
    }
}

/// A key: a rounded face with a hairline just inside its edge, a shade darker while `pressed`.
pub fn raised(p: &egui::Painter, rect: Rect, radius: f32, color: Color32, pressed: bool) {
    let (r, face) = (corner(rect, radius), if pressed { tint(color, -0.06) } else { color });
    p.rect_filled(rect, r, face);
    p.rect_stroke(rect, r, line(mix(face, t::HAIRLINE(), 0.45)), StrokeKind::Inside);
}

/// The shapes of a well set into the panel: its fill, and an outline a little darker.
pub fn sunken_shapes(rect: Rect, radius: f32, color: Color32) -> Vec<Shape> {
    let r = corner(rect, radius);
    vec![Shape::rect_filled(rect, r, color), Shape::rect_stroke(rect, r, line(tint(color, -0.22)), StrokeKind::Inside)]
}

/// A recess in the panel (see [`sunken_shapes`]).
pub fn sunken(p: &egui::Painter, rect: Rect, radius: f32, color: Color32) {
    p.extend(sunken_shapes(rect, radius, color));
}

/// A rotary knob over a normalised value: its travel as a dark ring with the value lit along it
/// (from the middle when its default is the middle, as a pan's is), round a disc with a pointer.
/// Returns the new value while dragged; double-click resets.
pub fn knob(app: &mut LoopcraftApp, ui: &Ui, id: &str, rect: Rect, value: f32, default: f32, hint: &str) -> Option<f32> {
    let resp = hit(app, ui, id, rect, Sense::click_and_drag(), hint);
    let p = ui.painter();
    let (c, r) = (rect.center(), rect.width().min(rect.height()) * 0.5 - 1.0);
    let near = hover(p, &resp);
    knob_face(p, c, r, value, (default - 0.5).abs() < 1e-3, near);
    access(app, ui, resp.id, |node| focus::slider(node, value, None));
    if resp.double_clicked() {
        return Some(default);
    }
    if let Some(nudge) = app.focus.nudge(ui, &resp) {
        return Some(nudge.of(value, default));
    }
    drag_amount(ui, &resp, 140.0).map(|d| (value + d).clamp(0.0, 1.0))
}

/// `n` small dots evenly along a knob's travel, `radius` out from its centre `c`: its scale.
pub fn ticks(p: &egui::Painter, c: Pos2, radius: f32, n: usize) {
    for i in 0..n {
        p.circle_filled(travel(c, radius, i as f32 / n.saturating_sub(1).max(1) as f32), 0.9, t::TEXT_DIM());
    }
}

/// The point at `value` (0..1) of a knob's travel, `radius` out from `c`: from lower left round
/// over the top to lower right, three quarters of a turn.
fn travel(c: Pos2, radius: f32, value: f32) -> Pos2 {
    let angle = (-225.0 + value.clamp(0.0, 1.0) * 270.0).to_radians();
    c + vec2(angle.cos(), angle.sin()) * radius
}

/// The arc of a knob's travel from `from` to `to` (0..1).
fn arc(c: Pos2, radius: f32, from: f32, to: f32, stroke: Stroke) -> Shape {
    let steps = ((to - from).abs() * 24.0).ceil().max(2.0) as usize;
    Shape::line((0..=steps).map(|i| travel(c, radius, from + (to - from) * i as f32 / steps as f32)).collect(), stroke)
}

/// The knob's drawing, `r` round `c`, the pointer `near` it (0..1).
fn knob_face(p: &egui::Painter, c: Pos2, r: f32, value: f32, bipolar: bool, near: f32) {
    let w = (r * 0.16).clamp(1.6, 2.6);
    p.add(arc(c, r - w / 2.0, 0.0, 1.0, Stroke::new(w, tint(t::TOOLBAR_LINE(), -0.1))));
    let from = if bipolar { 0.5 } else { 0.0 };
    if (value - from).abs() > 0.01 {
        p.add(arc(c, r - w / 2.0, from, value, Stroke::new(w, t::ACCENT())));
    }
    let disc = r - w - 1.5;
    let body = mix(t::KNOB(), t::HAIRLINE(), 0.35 * near);
    p.circle_filled(c, disc, tint(body, -0.18));
    p.circle_filled(c - vec2(0.0, disc * 0.12), disc * 0.88, tint(body, 0.06));
    let pointer = Stroke::new((disc * 0.22).clamp(1.4, 2.2), mix(t::KNOB_MARK(), Color32::WHITE, near));
    p.line_segment([travel(c, disc * 0.25, value), travel(c, disc - 1.5, value)], pointer);
}

/// Paints an indicator lamp: a small rounded square, a dark rim and inside it the colour, lighter
/// at the top, or the unlit tone.
pub fn light(p: &egui::Painter, center: Pos2, radius: f32, color: Color32, on: bool) {
    lamp(p, center, radius, color, f32::from(on));
}

/// [`light`] at any brightness: `level` is 0 (off) to 1 (lit), for a lamp that fades.
pub fn lamp(p: &egui::Painter, center: Pos2, radius: f32, color: Color32, level: f32) {
    lamp_near(p, center, radius, color, level, 0.0);
}

/// [`lamp`] with the pointer `near` it (0..1): the rim lightens.
fn lamp_near(p: &egui::Painter, center: Pos2, radius: f32, color: Color32, level: f32, near: f32) {
    let outer = Rect::from_center_size(center, egui::Vec2::splat(radius * 2.0 + 2.0));
    let corner = (radius * 0.45).max(2.0);
    p.rect_filled(outer, corner, mix(tint(t::TOOLBAR_LINE(), -0.2), tint(t::HAIRLINE(), 0.15), near));
    let (off, level) = (t::LED_OFF(), level.clamp(0.0, 1.0));
    gradient(p, outer.shrink(1.0), corner - 1.0, mix(off, tint(color, 0.45), level), mix(off, color, level));
}

/// A small on/off light. Returns the click response.
pub fn led(app: &mut LoopcraftApp, ui: &Ui, id: &str, rect: Rect, on: bool, hint: &str) -> Response {
    // The lamp is small; what answers to the pointer around it is not.
    let resp = hit(app, ui, id, rect.expand2(((egui::Vec2::splat(MIN_HIT) - rect.size()) / 2.0).max(egui::Vec2::ZERO)), Sense::click(), hint);
    access(app, ui, resp.id, |node| {
        node.set_role(Role::Switch);
        node.set_toggled(on.into());
    });
    let p = ui.painter();
    let radius = rect.width().min(rect.height()) * 0.5 - 2.5;
    // The rim lightens under the pointer; pressing shrinks the lamp for an instant.
    let near = hover(p, &resp);
    lamp_near(p, rect.center(), if resp.is_pointer_button_down_on() { radius - 0.7 } else { radius }, t::LED(), f32::from(on), near);
    resp
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Play,
    Stop,
    Record,
    Playlist,
    PianoRoll,
    Rack,
    Mixer,
    Browser,
    Plus,
    Left,
    Right,
    Metronome,
    Undo,
    Redo,
    Panic,
    Draw,
    Paint,
    Delete,
    Mute,
    Slice,
    Select,
    Follow,
    Keyboard,
    StepEdit,
    Cut,
    Mic,
    Help,
    Save,
    Export,
    Info,
    Hourglass,
    Stopwatch,
    Blend,
    Loop,
    Magnet,
    Settings,
    Wave,
    File,
    Speaker,
    Folder,
    Plug,
    Up,
    Down,
    Star,
    Search,
}

pub use loopcraft_engine::views::Tool;

/// The glyph of an editor's tool.
pub fn tool_icon(tool: Tool) -> Icon {
    match tool {
        Tool::Draw => Icon::Draw,
        Tool::Paint => Icon::Paint,
        Tool::Delete => Icon::Delete,
        Tool::Mute => Icon::Mute,
        Tool::Slice => Icon::Slice,
        Tool::Select => Icon::Select,
    }
}

/// Where a tool touches the grid, in its glyph's -1..1 square.
fn tool_tip(tool: Tool) -> egui::Vec2 {
    match tool {
        Tool::Draw => vec2(-0.8, 0.8),
        Tool::Paint => BRUSH_TIP,
        _ => egui::Vec2::ZERO,
    }
}

/// Original line-art glyphs, drawn from primitives.
/// Where the bristles of [`brush`] end, in its -1..1 square.
pub const BRUSH_TIP: egui::Vec2 = vec2(-0.57, 0.57);

/// A flat paintbrush, bristles down and to the left: the paint tool.
pub fn brush(p: &egui::Painter, rect: Rect, color: Color32) {
    let (c, s) = (rect.center(), rect.width().min(rect.height()) * 0.5);
    // Drawn upright, then turned an eighth of a turn.
    let turn = s * std::f32::consts::FRAC_1_SQRT_2;
    let at = |x: f32, y: f32| pos2(c.x + (x - y) * turn, c.y + (x + y) * turn);
    let quad = |x: f32, top: f32, foot: f32, bottom: f32| vec![at(-x, top), at(x, top), at(foot, bottom), at(-foot, bottom)];
    p.add(Shape::convex_polygon(quad(0.13, -1.0, 0.13, -0.2), color, Stroke::NONE));
    p.add(Shape::closed_line(quad(0.5, -0.2, 0.5, 0.08), Stroke::new(1.5, color)));
    p.add(Shape::convex_polygon(quad(0.5, 0.16, 0.42, 0.8), color, Stroke::NONE));
}

/// The pointer as the tool in hand: hides the system cursor and paints the tool's glyph with its
/// tip on the pointer.
pub fn tool_cursor(ui: &Ui, pos: Pos2, tool: Tool) {
    const HALF: f32 = 12.0;
    ui.ctx().set_cursor_icon(egui::CursorIcon::None);
    let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("tool-cursor")));
    let rect = Rect::from_center_size(pos - tool_tip(tool) * HALF, egui::Vec2::splat(HALF * 2.0));
    // A shadow under it, so it reads on clips of any colour.
    icon(&p, tool_icon(tool), rect.translate(vec2(1.0, 1.0)), t::TEXT_DARK());
    icon(&p, tool_icon(tool), rect, t::TEXT());
}

/// Paints `icon` to fit `rect`. The transport's play, stop and record are solid; every other
/// glyph is line art with round ends, drawn in a square from -1 to 1.
pub fn icon(p: &egui::Painter, icon: Icon, rect: Rect, color: Color32) {
    let (c, s) = (rect.center(), rect.width().min(rect.height()) * 0.5);
    let at = |x: f32, y: f32| pos2(c.x + x * s, c.y + y * s);
    // Two units of a 24-unit grid, whatever the size, and never thinner than reads.
    let stroke = Stroke::new((s / 6.0).max(1.1), color);
    let poly = |pts: &[Pos2]| {
        p.add(Shape::convex_polygon(pts.to_vec(), color, Stroke::NONE));
    };
    // An open line through the points, its ends rounded off.
    let path = |pts: &[(f32, f32)]| {
        let pts: Vec<Pos2> = pts.iter().map(|(x, y)| at(*x, *y)).collect();
        for end in [pts.first(), pts.last()].into_iter().flatten() {
            p.circle_filled(*end, stroke.width / 2.0, color);
        }
        p.add(Shape::line(pts, stroke));
    };
    let closed = |pts: &[(f32, f32)]| {
        p.add(Shape::closed_line(pts.iter().map(|(x, y)| at(*x, *y)).collect(), stroke));
    };
    let frame = |x0: f32, y0: f32, x1: f32, y1: f32, round: f32| {
        p.rect_stroke(Rect::from_min_max(at(x0, y0), at(x1, y1)), round * s, stroke, StrokeKind::Middle);
    };
    let ring = |x: f32, y: f32, r: f32| {
        p.circle_stroke(at(x, y), r * s, stroke);
    };
    let dot = |x: f32, y: f32| {
        p.circle_filled(at(x, y), 1.1, color);
    };
    // An arc round (x, y), from one angle to another in turns clockwise from three o'clock.
    let bend = |x: f32, y: f32, r: f32, from: f32, to: f32| {
        let pts: Vec<(f32, f32)> =
            (0..=12).map(|i| std::f32::consts::TAU * (from + (to - from) * i as f32 / 12.0)).map(|a| (x + r * a.cos(), y + r * a.sin())).collect();
        path(&pts);
    };
    match icon {
        Icon::Play => poly(&[at(-0.45, -0.6), at(0.6, 0.0), at(-0.45, 0.6)]),
        Icon::Stop => {
            p.rect_filled(Rect::from_min_max(at(-0.5, -0.5), at(0.5, 0.5)), 1.5, color);
        }
        Icon::Record => {
            p.circle_filled(c, s * 0.55, color);
        }
        Icon::Left => path(&[(0.25, -0.5), (-0.25, 0.0), (0.25, 0.5)]),
        Icon::Up => path(&[(-0.5, 0.25), (0.0, -0.25), (0.5, 0.25)]),
        Icon::Down => path(&[(-0.5, -0.25), (0.0, 0.25), (0.5, -0.25)]),
        // Five points, every other one drawn in.
        Icon::Star => closed(
            &(0..10)
                .map(|i| {
                    let (angle, reach) = ((i as f32 * 36.0 - 90.0).to_radians(), if i % 2 == 0 { 0.9 } else { 0.38 });
                    (angle.cos() * reach, angle.sin() * reach + 0.08)
                })
                .collect::<Vec<_>>(),
        ),
        // A lens on its handle.
        Icon::Search => {
            ring(-0.15, -0.15, 0.55);
            path(&[(0.25, 0.25), (0.8, 0.8)]);
        }
        Icon::Right => path(&[(-0.25, -0.5), (0.25, 0.0), (-0.25, 0.5)]),
        // Clips laid along two tracks.
        Icon::Playlist => {
            frame(-0.85, -0.7, 0.15, -0.1, 0.12);
            frame(-0.15, 0.1, 0.85, 0.7, 0.12);
        }
        // An octave of keys.
        Icon::PianoRoll => {
            frame(-0.8, -0.7, 0.8, 0.7, 0.15);
            for x in [-0.27, 0.27] {
                path(&[(x, 0.05), (x, 0.7)]);
                p.rect_filled(Rect::from_min_max(at(x - 0.13, -0.7), at(x + 0.13, 0.05)), 1.0, color);
            }
        }
        // Channels, each with its light and its row of steps.
        Icon::Rack => {
            for y in [-0.55, 0.0, 0.55] {
                ring(-0.62, y, 0.17);
                path(&[(-0.25, y), (0.82, y)]);
            }
        }
        // Three faders.
        Icon::Mixer => {
            for (x, y) in [(-0.55, 0.25), (0.0, -0.3), (0.55, 0.1)] {
                path(&[(x, -0.8), (x, 0.8)]);
                path(&[(x - 0.22, y), (x + 0.22, y)]);
            }
        }
        Icon::Browser | Icon::Folder => closed(&[(-0.85, -0.6), (-0.3, -0.6), (-0.12, -0.38), (0.85, -0.38), (0.85, 0.68), (-0.85, 0.68)]),
        Icon::Metronome => {
            closed(&[(-0.25, -0.75), (0.25, -0.75), (0.6, 0.75), (-0.6, 0.75)]);
            path(&[(0.0, 0.42), (0.48, -0.5)]);
        }
        // An arc over the top with the head of an arrow where it lands.
        Icon::Undo | Icon::Redo => {
            let side = if icon == Icon::Undo { -1.0 } else { 1.0 };
            let pts: Vec<(f32, f32)> =
                (0..=12).map(|i| std::f32::consts::PI * (1.0 + i as f32 / 12.0)).map(|a| (-side * 0.55 * a.cos(), 0.25 + 0.6 * a.sin())).collect();
            path(&pts);
            path(&[(side * 0.92, 0.0), (side * 0.55, 0.3), (side * 0.2, -0.02)]);
        }
        Icon::Panic => {
            ring(0.0, 0.0, 0.75);
            path(&[(-0.5, -0.5), (0.5, 0.5)]);
        }
        Icon::Plus => {
            path(&[(-0.6, 0.0), (0.6, 0.0)]);
            path(&[(0.0, -0.6), (0.0, 0.6)]);
        }
        // A pencil, point down.
        Icon::Draw => {
            closed(&[(0.4, -0.8), (0.8, -0.4), (-0.25, 0.65), (-0.8, 0.8), (-0.65, 0.25)]);
            path(&[(-0.65, 0.25), (-0.25, 0.65)]);
        }
        Icon::Paint => brush(p, rect, color),
        Icon::Delete => {
            path(&[(-0.6, -0.6), (0.6, 0.6)]);
            path(&[(-0.6, 0.6), (0.6, -0.6)]);
        }
        // A loudspeaker, crossed out.
        Icon::Mute => {
            closed(&[(-0.9, -0.25), (-0.5, -0.25), (-0.05, -0.7), (-0.05, 0.7), (-0.5, 0.25), (-0.9, 0.25)]);
            path(&[(0.3, -0.3), (0.9, 0.3)]);
            path(&[(0.3, 0.3), (0.9, -0.3)]);
        }
        // A clip or a note cut in two by a blade.
        Icon::Slice => {
            frame(-0.9, -0.3, -0.3, 0.3, 0.1);
            frame(0.3, -0.3, 0.9, 0.3, 0.1);
            path(&[(0.0, -0.85), (0.0, 0.85)]);
        }
        // The corners of a selection box.
        Icon::Select => {
            for (x, y) in [(-0.8, -0.65), (0.8, -0.65), (0.8, 0.65), (-0.8, 0.65)] {
                path(&[(x * 0.35, y), (x, y), (x, y * 0.25)]);
            }
        }
        // A playhead with an arrow running after it.
        Icon::Follow => {
            poly(&[at(-0.95, -0.85), at(-0.25, -0.85), at(-0.6, -0.3)]);
            path(&[(-0.6, -0.3), (-0.6, 0.85)]);
            path(&[(-0.1, 0.3), (0.9, 0.3)]);
            path(&[(0.5, -0.1), (0.9, 0.3), (0.5, 0.7)]);
        }
        // The computer keyboard: a row of keys over the space bar.
        Icon::Keyboard => {
            frame(-0.9, -0.6, 0.9, 0.6, 0.18);
            for x in [-0.5, -0.17, 0.17, 0.5] {
                dot(x, -0.15);
            }
            path(&[(-0.42, 0.25), (0.42, 0.25)]);
        }
        // A grid of steps.
        Icon::StepEdit => {
            for y in [-0.6, 0.0, 0.6] {
                for x in [-0.6, 0.0, 0.6] {
                    dot(x, y);
                }
            }
        }
        Icon::Cut => {
            ring(-0.42, 0.52, 0.24);
            ring(0.42, 0.52, 0.24);
            path(&[(-0.28, 0.33), (0.45, -0.8)]);
            path(&[(0.28, 0.33), (-0.45, -0.8)]);
        }
        Icon::Mic => {
            frame(-0.28, -0.85, 0.28, 0.2, 0.28);
            bend(0.0, -0.1, 0.55, 0.0, 0.5);
            path(&[(0.0, 0.45), (0.0, 0.85)]);
            path(&[(-0.32, 0.85), (0.32, 0.85)]);
        }
        Icon::Help => {
            ring(0.0, 0.0, 0.85);
            path(&[(-0.28, -0.25), (-0.2, -0.45), (0.0, -0.52), (0.2, -0.45), (0.28, -0.27), (0.14, -0.08), (0.0, 0.02), (0.0, 0.16)]);
            dot(0.0, 0.42);
        }
        // A disk: its shutter and its label.
        Icon::Save => {
            closed(&[(-0.8, -0.8), (0.5, -0.8), (0.8, -0.5), (0.8, 0.8), (-0.8, 0.8)]);
            path(&[(-0.4, -0.8), (-0.4, -0.38), (0.3, -0.38), (0.3, -0.8)]);
            ring(0.0, 0.3, 0.22);
        }
        // A page with an arrow leaving it.
        Icon::Export => {
            path(&[(0.35, -0.1), (0.35, -0.45), (0.0, -0.85), (-0.75, -0.85), (-0.75, 0.85), (0.35, 0.85), (0.35, 0.6)]);
            path(&[(0.0, -0.85), (0.0, -0.45), (0.35, -0.45)]);
            path(&[(-0.2, 0.25), (0.92, 0.25)]);
            path(&[(0.62, -0.05), (0.92, 0.25), (0.62, 0.55)]);
        }
        Icon::Info => {
            ring(0.0, 0.0, 0.85);
            path(&[(0.0, -0.05), (0.0, 0.45)]);
            dot(0.0, -0.38);
        }
        Icon::Hourglass => {
            path(&[(-0.62, -0.85), (0.62, -0.85)]);
            path(&[(-0.62, 0.85), (0.62, 0.85)]);
            closed(&[(-0.45, -0.85), (0.45, -0.85), (0.08, 0.0), (0.45, 0.85), (-0.45, 0.85), (-0.08, 0.0)]);
        }
        Icon::Stopwatch => {
            ring(0.0, 0.12, 0.72);
            path(&[(0.0, -0.6), (0.0, -0.85)]);
            path(&[(-0.22, -0.85), (0.22, -0.85)]);
            path(&[(0.0, 0.12), (0.3, -0.2)]);
        }
        // Two takes, laid over one another.
        Icon::Blend => {
            ring(-0.3, 0.0, 0.55);
            ring(0.3, 0.0, 0.55);
        }
        Icon::Loop => {
            path(&[(-0.8, 0.1), (-0.8, -0.4), (0.6, -0.4)]);
            path(&[(0.35, -0.65), (0.6, -0.4), (0.35, -0.15)]);
            path(&[(0.8, -0.1), (0.8, 0.4), (-0.6, 0.4)]);
            path(&[(-0.35, 0.15), (-0.6, 0.4), (-0.35, 0.65)]);
        }
        Icon::Magnet => {
            bend(0.0, 0.05, 0.55, 0.0, 0.5);
            path(&[(-0.55, 0.05), (-0.55, -0.75)]);
            path(&[(0.55, 0.05), (0.55, -0.75)]);
            path(&[(-0.78, -0.42), (-0.32, -0.42)]);
            path(&[(0.32, -0.42), (0.78, -0.42)]);
        }
        // Three sliders, each with its knob.
        Icon::Settings => {
            for (y, x) in [(-0.55, 0.35), (0.0, -0.3), (0.55, 0.15)] {
                path(&[(-0.85, y), (0.85, y)]);
                p.circle_filled(at(x, y), 0.2 * s + 0.75, color);
            }
        }
        Icon::Wave => path(&[(-0.9, 0.0), (-0.45, 0.0), (-0.22, -0.65), (0.1, 0.65), (0.32, 0.0), (0.9, 0.0)]),
        Icon::File => {
            closed(&[(-0.65, -0.85), (0.2, -0.85), (0.65, -0.4), (0.65, 0.85), (-0.65, 0.85)]);
            path(&[(0.2, -0.85), (0.2, -0.4), (0.65, -0.4)]);
            path(&[(-0.35, 0.15), (0.35, 0.15)]);
            path(&[(-0.35, 0.48), (0.35, 0.48)]);
        }
        Icon::Speaker => {
            closed(&[(-0.85, -0.28), (-0.45, -0.28), (-0.05, -0.68), (-0.05, 0.68), (-0.45, 0.28), (-0.85, 0.28)]);
            bend(-0.05, 0.0, 0.42, -0.14, 0.14);
            bend(-0.05, 0.0, 0.78, -0.14, 0.14);
        }
        // A plug on its lead: the plugin picker.
        Icon::Plug => {
            frame(-0.5, -0.25, 0.5, 0.35, 0.15);
            path(&[(-0.22, -0.25), (-0.22, -0.75)]);
            path(&[(0.22, -0.25), (0.22, -0.75)]);
            path(&[(0.0, 0.35), (0.0, 0.88)]);
        }
    }
}

/// How far the pointer's presence has eased in on a control, 0..1: hover lights up over a tenth
/// of a second instead of snapping.
pub fn hover(p: &egui::Painter, resp: &Response) -> f32 {
    p.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered() || resp.dragged(), t::motion(0.1))
}

/// A push-button face: a key going towards the hairline grey under the pointer, a shade darker
/// while held; lit in the accent when `active`. Returns how near the pointer is.
pub fn button_face(p: &egui::Painter, rect: Rect, resp: &Response, color: Color32, active: bool) -> f32 {
    // A lit key is a pressed one to a screen reader.
    if active {
        p.ctx().accesskit_node_builder(resp.id, |node| node.set_toggled(true.into()));
    }
    let near = hover(p, resp);
    if active {
        lit(p, rect, 3.0, near);
    } else {
        raised(p, rect, 3.0, mix(color, t::HAIRLINE(), 0.35 * near), resp.is_pointer_button_down_on());
    }
    near
}

/// A toolbar button with an icon (two thirds of the key's height): a key that lights when `active`.
pub fn icon_button(app: &mut LoopcraftApp, ui: &Ui, id: &str, rect: Rect, glyph: Icon, active: bool, color: Color32, hint: &str) -> Response {
    let resp = hit(app, ui, id, rect, Sense::click(), hint);
    let p = ui.painter();
    button_face(p, rect, &resp, t::BUTTON(), active);
    let glyph_rect = Rect::from_center_size(rect.center(), egui::Vec2::splat(rect.width().min(rect.height()) * 2.0 / 3.0))
        .translate(vec2(0.0, if resp.is_pointer_button_down_on() { 1.0 } else { 0.0 }));
    icon(p, glyph, glyph_rect, if active { t::TEXT_DARK() } else { color });
    resp
}

/// The face of a key that shows only under the pointer or lit; returns how near the pointer is.
fn bare_face(p: &egui::Painter, rect: Rect, resp: &Response, active: bool) -> f32 {
    let near = hover(p, resp);
    if active {
        p.ctx().accesskit_node_builder(resp.id, |node| node.set_toggled(true.into()));
        lit(p, rect, 2.0, near);
    } else if near > 0.02 {
        p.rect_filled(rect, corner(rect, 2.0), t::HAIRLINE().gamma_multiply(0.55 * near));
    }
    near
}

/// A key that is its glyph alone until the pointer comes to it (a face shows) or it is on (it
/// lights): the keys of a capsule and of a window's title bar.
pub fn bare_button(app: &mut LoopcraftApp, ui: &Ui, id: &str, rect: Rect, glyph: Icon, active: bool, color: Color32, hint: &str) -> Response {
    let resp = hit(app, ui, id, rect, Sense::click(), hint);
    let p = ui.painter();
    let near = bare_face(p, rect, &resp, active);
    let side = (rect.width().min(rect.height()) * 0.72).min(18.0);
    let glyph_rect =
        Rect::from_center_size(rect.center(), egui::Vec2::splat(side)).translate(vec2(0.0, if resp.is_pointer_button_down_on() { 1.0 } else { 0.0 }));
    icon(p, glyph, glyph_rect, if active { t::TEXT_DARK() } else { mix(color, Color32::WHITE, near * 0.6) });
    resp
}

/// A key in an editor's tool strip with its glyph (when it has one; the caller paints a caption),
/// lit while `active`.
pub fn strip_button(app: &mut LoopcraftApp, ui: &Ui, p: &egui::Painter, id: &str, rect: Rect, glyph: Option<Icon>, active: bool, hint: &str) -> Response {
    let resp = hit(app, ui, id, rect, Sense::click(), hint);
    // The strip's keys are their glyphs until the pointer comes or they light.
    let near = bare_face(p, rect, &resp, active);
    if let Some(glyph) = glyph {
        icon(
            p,
            glyph,
            Rect::from_center_size(rect.center(), egui::Vec2::splat(rect.height().min(rect.width()) * 0.75)),
            if active { t::TEXT_DARK() } else { mix(t::TEXT(), Color32::WHITE, near) },
        );
    }
    resp
}

/// A push button with a caption, lit when `active`. Returns whether it was clicked.
pub fn text_button(app: &mut LoopcraftApp, ui: &Ui, id: &str, rect: Rect, caption: &str, active: bool, hint: &str) -> bool {
    let resp = hit(app, ui, id, rect, Sense::click(), hint);
    let p = ui.painter();
    button_face(p, rect, &resp, t::BUTTON(), active);
    access(app, ui, resp.id, |node| node.set_label(caption));
    let down = vec2(0.0, if resp.is_pointer_button_down_on() { 1.0 } else { 0.0 });
    p.text(rect.center() + down, Align2::CENTER_CENTER, caption, font(12.0), if active { t::TEXT_DARK() } else { t::TEXT() });
    resp.clicked()
}

/// The mark of something that drops a list down: a small triangle, point down, around `centre`.
/// Drawn, as every symbol the bundled font may lack is.
pub fn caret(p: &egui::Painter, centre: Pos2, color: Color32) {
    p.add(Shape::convex_polygon(vec![centre + vec2(-4.0, -2.5), centre + vec2(4.0, -2.5), centre + vec2(0.0, 2.5)], color, Stroke::NONE));
}

/// A drop-down showing `shown`: a click lists `options` with the `current` one marked, and the
/// one picked is returned. Each entry registers as `<id>.<n>`.
pub fn dropdown(app: &mut LoopcraftApp, ui: &Ui, id: &str, rect: Rect, shown: &str, options: &[&str], current: Option<usize>, hint: &str) -> Option<usize> {
    let resp = hit(app, ui, id, rect, Sense::click(), hint);
    let p = ui.painter();
    access(app, ui, resp.id, |node| {
        node.set_role(Role::ComboBox);
        node.set_value(shown);
    });
    // A well with the choice in it: the lettering brightens and the caret lights under the pointer.
    let near = hover(p, &resp);
    sunken(p, rect, 3.0, t::INSET());
    let size = (rect.height() * 0.62).clamp(12.0, 17.0);
    label(p, Rect::from_min_max(rect.min + vec2(6.0, 0.0), rect.max - vec2(16.0, 0.0)), shown, size, mix(t::TEXT(), t::KNOB_MARK(), near));
    caret(p, rect.right_center() - vec2(10.0, 0.0), mix(t::TEXT_DIM(), t::ACCENT(), near));
    let mut picked = None;
    egui::Popup::menu(&resp).show(|ui| {
        for (n, name) in options.iter().enumerate() {
            let item = menu_row(ui, MenuRow::new(*name).mark(Mark::Radio(current == Some(n))), Sense::click());
            app.register_in(ui, &format!("{id}.{n}"), item.rect);
            app.focus.entry(&item, name, focus::Menu::Item);
            if item.clicked() {
                picked = Some(n);
                ui.close();
            }
        }
    });
    picked
}

/// A thin scroll bar in `rail` (lying down when it is wider than tall): the thumb is the `page` on
/// screen, `at` into the `total`. Returns where dragging the thumb or clicking the rail puts `at`.
pub fn scrollbar(app: &mut LoopcraftApp, ui: &Ui, p: &egui::Painter, id: &str, rail: Rect, at: f32, page: f32, total: f32, hint: &str) -> Option<f32> {
    let resp = hit(app, ui, id, rail, Sense::click_and_drag(), hint);
    let lying = rail.width() > rail.height();
    let (from, len) = if lying { (rail.left(), rail.width().max(1.0)) } else { (rail.top(), rail.height().max(1.0)) };
    let total = total.max(page).max(1.0);
    let travel = (total - page).max(1.0);
    access(app, ui, resp.id, |node| {
        focus::slider(node, at / travel, None);
        node.set_role(Role::ScrollBar);
    });
    // With the keyboard on it, an arrow turns a tenth of a page: Right goes on, and so does Down.
    if let Some(nudge) = app.focus.nudge(ui, &resp) {
        let on = if lying { 1.0 } else { -1.0 };
        let to = nudge.pixels().map_or_else(|| nudge.of(at / travel, 0.0) * travel, |pixels| at + on * pixels / 20.0 * page);
        return Some(to.clamp(0.0, total - page));
    }
    let along = |a: f32, b: f32| if lying { Rect::from_x_y_ranges(a..=b, rail.y_range()) } else { Rect::from_x_y_ranges(rail.x_range(), a..=b) };
    p.rect_filled(rail, 0.0, t::INSET());
    let thumb = along(from + len * at / total, from + len * (at + page) / total);
    // A pill inset from the rail, lighter under the pointer and lighter still while held.
    let thumb = thumb.shrink2(if lying { vec2(1.0, 2.0) } else { vec2(2.0, 1.0) });
    let face = mix(mix(t::BUTTON(), t::HAIRLINE(), 0.4), t::HAIRLINE(), hover(p, &resp));
    p.rect_filled(thumb, thumb.width().min(thumb.height()) / 2.0, if resp.dragged() { tint(face, 0.15) } else { face });
    let moved = if resp.dragged() {
        let delta = resp.drag_delta();
        Some(at + if lying { delta.x } else { delta.y } / len * total)
    } else {
        // A click on the rail centres the page there.
        resp.interact_pointer_pos().filter(|_| resp.clicked()).map(|pos| (if lying { pos.x } else { pos.y } - from) / len * total - page / 2.0)
    };
    moved.map(|to| to.clamp(0.0, total - page))
}

/// A padlock: a body with a shackle over it.
pub fn padlock(p: &egui::Painter, rect: Rect, color: Color32) {
    let (c, s) = (rect.center(), rect.width().min(rect.height()) * 0.5);
    p.rect_filled(Rect::from_min_max(pos2(c.x - s * 0.75, c.y - s * 0.1), pos2(c.x + s * 0.75, c.y + s)), 1.5, color);
    let shackle: Vec<Pos2> =
        (0..=8).map(|i| std::f32::consts::PI * (1.0 + i as f32 / 8.0)).map(|a| c + vec2(a.cos() * s * 0.45, -s * 0.1 + a.sin() * s * 0.8)).collect();
    p.add(Shape::line(shackle, Stroke::new(1.5, color)));
}

/// Height of a line in the scrolling lists.
pub const LINE: f32 = 24.0;

/// A scrolling list of `count` lines in `area`; `line` paints the nth into its rect. Only the
/// lines on screen are laid out.
pub fn list(app: &mut LoopcraftApp, ui: &mut Ui, id: &str, area: Rect, count: usize, mut line: impl FnMut(&mut LoopcraftApp, &Ui, usize, Rect)) {
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(area).id_salt(id));
    ui.set_clip_rect(area);
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::vertical().auto_shrink(false).show_rows(&mut ui, LINE, count, |ui, range| {
        for n in range {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), LINE), Sense::hover());
            // The scroll bar keeps its own strip.
            line(app, ui, n, rect.with_max_x(rect.right() - 10.0));
        }
    });
}

/// A display showing `text` (tempo, song position, pattern name) in a dark well.
pub fn lcd(p: &egui::Painter, rect: Rect, text: &str, size: f32, color: Color32, align: Align2) {
    sunken(p, rect, 3.0, t::INSET_DARK());
    let inner = rect.shrink2(vec2(6.0, 0.0));
    p.with_clip_rect(rect).text(align.pos_in_rect(&inner), align, text, t::display(size), color);
}

/// Text clipped to `rect`, left-aligned and vertically centred.
pub fn label(p: &egui::Painter, rect: Rect, text: &str, size: f32, color: Color32) {
    p.with_clip_rect(rect).text(rect.left_center(), Align2::LEFT_CENTER, text, font(size), color);
}

/// How far up a meter `db` reads: -48 dB..+6 dB over the height, so 0 dB sits at 0.89.
pub fn meter_frac(db: f32) -> f32 {
    ((db + 48.0) / 54.0).clamp(0.0, 1.0)
}

/// A stereo peak meter (levels are linear gain): green, turning amber then red near the top.
pub fn meter(p: &egui::Painter, rect: Rect, levels: [f32; 2]) {
    sunken(p, rect, 1.0, t::FADER_SLOT());
    let inner = rect.shrink(1.0);
    let w = inner.width() / 2.0;
    let y_of = |frac: f32| inner.bottom() - inner.height() * frac;
    let zones =
        [(0.0, 0.7, tint(t::METER_LOW(), -0.3), t::METER_LOW()), (0.7, 0.89, t::METER_LOW(), t::METER_HIGH()), (0.89, 1.0, t::METER_HIGH(), t::RECORD())];
    for (i, level) in levels.into_iter().enumerate() {
        let frac = meter_frac(20.0 * level.max(1e-6).log10());
        let (x0, x1) = (inner.left() + w * i as f32 + 0.5, inner.left() + w * (i as f32 + 1.0) - 0.5);
        for (from, to, low, high) in zones {
            if frac > from {
                let top = frac.min(to);
                shade(p, Rect::from_min_max(pos2(x0, y_of(top)), pos2(x1, y_of(from))), mix(low, high, (top - from) / (to - from)), low);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_cached_is_made_once_and_let_go_a_frame_after_it_was_last_asked_for() {
        let (ctx, mut made) = (egui::Context::default(), 0);
        let mut frame = |ask: bool| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                if ask {
                    let value = cached(ui.ctx(), "test.cached", 7u8, || {
                        made += 1;
                        "made"
                    });
                    assert_eq!(value, "made");
                }
            });
            out.textures_delta.clear();
        };
        for ask in [true, true, true, false, true, true] {
            frame(ask);
        }
        assert_eq!(made, 2, "made once for the frames that ask one after the other, and again after one that did not");
    }

    #[test]
    fn hints_name_the_bound_shortcut_and_menu_labels_become_ids() {
        // The preferences are process-wide and other tests rebind keys: whatever undo is on now.
        let hint = shortcut_hint("Undo", "edit.undo");
        assert!(hint == "Undo" || hint.starts_with("Undo (") && hint.ends_with(')') && hint.len() > "Undo ()".len(), "{hint}");
        assert_eq!(shortcut_hint("Stop", "no.such"), "Stop", "nothing bound: the label alone");
        for (label, id) in [("Rename…", "rename"), ("Fill each 2 steps", "fillEach2Steps"), ("Route to this track only", "routeToThisTrackOnly"), ("", "")] {
            assert_eq!(menu_id(label), id);
        }
        // On every colour a channel or a mixer track can be given, the lettering is the other way bright.
        let bright = |c: Color32| u32::from(c.r()) + u32::from(c.g()) + u32::from(c.b());
        for fill in SWATCHES.map(t::rgb_of).into_iter().chain([Color32::BLACK, Color32::WHITE]) {
            assert!(bright(ink(fill)).abs_diff(bright(fill)) > 250, "{fill:?}");
        }
    }
}
