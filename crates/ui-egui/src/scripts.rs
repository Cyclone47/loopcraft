//! View ▸ Script output, and the user's scripts in Tools ▸ Scripts. The window lists what the
//! scripts that ran answered, newest first (a click shows a line's whole answer below the list),
//! under a prompt that runs a line at a time: Tab completes a command id, Up and Down go through
//! what was typed, and the line under the prompt names what the command takes. What ran, what was
//! typed and the macro recorded are the engine's (`loopcraft_engine::scripts`); only the text
//! being typed and the line picked are kept here, in egui's memory.

use egui::{Align2, Rect, Ui, pos2, vec2};
use loopcraft_engine::COMMANDS;
use loopcraft_engine::scripts::Entry;
use serde_json::json;

use crate::pickers::row;
use crate::theme as t;
use crate::widgets::{self, LINE};
use crate::{LoopcraftApp, browser};

/// The prompt's text, how far back in what was typed Up has gone, the line picked in the list
/// (counted from the newest), and the frame the window was last drawn in.
#[derive(Clone, Default)]
struct Typed {
    text: String,
    back: usize,
    picked: Option<usize>,
    drawn: u64,
}

const ROW: f32 = 26.0;
/// The most command ids the line under the prompt names.
const OFFERED: usize = 6;

/// The window's body, in the room `area` of its well.
pub(crate) fn body(app: &mut LoopcraftApp, ui: &mut Ui, area: Rect) {
    let memory = egui::Id::new("scripts.typed");
    let mut typed: Typed = ui.data(|d| d.get_temp(memory)).unwrap_or_default();
    let frame = ui.ctx().cumulative_frame_nr();
    let opened = typed.drawn + 1 < frame;
    typed.drawn = frame;

    let (prompt, rest) = area.split_top_bottom_at_y(area.top() + ROW);
    let (field, go) = prompt.split_left_right_at_x(prompt.right() - 64.0);
    let (hint, rest) = rest.split_top_bottom_at_y(rest.top() + LINE);
    let (rest, foot) = rest.split_top_bottom_at_y(rest.bottom() - ROW);
    let (lines, detail) = rest.split_top_bottom_at_y(rest.bottom() - 96.0);

    let run = self::prompt(app, ui, field.with_max_x(field.right() - 6.0), &mut typed, opened);
    if widgets::text_button(app, ui, "scripts.run", go, "Run", false, "Run the line typed (Enter)") || run {
        submit(app, &mut typed);
    }
    let offered = offer(&typed.text);
    widgets::label(ui.painter(), hint.shrink2(vec2(4.0, 0.0)), &offered, 11.5, t::TEXT_DIM());
    widgets::readout(app, ui, "scripts.hint", hint, "Command", &offered, "What the command typed takes, or the ids that complete it (Tab)");

    entries(app, ui, lines.shrink2(vec2(0.0, 4.0)), &mut typed);
    answer(app, ui, detail, typed.picked);
    footer(app, ui, foot.with_min_y(foot.top() + 2.0));
    ui.data_mut(|d| d.insert_temp(memory, typed));
}

/// The prompt; whether Enter was pressed in it.
fn prompt(app: &mut LoopcraftApp, ui: &mut Ui, well: Rect, typed: &mut Typed, opened: bool) -> bool {
    let id = egui::Id::new("scripts.prompt");
    // The prompt's own keys, taken before the field sees them: Enter runs (and the caret stays),
    // Tab completes, Up and Down go through what was typed.
    let mut entered = false;
    if ui.memory(|m| m.has_focus(id)) {
        let [enter, tab, up, down] =
            ui.input_mut(|i| [egui::Key::Enter, egui::Key::Tab, egui::Key::ArrowUp, egui::Key::ArrowDown].map(|key| i.consume_key(egui::Modifiers::NONE, key)));
        entered = enter;
        let was = typed.text.clone();
        if tab {
            complete(&mut typed.text);
        }
        let history = app.session.scripts().history();
        let back = if up {
            (typed.back + 1).min(history.len())
        } else if down {
            typed.back.saturating_sub(1)
        } else {
            typed.back
        };
        if back != typed.back {
            typed.back = back;
            typed.text = if back == 0 { String::new() } else { history.get(history.len() - back).cloned().unwrap_or_default() };
        }
        if typed.text != was {
            // The caret goes to the end of what was completed or came back.
            let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            let end = egui::text::CCursor::new(typed.text.chars().count());
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
            state.store(ui.ctx(), id);
        }
    }
    widgets::sunken(ui.painter(), well, 3.0, t::INSET_DARK());
    let inside = well.shrink2(vec2(8.0, 0.0));
    let mut line = ui.new_child(egui::UiBuilder::new().max_rect(inside).layout(egui::Layout::left_to_right(egui::Align::Center)));
    // (Tab completes here: it does not take the caret on to the next control.)
    let edit = egui::TextEdit::singleline(&mut typed.text).id(id).frame(egui::Frame::NONE).margin(0.0).lock_focus(true);
    let edit = edit.char_limit(loopcraft_engine::scripts::MAX_BYTES);
    let edit = line.add(edit.hint_text("transport.tempo {\"bpm\": 128}").font(t::font(13.0)).text_color(t::TEXT()).desired_width(inside.width()));
    app.register("scripts.prompt", edit.rect);
    if edit.hovered() {
        app.hint = "Type a command and its JSON parameters, or a line of a script; Enter runs it".into();
    }
    // The caret is in the prompt when the window opens: it is there to be typed into.
    if opened {
        edit.request_focus();
    }
    entered
}

/// Runs the line typed, as a script of one line kept in the history.
fn submit(app: &mut LoopcraftApp, typed: &mut Typed) {
    let line = typed.text.trim().to_string();
    if line.is_empty() {
        return;
    }
    app.exec("script.run", json!({"text": line, "typed": true}));
    (typed.text, typed.back, typed.picked) = (String::new(), 0, None);
}

/// The ids of the commands that begin with what is typed, while the first word is being typed.
fn completions(text: &str) -> Option<Vec<&'static str>> {
    let typing = text.trim_start();
    if typing.is_empty() || typing.contains(char::is_whitespace) || typing.starts_with('$') {
        return None;
    }
    let lower = typing.to_lowercase();
    Some(COMMANDS.iter().map(|c| c.id).filter(|id| id.to_lowercase().starts_with(&lower)).collect())
}

/// Tab: the id typed so far grows to what all the commands it may be share, and a whole one
/// takes a space for its parameters.
fn complete(text: &mut String) {
    let Some(ids) = completions(text) else { return };
    let Some(first) = ids.first() else { return };
    if ids.len() == 1 {
        *text = format!("{first} ");
        return;
    }
    let shared = ids.iter().fold(first.len(), |len, id| first.bytes().zip(id.bytes()).take(len).take_while(|(a, b)| a == b).count());
    if let Some(prefix) = first.get(..shared).filter(|prefix| prefix.len() > text.trim().len()) {
        *text = prefix.to_string();
    }
}

/// The line under the prompt: what the command typed takes, or the ids that complete it.
fn offer(text: &str) -> String {
    let word = text.split_whitespace().next().unwrap_or_default();
    if let Some(c) = COMMANDS.iter().find(|c| c.id == word) {
        return format!("{}: {}", c.label, if c.params.is_empty() { "no parameters" } else { c.params });
    }
    match completions(text) {
        None if word.is_empty() => "Type a command, like transport.tempo {\"bpm\": 128}. Tab completes an id; Up and Down bring back what you typed.".into(),
        None => String::new(),
        Some(ids) if ids.is_empty() => format!("No command begins with '{}'", word),
        Some(ids) => {
            let more = ids.len().saturating_sub(OFFERED);
            let shown = ids.iter().take(OFFERED).copied().collect::<Vec<_>>().join("   ");
            if more > 0 { format!("Tab: {shown}   and {more} more") } else { format!("Tab: {shown}") }
        }
    }
}

/// What the scripts that ran answered, newest first.
fn entries(app: &mut LoopcraftApp, ui: &mut Ui, area: Rect, typed: &mut Typed) {
    let count = app.session.scripts().entries().len();
    if count == 0 {
        let none = "Nothing has run yet. Run a line above, a script from Tools > Scripts, or record a macro there.";
        widgets::label(ui.painter(), Rect::from_min_size(area.min, vec2(area.width(), LINE)), none, 12.0, t::TEXT_DIM());
        return;
    }
    let mut clicked = None;
    widgets::list(app, ui, "scripts.list", area, count, |app, ui, n, line| {
        let entries = app.session.scripts().entries();
        let Some(entry) = entries.get(entries.len().saturating_sub(n + 1)).cloned() else { return };
        let outcome = summary(&entry);
        let hint: String = format!("Line {}: {} = {outcome}", entry.line, entry.text).chars().take(300).collect();
        if row(app, ui, &format!("scripts.{n}"), line, typed.picked == Some(n), &hint).clicked() {
            clicked = Some(n);
        }
        let p = ui.painter();
        let (number, rest) = line.shrink2(vec2(6.0, 0.0)).split_left_right_at_x(line.left() + 40.0);
        let (text, result) = rest.split_left_right_at_fraction(0.55);
        p.text(number.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER, entry.line.to_string(), t::font(11.0), t::TEXT_DIM());
        widgets::label(p, text.with_max_x(text.right() - 8.0), &entry.text, 12.0, t::TEXT());
        widgets::label(p, result, &outcome, 11.0, if entry.result.is_err() { t::RECORD() } else { t::TEXT_DIM() });
    });
    if let Some(n) = clicked {
        typed.picked = (typed.picked != Some(n)).then_some(n);
    }
}

/// An answer on one line, or why the line failed.
fn summary(entry: &Entry) -> String {
    match &entry.result {
        Ok(serde_json::Value::Null) => "ok".into(),
        Ok(answer) => answer.to_string(),
        Err(why) => why.clone(),
    }
}

/// The whole answer of the line picked, laid out to be read.
fn answer(app: &mut LoopcraftApp, ui: &mut Ui, area: Rect, picked: Option<usize>) {
    widgets::sunken(ui.painter(), area, 3.0, t::INSET_DARK());
    let entries = app.session.scripts().entries();
    let entry = picked.and_then(|n| entries.get(entries.len().checked_sub(n + 1)?));
    let text = match entry.map(|entry| &entry.result) {
        None => "Click a line to read its whole answer here.".to_string(),
        Some(Ok(answer)) => serde_json::to_string_pretty(answer).unwrap_or_default(),
        Some(Err(why)) => why.clone(),
    };
    let color = if entry.is_some_and(|entry| entry.result.is_err()) {
        t::RECORD()
    } else if entry.is_some() {
        t::TEXT()
    } else {
        t::TEXT_DIM()
    };
    let inside = area.shrink2(vec2(8.0, 4.0));
    let mut box_ui = ui.new_child(egui::UiBuilder::new().max_rect(inside).id_salt("scripts.result"));
    box_ui.set_clip_rect(inside);
    egui::ScrollArea::vertical().auto_shrink(false).show(&mut box_ui, |ui| {
        ui.add(egui::Label::new(egui::RichText::new(&text).font(t::font(11.5)).color(color)).selectable(true));
    });
    widgets::readout(app, ui, "scripts.result", area, "Answer", &text, "The whole answer of the line picked in the list");
}

/// What is being recorded or how the lines went, and the window's buttons.
fn footer(app: &mut LoopcraftApp, ui: &mut Ui, area: Rect) {
    let console = app.session.scripts();
    let recording = console.recording();
    let (status, color) = match recording {
        Some(n) => (format!("Recording a macro: {n} command{}", if n == 1 { "" } else { "s" }), t::RECORD()),
        None => {
            let (lines, failed) = (console.entries().len(), console.entries().iter().filter(|e| e.result.is_err()).count());
            (format!("{lines} line{}, {failed} failed", if lines == 1 { "" } else { "s" }), t::TEXT_DIM())
        }
    };
    let mut x = area.right();
    let mut button = |width: f32| {
        x -= width;
        let rect = Rect::from_min_max(pos2(x, area.top()), pos2(x + width, area.bottom()));
        x -= 6.0;
        rect
    };
    let (clear, save, record) = (button(64.0), button(108.0), button(108.0));
    widgets::label(ui.painter(), area.with_max_x(record.left() - 8.0), &status, 11.5, color);
    if widgets::text_button(app, ui, "scripts.clear", clear, "Clear", false, "Forget the lines listed here") {
        app.exec("view.scriptOutput", json!({"clear": true}));
    }
    if widgets::text_button(
        app,
        ui,
        "scripts.save",
        save,
        "Save as script",
        false,
        "Keep the lines typed that ran, or the macro just recorded, as one of your scripts",
    ) {
        app.ask("Save as script", "", "script.save", json!({}));
    }
    let (caption, hint) = if recording.is_some() {
        ("Stop", "Stop recording: the macro shows here, ready to save")
    } else {
        ("Record macro", "Keep every command you run from now on as a script")
    };
    if widgets::text_button(app, ui, "scripts.record", record, caption, recording.is_some(), hint) {
        app.exec(if recording.is_some() { "script.stop" } else { "script.record" }, json!({}));
    }
}

/// Runs the user's script `name`, as one undo step; a failure shows in the Script output window.
/// Tools ▸ Scripts and the script's keyboard shortcut both run it here.
pub(crate) fn run(app: &mut LoopcraftApp, name: &str) {
    if app.exec("script.run", json!({"name": name})).is_none() {
        app.session.view.tools.script_output = true;
    }
}

/// Tools ▸ Scripts, below its commands: the user's scripts with their shortcuts (a click runs one)
/// and the folder they are kept in.
pub(crate) fn menu(app: &mut LoopcraftApp, ui: &mut Ui) {
    let names = loopcraft_engine::scripts::names();
    if !names.is_empty() {
        ui.separator();
    }
    let shortcuts = loopcraft_engine::prefs::script_shortcuts();
    for name in names {
        let keys = shortcuts.get(&name).map(String::as_str).unwrap_or_default();
        if widgets::menu_entry(app, ui, "menu.scripts.run", &name, &name, widgets::MenuRow::new(name.as_str()).shortcut(keys), true) {
            run(app, &name);
        }
    }
    ui.separator();
    if widgets::menu_item(app, ui, "menu.scripts", "folder", "Open scripts folder", true) {
        let shown = loopcraft_engine::scripts::folder()
            .map_err(|e| e.to_string())
            .and_then(|folder| std::fs::create_dir_all(&folder).and_then(|()| browser::reveal(&folder.to_string_lossy())).map_err(|e| e.to_string()));
        if let Err(why) = shown {
            app.status = why;
        }
    }
}

#[cfg(test)]
mod tests {
    use loopcraft_engine::Session;
    use serde_json::Value;

    use super::*;

    type Harness = egui_kittest::Harness<'static, LoopcraftApp>;

    fn harness() -> Harness {
        let mut session = Session::default();
        session.view.browser = false;
        let mut h = egui_kittest::Harness::builder().with_size(vec2(1400.0, 860.0)).build_eframe(|_| LoopcraftApp::new(session));
        h.run_steps(3);
        h
    }

    fn click(h: &mut Harness, id: &str) {
        let at = h.state().last_widgets.iter().rev().find(|(w, _)| w == id).unwrap_or_else(|| panic!("no control '{id}' on screen")).1.center();
        h.event(egui::Event::PointerMoved(at));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        }
        h.run_steps(3);
    }

    fn key(h: &mut Harness, key: egui::Key) {
        h.key_press(key);
        h.run_steps(2);
    }

    fn typed(h: &mut Harness, text: &str) {
        h.event(egui::Event::Text(text.into()));
        h.run_steps(2);
    }

    fn run(h: &mut Harness, id: &str, p: Value) -> Value {
        let out = h.state_mut().session.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"));
        h.run_steps(3);
        out
    }

    fn kept(h: &Harness) -> Typed {
        h.ctx.data(|d| d.get_temp::<Typed>(egui::Id::new("scripts.typed"))).unwrap_or_default()
    }

    #[test]
    fn the_prompt_runs_a_typed_command_completes_ids_and_recalls_lines() {
        let mut h = harness();
        run(&mut h, "view.scriptOutput", json!({}));
        assert!(h.state().last_widgets.iter().any(|(id, _)| id == "scripts.prompt"), "the window is open");
        // The caret is in the prompt as the window opens: typing goes there, not to the keyboard's notes.
        typed(&mut h, "transport.tem");
        key(&mut h, egui::Key::Tab);
        typed(&mut h, "{\"bpm\": 141}");
        key(&mut h, egui::Key::Enter);
        let session = &h.state().session;
        assert_eq!(session.project.tempo, 141.0);
        let last = session.scripts().entries().back().unwrap();
        assert_eq!((last.text.as_str(), &last.result), ("transport.tempo {\"bpm\": 141}", &Ok(json!({"bpm": 141.0}))));
        assert!(h.state().last_widgets.iter().any(|(id, _)| id == "scripts.0"), "the line is listed");

        // A line that fails is listed with why; Up brings back what was typed.
        typed(&mut h, "channel.select {\"channel\": 99}");
        key(&mut h, egui::Key::Enter);
        assert!(h.state().session.scripts().entries().back().unwrap().result.is_err());
        key(&mut h, egui::Key::ArrowUp);
        key(&mut h, egui::Key::Enter);
        assert_eq!(h.state().session.scripts().history().len(), 2, "the same line twice is kept once");
        assert_eq!(h.state().session.scripts().entries().len(), 3);

        // Picking a line shows its whole answer; Save as script keeps what ran.
        assert_eq!(kept(&h).text, "", "a line run leaves the prompt empty");
        click(&mut h, "scripts.2");
        assert_eq!(kept(&h).picked, Some(2));
        click(&mut h, "scripts.save");
        typed(&mut h, "Tempo");
        click(&mut h, "prompt.ok");
        assert_eq!(loopcraft_engine::scripts::names(), ["Tempo"]);
        assert!(h.state().status.is_empty(), "{}", h.state().status);
    }

    #[test]
    fn completion_and_the_line_under_the_prompt() {
        let mut text = "script.ch".to_string();
        complete(&mut text);
        assert_eq!(text, "script.check ");
        let mut text = "script.".to_string();
        complete(&mut text);
        assert_eq!(text, "script.", "more than one: no longer shared");
        let mut text = "view.script".to_string();
        complete(&mut text);
        assert_eq!(text, "view.scriptOutput ");
        assert!(offer("script.run {").starts_with("Run script: text | path | name"));
        assert!(offer("transport.te").starts_with("Tab: transport.tempo"));
        assert_eq!(offer("zzz"), "No command begins with 'zzz'");
        assert!(offer("").starts_with("Type a command"));
    }

    /// A script bound in the preferences runs from its keys pressed on the control channel, as one
    /// undo step, and the next start of the app still has it bound.
    #[test]
    fn a_script_runs_by_its_shortcut_and_keeps_it_across_a_restart() {
        use crate::rig::{Rig, sandbox};
        let dir = sandbox("script-keys");
        let press = |rig: &mut Rig| rig.send("ui.key", json!({"key": "D", "ctrl": true, "shift": true}));
        let mut rig = Rig::with(Session::default(), 1.0 / 60.0);
        let tempo = rig.app().session.project.tempo;
        rig.run("script.save", json!({"name": "Double time", "text": "transport.tempo {\"bpm\": 174}\ntransport.tempo {\"bpm\": 175}"}));
        rig.run("options.shortcut", json!({"script": "Double time", "shortcut": "Ctrl+Shift+D"}));
        press(&mut rig);
        assert_eq!(rig.app().session.project.tempo, 175.0, "{}", rig.app().status);
        // The same run as Tools ▸ Scripts: all of it is one undo step.
        rig.run("edit.undo", json!({}));
        assert_eq!(rig.app().session.project.tempo, tempo);
        // A script that is gone says why where scripts say it, and changes nothing.
        std::fs::remove_file(loopcraft_engine::scripts::folder().unwrap().join("Double time.loopscript")).unwrap();
        press(&mut rig);
        assert!(rig.app().session.view.tools.script_output && rig.app().session.project.tempo == tempo);
        drop(rig);

        // The next start reads the binding from disk; the script is back by then.
        Session::default().execute("script.save", &json!({"name": "Double time", "text": "transport.tempo {\"bpm\": 99}"})).unwrap();
        loopcraft_engine::prefs::reload();
        let mut rig = Rig::with(Session::default(), 1.0 / 60.0);
        assert_eq!(loopcraft_engine::prefs::script_shortcuts().get("Double time").map(String::as_str), Some("Ctrl+Shift+D"));
        press(&mut rig);
        assert_eq!(rig.app().session.project.tempo, 99.0);

        // A combination a command has cannot be given to a script behind the editor's back: the
        // command keeps it, before and after the next start.
        let out = rig.run("options.set", json!({"script_shortcuts": {"Double time": "Ctrl+M"}}));
        assert_eq!(out["script_shortcuts"], json!({}));
        drop(rig);
        loopcraft_engine::prefs::reload();
        let mut rig = Rig::with(Session::default(), 1.0 / 60.0);
        rig.send("ui.key", json!({"key": "M", "ctrl": true}));
        assert!(rig.app().session.metronome && rig.app().session.project.tempo != 99.0, "Ctrl+M is the metronome's");
        drop(rig);
        // Nor under another name of the same key, written into the file by hand.
        std::fs::write(dir.join("prefs.json"), br#"{"version": 3, "script_shortcuts": {"Double time": "Ctrl+KeyM"}}"#).unwrap();
        loopcraft_engine::prefs::reload();
        let mut rig = Rig::with(Session::default(), 1.0 / 60.0);
        assert!(loopcraft_engine::prefs::script_shortcuts().is_empty());
        rig.send("ui.key", json!({"key": "M", "ctrl": true}));
        assert!(rig.app().session.metronome && rig.app().session.project.tempo != 99.0, "Ctrl+M is still the metronome's");
        drop(rig);
        // A command's key kept under another name by an earlier version still runs it, and is
        // kept in its one spelling from then on.
        std::fs::write(dir.join("prefs.json"), br#"{"version": 3, "shortcuts": {"options.metronome": "Ctrl+Shift+KeyQ"}}"#).unwrap();
        loopcraft_engine::prefs::reload();
        let mut rig = Rig::with(Session::default(), 1.0 / 60.0);
        assert_eq!(loopcraft_engine::prefs::shortcut_of("options.metronome"), "Ctrl+Shift+Q");
        rig.send("ui.key", json!({"key": "Q", "ctrl": true, "shift": true}));
        assert!(rig.app().session.metronome, "{}", rig.app().status);
        rig.run("options.set", json!({"ui_scale": 1.0}));
        let saved: Value = serde_json::from_slice(&std::fs::read(dir.join("prefs.json")).unwrap()).unwrap();
        assert_eq!(saved["shortcuts"], json!({"options.metronome": "Ctrl+Shift+Q"}));
        drop(rig);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each script's row in the Keyboard tab has controls of its own, whatever its name, told to
    /// assistive technology (and agents) by the script they bind.
    #[test]
    fn script_rows_of_the_keyboard_tab_are_told_and_pressed_apart() {
        use crate::rig::{Rig, sandbox};
        let dir = sandbox("script-rows");
        let mut rig = Rig::with(Session::default(), 1.0 / 60.0);
        // A name may hold a dot: `Faster.reset` must not be taken for the reset button of `Faster`.
        for name in ["Faster", "Faster.reset"] {
            rig.run("script.save", json!({"name": name, "text": "transport.stop"}));
        }
        rig.run("options.shortcut", json!({"script": "Faster", "shortcut": "Ctrl+Shift+Y"}));
        rig.run("options.keyboard", json!({}));
        rig.click("settings.keyboard.search");
        rig.text("Faster");
        let shown = |rig: &mut Rig| -> Vec<(String, Value)> {
            let widgets = rig.send("ui.widgets", json!({"prefix": "settings.keyboard.scripts."}));
            widgets.as_array().unwrap().iter().map(|w| (w["id"].as_str().unwrap().to_string(), w["value"].clone())).collect()
        };
        let key = |name: &str| format!("settings.keyboard.scripts.key.{name}");
        let reset = |name: &str| format!("settings.keyboard.scripts.reset.{name}");
        let listed = shown(&mut rig);
        assert!(listed.contains(&(key("Faster"), json!("Ctrl+Shift+Y"))) && listed.contains(&(key("Faster.reset"), json!("None"))), "{listed:?}");
        assert!(listed.iter().any(|(id, _)| *id == reset("Faster")) && !listed.iter().any(|(id, _)| *id == reset("Faster.reset")), "{listed:?}");

        // The cell of `Faster.reset` waits for keys; the reset of `Faster` clears `Faster` alone.
        rig.click(&key("Faster.reset"));
        assert!(shown(&mut rig).contains(&(key("Faster.reset"), json!("Press the keys…"))));
        rig.key("Escape");
        rig.click(&reset("Faster"));
        assert_eq!(loopcraft_engine::prefs::script_shortcuts(), Default::default());
        assert!(!shown(&mut rig).iter().any(|(id, _)| id.starts_with(&reset(""))));
        drop(rig);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A macro recorded from clicks in the window replays on a new project to the same project.
    #[test]
    fn a_macro_recorded_from_the_ui_replays_to_the_same_project() {
        let mut h = harness();
        run(&mut h, "script.record", json!({}));
        for step in ["rack.0.step0", "rack.0.step8", "rack.1.step4"] {
            click(&mut h, step);
        }
        run(&mut h, "view.mixer", json!({"open": true}));
        let fader = h.state().last_widgets.iter().find(|(id, _)| id == "mixer.2.volume").unwrap().1;
        h.event(egui::Event::PointerMoved(fader.center()));
        h.event(egui::Event::PointerButton { pos: fader.center(), button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
        for dy in 1..=6 {
            h.event(egui::Event::PointerMoved(fader.center() - vec2(0.0, 4.0 * dy as f32)));
            h.run_steps(1);
        }
        h.event(egui::Event::PointerButton {
            pos: fader.center() - vec2(0.0, 24.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(3);
        let stopped = run(&mut h, "script.stop", json!({}));
        let text = stopped["text"].as_str().unwrap();
        assert_eq!(text.lines().filter(|line| line.starts_with("mixer.set")).count(), 1, "the drag is one line:\n{text}");
        assert!(h.state().session.view.tools.script_output, "the macro shows in the window");

        let mut fresh = Session::default();
        fresh.execute("script.run", &json!({"text": text})).unwrap();
        let (made, replayed) = (&*h.state().session.project, &*fresh.project);
        assert_eq!(replayed.mixer[2].volume, made.mixer[2].volume);
        assert_eq!(replayed, made);
    }
}
