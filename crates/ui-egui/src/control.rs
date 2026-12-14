//! The control channel: how agents (the MCP server, the CLI bridge, the snapshot harness) drive
//! the running UI. Methods:
//!
//! | Method | Params | Result |
//! |---|---|---|
//! | `engine.execute` | `command`, `params?` | the command's result |
//! | `engine.commands` | | every command: id, label, menu, shortcut, params |
//! | `engine.inspect` | | project, selection, transport, view, file state, meters |
//! | `ui.widgets` | `prefix?` | automation id and rect of every control on screen; `value`, where a control has one, is what a screen reader is told of it (`+3.2 dB` on a fader or a peak read-out, `Position: 5:01:00` on the transport's display, `Voices: 3` in the performance monitor, a knob's setting in its units); `hint: false` on a painted control that shows nothing in the hint bar |
//! | `ui.click` | `id` or `x`,`y`; `button?` (primary, secondary, middle), `double?`, modifiers | |
//! | `ui.move` | `id` or `x`,`y` | moves the pointer there without pressing (hover: hints, tool cursors) |
//! | `ui.drag` | `from`, `to` (each an id or `[x, y]`), `steps?`, `button?`, modifiers | |
//! | `ui.scroll` | `id` or `x`,`y`; `dx?`, `dy?`, modifiers | |
//! | `ui.key` | `key` (egui key name), `action?` (press, down, up), modifiers | |
//! | `ui.text` | `text` | |
//! | `ui.screenshot` | `path` | writes a PNG of the window (needs a real window; the headless harness has `snap`) |
//! | `harness.advance` | `seconds` (up to 60) | plays that much of the song into nothing, and renders that much of each background job a frame is the clock of: `tick`, `playing` |
//!
//! `harness.advance` is the clock of a host without an audio device (the snapshot harness, tests):
//! there nothing moves the playhead, so recording, automation and the meters stand still until it
//! is called. With a device running it skips the song ahead. What follows the playhead is read once
//! a frame: while recording, advance by less than the pattern at a time, so a wrap is seen.
//!
//! Modifiers are the booleans `ctrl`, `shift`, `alt`. Input is queued and plays back over the
//! following frames, one pointer event per frame, exactly as a person's input would arrive. The
//! second click of a `double` click arrives whole in the frame after the first, so the pair is a
//! double-click at any frame rate up to a third of a second a frame.
//!
//! A `ui.click` by id on a control that a scroll area has out of sight (a row far down a menu or
//! a list; `ui.widgets` lists those too) scrolls it into sight first, then clicks it and replies.
//!
//! Requests are answered in the app's frames. A request no frame takes on within two seconds
//! (`UNDRAWN_AFTER`) is given up on, and never carried out: the window isn't being drawn, which
//! is the case on some systems while it is minimised or hidden or the screen is off or locked (a
//! Wayland compositor sends no frames to a window nobody can see). The reply says so at once
//! rather than after the 30 s (`ANSWER_WITHIN`) a request that was taken on may take.
//!
//! `ui.widgets` is answered after the frame that follows the request: that frame notes the value
//! each control tells, which no other frame spends anything on (without a screen reader nothing is
//! told at all), and the list is of the controls as that frame laid them out.
//!
//! # Ids of menus and lists
//!
//! The entries of an open menu or list are controls too, listed by `ui.widgets` while it is open:
//!
//! | What | Id | Example |
//! |---|---|---|
//! | The right-click (or click) menu of a control, or of the row or strip it is in | `<control>.menu.<item>` | `rack.0.menu.rotateLeft`, `mixer.3.menu.color5`, `playlist.track2.menu.rename`, `pattern.picker.menu.mergeWithNext`, `playlist.marker.menu.loop`, `mixer.slot1.menu.reverb`, `plugin.Channel(0).presets.menu.<preset>` |
//! | An entry of a submenu of such a menu | `<control>.menu.<submenu>.<item>`, after a click on `<control>.menu.<submenu>` | `mixer.slot0.menu.replace.delay` |
//! | The rows of a drop-down | `<control>.<n>`, counted from 0 | `piano.channel.2`, `pattern.picker.1` |
//! | The lines of the welcome window, by column (`start`, `recent`, `learn`) | `welcome.<column>.<n>` | `welcome.learn.0` |
//! | The main menu bar | `menu.<name>` | `menu.file`, `menu.help` |
//! | A command in the main menu | `menu.<command id>` | `menu.file.save`, `menu.view.mixer` |
//! | A submenu of the main menu | `menu.<name>.sub.<submenu>` | `menu.file.sub.export` |
//! | An instrument in the Add menu, a link in the Help menu | `menu.add.<kind>`, `menu.<link id>` | `menu.add.pluck`, `menu.help.discord` |
//!
//! `<item>` is the entry's label in camel case (`Rotate left` is `rotateLeft`), or the id of what
//! it stands for (a plugin kind, `color<n>`). The menus of an editor's grid are not named after one
//! control, because they belong to whatever was clicked there: a clip's menu in the playlist is
//! `playlist.menu.<item>`, an automation point's `playlist.point.<item>`, and the piano roll's
//! (its Tools key and a right-click on empty space) `piano.menu.<item>`. The piano roll's View key
//! lists its entries as `piano.view.<item>`.

use egui::{Event, Modifiers, PointerButton, Pos2, pos2};
use serde_json::{Value, json};

use crate::LoopcraftApp;

/// A `ui.click` on a control that a scroll area has out of sight (a row far down a menu): the
/// control is scrolled to first, and the click and its reply follow once it has come to rest.
pub(crate) struct Reveal {
    pub id: String,
    params: Value,
    reply: std::sync::mpsc::Sender<Value>,
    /// Where the control was last frame, and whether that is in sight and where it was before.
    pub seen: Option<egui::Rect>,
    pub ready: bool,
    /// Frames it is still waited for.
    patience: u32,
}

/// The most `harness.advance` plays in one request.
const MAX_ADVANCE_SECS: f64 = 60.0;

/// Frames a control is given to scroll into sight: scrolling eases in over a third of a second.
const REVEAL_FRAMES: u32 = 90;

pub(crate) fn is_pointer(e: &Event) -> bool {
    matches!(e, Event::PointerMoved(_) | Event::PointerButton { .. } | Event::MouseWheel { .. })
}

/// `Ctrl+Shift+S` → an egui shortcut (Ctrl is Cmd on macOS).
pub(crate) fn parse_shortcut(text: &str) -> Option<egui::KeyboardShortcut> {
    let mut modifiers = Modifiers::NONE;
    let mut key = None;
    for part in text.split('+') {
        match part {
            "Ctrl" => modifiers |= Modifiers::COMMAND,
            "Shift" => modifiers |= Modifiers::SHIFT,
            "Alt" => modifiers |= Modifiers::ALT,
            name => key = egui::Key::from_name(name),
        }
    }
    Some(egui::KeyboardShortcut::new(modifiers, key?))
}

/// The other way: the one spelling the preferences keep (`Ctrl+Shift+Alt+Key`, keys by name).
pub(crate) fn format_shortcut(modifiers: Modifiers, key: egui::Key) -> String {
    let held = [(modifiers.command, "Ctrl"), (modifiers.shift, "Shift"), (modifiers.alt, "Alt")];
    held.into_iter().filter_map(|(held, name)| held.then_some(name)).chain([key.name()]).collect::<Vec<_>>().join("+")
}

fn modifiers(p: &Value) -> Modifiers {
    let on = |k: &str| p.get(k).and_then(Value::as_bool).unwrap_or(false);
    Modifiers { alt: on("alt"), ctrl: on("ctrl"), shift: on("shift"), mac_cmd: false, command: on("ctrl") }
}

fn button(p: &Value) -> Result<PointerButton, String> {
    match p.get("button").and_then(Value::as_str).unwrap_or("primary") {
        "primary" | "left" => Ok(PointerButton::Primary),
        "secondary" | "right" => Ok(PointerButton::Secondary),
        "middle" => Ok(PointerButton::Middle),
        other => Err(format!("button '{other}' is not primary, secondary or middle")),
    }
}

impl LoopcraftApp {
    /// A point given as a widget id or `[x, y]`.
    fn point(&self, v: &Value) -> Result<Pos2, String> {
        match v {
            Value::String(id) => self
                .last_widgets
                .iter()
                .rev()
                .find(|(w, _)| w == id)
                .map(|(_, r)| r.center())
                .ok_or_else(|| format!("no control '{id}' on screen (see ui.widgets)")),
            Value::Array(a) => match (a.first().and_then(Value::as_f64), a.get(1).and_then(Value::as_f64)) {
                (Some(x), Some(y)) => Ok(pos2(x as f32, y as f32)),
                _ => Err("a point is [x, y]".into()),
            },
            _ => Err("a point is a control id or [x, y]".into()),
        }
    }

    /// The target of click and scroll: `id`, or `x` and `y`.
    fn target(&self, p: &Value) -> Result<Pos2, String> {
        match p.get("id") {
            Some(id) => self.point(id),
            None => self.point(&json!([p.get("x"), p.get("y")])).map_err(|_| "give 'id' or 'x' and 'y'".to_string()),
        }
    }

    /// Whether the control `id` was scrolled out of sight last frame.
    pub(crate) fn out_of_sight(&self, id: &str) -> bool {
        self.last_widgets.iter().rposition(|(widget, _)| widget == id).is_some_and(|at| self.last_clipped.contains(&at))
    }

    /// Answers a request; the requester may have gone away, and there is nothing to do about that.
    fn answer(&mut self, reply: &std::sync::mpsc::Sender<Value>, method: &str, params: &Value) {
        let _ = reply.send(match self.handle(method, params) {
            Ok(result) => json!({"ok": true, "result": result}),
            Err(error) => json!({"ok": false, "error": error}),
        });
    }

    /// The click that waits for its control (see [`Reveal`]) goes ahead once the control is at
    /// rest in sight, and is given up when it never gets there.
    fn reveal(&mut self) {
        let Some(mut reveal) = self.reveal.take() else { return };
        if reveal.ready {
            self.answer(&reveal.reply, "ui.click", &reveal.params);
        } else if reveal.patience == 0 {
            let _ = reveal.reply.send(json!({"ok": false, "error": format!("control '{}' could not be scrolled into view", reveal.id)}));
        } else {
            reveal.patience -= 1;
            self.reveal = Some(reveal);
        }
    }

    fn handle(&mut self, method: &str, p: &Value) -> Result<Value, String> {
        if let Some(result) = self.session.control(method, p) {
            return result;
        }
        match method {
            "ui.widgets" => {
                let prefix = p.get("prefix").and_then(Value::as_str).unwrap_or("");
                // The last value noted for a control is its own (see `Focus::values`).
                let values: std::collections::HashMap<egui::Id, &str> = self.focus.values.iter().map(|(id, value)| (*id, value.as_str())).collect();
                let listed = self.last_widgets.iter().enumerate().filter(|(_, (id, _))| id.starts_with(prefix)).map(|(n, (id, r))| {
                    let mut widget = json!({"id": id, "x": r.left(), "y": r.top(), "w": r.width(), "h": r.height()});
                    if let Some(value) = values.get(&egui::Id::new(id.as_str())) {
                        widget["value"] = json!(value);
                    }
                    // Listed in the order they were painted, so this is a search in a sorted list.
                    if self.last_unhinted.binary_search(&n).is_ok() {
                        widget["hint"] = json!(false);
                    }
                    widget
                });
                Ok(listed.collect())
            }
            "ui.click" => {
                let (pos, button, modifiers) = (self.target(p)?, button(p)?, modifiers(p));
                self.synthetic.push(Event::PointerMoved(pos));
                for _ in 0..if p.get("double").and_then(Value::as_bool) == Some(true) { 2 } else { 1 } {
                    for pressed in [true, false] {
                        self.synthetic.push(Event::PointerButton { pos, button, pressed, modifiers });
                    }
                }
                Ok(json!({"x": pos.x, "y": pos.y}))
            }
            "ui.move" => {
                let pos = self.target(p)?;
                self.synthetic.push(Event::PointerMoved(pos));
                Ok(json!({"x": pos.x, "y": pos.y}))
            }
            "ui.drag" => {
                let from = self.point(p.get("from").ok_or("'from' is required")?)?;
                let to = self.point(p.get("to").ok_or("'to' is required")?)?;
                let (button, modifiers) = (button(p)?, modifiers(p));
                let steps = p.get("steps").and_then(Value::as_u64).unwrap_or(8).clamp(1, 200);
                self.synthetic.push(Event::PointerMoved(from));
                self.synthetic.push(Event::PointerButton { pos: from, button, pressed: true, modifiers });
                self.synthetic.extend((1..=steps).map(|i| Event::PointerMoved(from + (to - from) * (i as f32 / steps as f32))));
                self.synthetic.push(Event::PointerButton { pos: to, button, pressed: false, modifiers });
                Ok(Value::Null)
            }
            "ui.scroll" => {
                let pos = self.target(p)?;
                let d = |k: &str| p.get(k).and_then(Value::as_f64).unwrap_or(0.0) as f32;
                self.synthetic.push(Event::PointerMoved(pos));
                self.synthetic.push(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(d("dx"), d("dy")),
                    phase: egui::TouchPhase::Move,
                    modifiers: modifiers(p),
                });
                Ok(Value::Null)
            }
            "ui.key" => {
                let name = p.get("key").and_then(Value::as_str).ok_or("'key' is required")?;
                let key = egui::Key::from_name(name).ok_or_else(|| format!("unknown key '{name}'"))?;
                let modifiers = modifiers(p);
                // A key that is held (a note of the typing keyboard) goes down and comes up in two requests.
                let pressed: &[bool] = match p.get("action").and_then(Value::as_str).unwrap_or("press") {
                    "press" => &[true, false],
                    "down" => &[true],
                    "up" => &[false],
                    other => return Err(format!("action '{other}' is not press, down or up")),
                };
                self.synthetic.extend(pressed.iter().map(|&pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }));
                Ok(Value::Null)
            }
            "ui.text" => {
                self.synthetic.push(Event::Text(p.get("text").and_then(Value::as_str).ok_or("'text' is required")?.to_string()));
                Ok(Value::Null)
            }
            "harness.advance" => {
                let seconds = p.get("seconds").and_then(Value::as_f64).filter(|s| s.is_finite() && *s >= 0.0).ok_or("'seconds' is required (0 or more)")?;
                let mut frames = (seconds.min(MAX_ADVANCE_SECS) * f64::from(self.session.with_renderer(|r| r.sample_rate()))) as usize;
                // Renders in the background that no thread has move with the clock.
                self.session.advance_jobs(frames);
                // A block at a time, as a device would ask for it; what is played is let go.
                let mut block = [0.0f32; 2048];
                while frames > 0 {
                    let now = frames.min(block.len() / 2);
                    self.session.with_renderer(|r| r.render(&mut block[..now * 2]));
                    frames -= now;
                }
                let (tick, playing) = self.session.with_renderer(|r| (r.pos_ticks(), r.playing));
                Ok(json!({"tick": tick, "playing": playing}))
            }
            other => Err(format!("unknown method '{other}'")),
        }
    }

    pub(crate) fn drain_control(&mut self, ctx: &egui::Context) {
        self.reveal();
        if self.reveal.is_some() {
            ctx.request_repaint();
        }
        // The frame just laid out noted the controls' values for these.
        for ask in std::mem::take(&mut self.widget_asks) {
            self.answer(&ask.reply, &ask.method, &ask.params);
        }
        let requests: Vec<_> = self.control.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default();
        for req in requests {
            // Its requester gave up waiting for a frame (see `ask`): it is not carried out late.
            if !req.take() {
                continue;
            }
            if req.method == "ui.widgets" {
                // Answered next frame: this one notes what each control tells (only now, as it costs).
                self.focus.reading = true;
                self.widget_asks.push(req);
                ctx.request_repaint();
                continue;
            }
            if let Some(id) = req.params.get("id").and_then(Value::as_str).filter(|id| req.method == "ui.click" && self.out_of_sight(id)) {
                // One at a time: a click that still waited is let go, and its requester hears nothing.
                self.reveal = Some(Reveal { id: id.to_string(), params: req.params, reply: req.reply, seen: None, ready: false, patience: REVEAL_FRAMES });
                ctx.request_repaint();
                continue;
            }
            if req.method == "ui.screenshot" {
                // Answered when the frame capture arrives (see `collect_screenshots`).
                self.shots.push((req.params.get("path").and_then(Value::as_str).unwrap_or("loopcraft.png").to_string(), req.reply));
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
                continue;
            }
            self.answer(&req.reply, &req.method, &req.params);
            ctx.request_repaint();
        }
    }

    pub(crate) fn collect_screenshots(&mut self, ctx: &egui::Context) {
        if self.shots.is_empty() {
            return;
        }
        let Some(image) = ctx.input(|i| i.events.iter().find_map(|e| if let Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None })) else {
            ctx.request_repaint();
            return;
        };
        for (path, reply) in self.shots.drain(..) {
            let saved = image::save_buffer(&path, image.as_raw(), image.width() as u32, image.height() as u32, image::ColorType::Rgba8);
            let _ = reply.send(match saved {
                Ok(()) => json!({"ok": true, "result": {"path": path, "width": image.width(), "height": image.height()}}),
                Err(e) => json!({"ok": false, "error": format!("{path}: {e}")}),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    use loopcraft_engine::Session;
    use serde_json::{Value, json};

    use crate::rig::{Rig, scratch_data};
    use crate::{UNDRAWN, ask_within};

    fn rig() -> Rig {
        scratch_data();
        Rig::with(Session::default(), 0.25)
    }

    fn tempo(rig: &Rig) -> f32 {
        rig.app().session.project.tempo
    }

    fn set_tempo() -> Value {
        json!({"command": "transport.tempo", "params": {"bpm": 133}})
    }

    #[test]
    fn a_request_no_frame_takes_on_fails_fast_with_the_reason_and_is_never_carried_out() {
        let mut rig = rig();
        let before = tempo(&rig);
        let requests = rig.requests();
        let started = Instant::now();
        // No frame runs while it waits, as for a window that isn't being drawn.
        let asker =
            std::thread::spawn(move || ask_within(&requests, "engine.execute", set_tempo(), || {}, Duration::from_millis(100), Duration::from_secs(30)));
        let reply = asker.join().unwrap();
        assert_eq!(reply, json!({"ok": false, "error": UNDRAWN}));
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());

        // The window is drawn again: what was given up on does not happen late.
        rig.frames(3);
        assert_eq!(tempo(&rig), before);
        // And the next request is answered as ever.
        rig.run("transport.tempo", json!({"bpm": 133}));
        assert_eq!(tempo(&rig), 133.0);
    }

    #[test]
    fn a_request_is_answered_by_the_frame_it_wakes() {
        let mut rig = rig();
        let requests = rig.requests();
        let (woke, wakes) = channel();
        let asker = std::thread::spawn(move || {
            let wake = move || woke.send(()).unwrap();
            ask_within(&requests, "engine.execute", set_tempo(), wake, Duration::from_secs(20), Duration::from_secs(30))
        });
        wakes.recv().unwrap();
        rig.frames(1);
        let reply = asker.join().unwrap();
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(tempo(&rig), 133.0);
    }

    #[test]
    fn a_request_a_frame_took_on_is_waited_for_past_the_limit_for_an_undrawn_window() {
        let mut rig = rig();
        let requests = rig.requests();
        let (woke, wakes) = channel();
        // `ui.widgets` is taken on by one frame and answered by the next.
        let asker = std::thread::spawn(move || {
            let wake = move || woke.send(()).unwrap();
            ask_within(&requests, "ui.widgets", json!({"prefix": "rack."}), wake, Duration::from_millis(200), Duration::from_secs(30))
        });
        wakes.recv().unwrap();
        rig.frames(1);
        std::thread::sleep(Duration::from_millis(500));
        rig.frames(1);
        let reply = asker.join().unwrap();
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(reply["result"].as_array().is_some_and(|widgets| !widgets.is_empty()), "{reply}");
    }
}
