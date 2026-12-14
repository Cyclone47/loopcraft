//! Installed plugins in a project: adding one as a channel's instrument or as a mixer effect,
//! naming the plugins the host found, and keeping each loaded copy's state with the project when
//! it is saved. Loading them, and showing their own editors, is the host's
//! ([`loopcraft_audio::hosted`], the desktop app).

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use loopcraft_project::{Channel, EffectSlot, Format, Hosted, MAX_EFFECTS, Plugin};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::commands::{Command, cmd, index, insert_mut, missing};
use crate::{Error, Result, Session};

pub const COMMANDS: &[Command] = &[
    cmd(
        "plugin.addInstalled",
        "Add installed plugin",
        "",
        "",
        "plugin ({format, path, id} of one `plugin.installed` lists, or its place there), insert? (an effect goes on this mixer track; the selected one when omitted), at? (an instrument's rack row; the end when omitted) | replace? (the channel whose instrument it takes the place of)",
        add_installed,
    ),
    cmd("plugin.installed", "Installed plugins", "", "", "", installed),
    cmd("plugin.rescan", "Look for installed plugins", "", "", "", rescan),
    cmd(
        "plugin.folders",
        "Plugin folders",
        "",
        "",
        "add? (a folder to look through for installed plugins, besides the standard ones), remove? (one of them)",
        folders,
    ),
];

/// An installed plugin as the host found it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub format: Format,
    pub path: String,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub vendor: String,
    /// An instrument (it plays notes); else an effect.
    pub instrument: bool,
}

impl Found {
    /// What the preferences name it by: its format, file and id.
    pub fn key(&self) -> String {
        format!("{}:{}:{}", self.format.label().to_lowercase(), self.path, self.id)
    }
}

/// How the last look for installed plugins went: under way, and the files it left out, and why.
#[derive(Clone, Debug, Default)]
struct Scan {
    busy: bool,
    looked: bool,
    skipped: Vec<String>,
}

static SCAN: Mutex<Scan> = Mutex::new(Scan { busy: false, looked: false, skipped: Vec::new() });

/// What looks for installed plugins, given the folders of one's own: the host's, which answers
/// later with [`finish_scan`].
type Scanner = Box<dyn Fn(Vec<String>) + Send + Sync>;
static SCANNER: OnceLock<Scanner> = OnceLock::new();

/// Sets what looks for installed plugins, once for the process.
pub fn set_scanner(scanner: Scanner) {
    let _ = SCANNER.set(scanner);
}

/// Looks for installed plugins in the standard folders and `folders`, if this build can.
pub fn start_scan(folders: Vec<String>) -> bool {
    let Some(scanner) = SCANNER.get() else { return false };
    SCAN.lock().unwrap_or_else(PoisonError::into_inner).busy = true;
    scanner(folders);
    true
}

/// The host's answer to a look: what it found, and what it left out and why.
pub fn finish_scan(found: Vec<Found>, skipped: Vec<String>) {
    set_installed(found);
    *SCAN.lock().unwrap_or_else(PoisonError::into_inner) = Scan { busy: false, looked: true, skipped };
}

/// How the last look for installed plugins went, for the interface.
#[derive(Clone, Debug, Default)]
pub struct ScanStatus {
    pub busy: bool,
    pub looked: bool,
    pub skipped: Vec<String>,
}

pub fn scan_status() -> ScanStatus {
    let scan = SCAN.lock().unwrap_or_else(PoisonError::into_inner).clone();
    ScanStatus { busy: scan.busy, looked: scan.looked, skipped: scan.skipped }
}

pub(crate) fn scan_state() -> Value {
    let scan = SCAN.lock().unwrap_or_else(PoisonError::into_inner).clone();
    json!({"busy": scan.busy, "looked": scan.looked, "skipped": scan.skipped, "found": installed_plugins().len()})
}

/// The installed plugins the picker offers: all but the hidden ones, the favourites first, each
/// with its place in [`installed_plugins`] (what `plugin.addInstalled` takes).
pub fn offered() -> Vec<(usize, Found)> {
    let (favorite, hidden) = crate::prefs::with(|p| (p.workspace.favorite_installed.clone(), p.workspace.hidden_installed.clone()));
    let mut list: Vec<(usize, Found)> = installed_plugins().into_iter().enumerate().filter(|(_, f)| !hidden.contains(&f.key())).collect();
    list.sort_by_key(|(_, f)| !favorite.contains(&f.key()));
    list
}

/// Every installed plugin as the plugin manager lists it.
pub(crate) fn described() -> Value {
    let (favorite, hidden) = crate::prefs::with(|p| (p.workspace.favorite_installed.clone(), p.workspace.hidden_installed.clone()));
    let describe = |f: Found| {
        let key = f.key();
        json!({"name": f.name, "vendor": f.vendor, "format": f.format, "path": f.path, "id": f.id, "instrument": f.instrument, "key": key, "favorite": favorite.contains(&key), "hidden": hidden.contains(&key)})
    };
    installed_plugins().into_iter().map(describe).collect()
}

/// Marks the installed plugin at place `n` a favourite or hidden, as `p` says.
pub(crate) fn mark(s: &mut Session, n: &Value, p: &Value) -> Result<Value> {
    let list = installed_plugins();
    let at = n.as_u64().map(|n| n as usize).filter(|n| *n < list.len()).ok_or_else(|| missing("installed plugin", n.as_u64().unwrap_or(0) as usize))?;
    let key = list.get(at).map(Found::key).unwrap_or_default();
    let mut options = s.prefs().workspace;
    for (flag, keys) in [("favorite", &mut options.favorite_installed), ("hidden", &mut options.hidden_installed)] {
        match crate::commands::flag(p, flag) {
            Some(true) => drop(keys.insert(key.clone())),
            Some(false) => drop(keys.remove(&key)),
            None => {}
        }
    }
    crate::bounce::sub(s, "options.set", &json!({"favorite_installed": options.favorite_installed, "hidden_installed": options.hidden_installed}))?;
    Ok(json!({"installed": at, "key": key, "favorite": options.favorite_installed.contains(&key), "hidden": options.hidden_installed.contains(&key)}))
}

fn rescan(s: &mut Session, _: &Value) -> Result<Value> {
    if !start_scan(s.prefs().workspace.plugin_folders) {
        return Err(Error::BadParam("this build of LoopCraft does not look for installed plugins".into()));
    }
    Ok(scan_state())
}

fn folders(s: &mut Session, p: &Value) -> Result<Value> {
    let mut folders = s.prefs().workspace.plugin_folders;
    if let Some(add) = crate::commands::text(p, "add").map(str::trim).filter(|f| !f.is_empty()) {
        if !std::path::Path::new(add).is_dir() {
            return Err(Error::BadParam(format!("{add} is no folder")));
        }
        if !folders.iter().any(|f| f == add) {
            folders.push(add.to_string());
        }
    }
    if let Some(remove) = crate::commands::text(p, "remove") {
        folders.retain(|f| f != remove);
    }
    crate::bounce::sub(s, "options.set", &json!({"plugin_folders": folders}))?;
    Ok(json!({"folders": s.prefs().workspace.plugin_folders}))
}

/// Where the host keeps what it found in each plugin file, so that a file it looked at before is not looked at again.
pub fn cache_path() -> Option<std::path::PathBuf> {
    crate::autosave::data_dir().map(|dir| dir.join("plugins.json"))
}

/// What the host found when it last looked, for every session of the process: the desktop app
/// hands it over ([`set_installed`]); a build without a host finds nothing.
static INSTALLED: Mutex<Vec<Found>> = Mutex::new(Vec::new());

/// Hands over the installed plugins the host found.
pub fn set_installed(found: Vec<Found>) {
    *INSTALLED.lock().unwrap_or_else(PoisonError::into_inner) = found;
}

pub fn installed_plugins() -> Vec<Found> {
    INSTALLED.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

fn installed(_: &mut Session, _: &Value) -> Result<Value> {
    serde_json::to_value(installed_plugins()).map_err(|e| Error::Io(e.to_string()))
}

/// The installed plugin `plugin` names: one the host found, by its place in the list or by its
/// format, path and id.
fn found(p: &Value) -> Result<Found> {
    let list = installed_plugins();
    let named = p.get("plugin").ok_or_else(|| Error::BadParam("'plugin' is required".into()))?;
    match named.as_u64() {
        Some(i) => list.get(i as usize).cloned().ok_or_else(|| missing("installed plugin", i as usize)),
        None => {
            let wanted: Found = serde_json::from_value(
                json!({"instrument": false, "name": "", "format": named.get("format"), "path": named.get("path"), "id": named.get("id")}),
            )
            .map_err(|e| Error::BadParam(format!("'plugin' must name a format, path and id: {e}")))?;
            let same = |f: &&Found| f.format == wanted.format && f.path == wanted.path && f.id == wanted.id;
            list.iter().find(same).cloned().ok_or_else(|| Error::BadParam(format!("no installed plugin {} in {}", wanted.id, wanted.path)))
        }
    }
}

/// Adds the installed plugin `plugin` names: an instrument as a new channel (selected) at the
/// row `at`, or in place of the instrument of the channel `replace`; an effect on the mixer track
/// `insert`.
fn add_installed(s: &mut Session, p: &Value) -> Result<Value> {
    let found = found(p)?;
    // The channel whose instrument it takes the place of; a `replace` that is null is none.
    let replace = p.get("replace").filter(|v| !v.is_null()).map(|_| index(p, "replace", 0)).transpose()?;
    if found.instrument && replace.is_none() {
        crate::commands::room_in_rack(s, 1)?;
    }
    let uid = s.project.fresh_uid();
    let hosted = Hosted { format: found.format, path: found.path, id: found.id, name: found.name.clone(), vendor: found.vendor, state: String::new(), uid };
    let plugin = Plugin::of_hosted(hosted, found.instrument);
    if found.instrument {
        let name = found.name.chars().take(64).collect();
        if let Some(i) = replace {
            let id = crate::commands::replace_instrument(s, i, plugin, name)?;
            return Ok(json!({"channel": i, "id": id, "uid": uid}));
        }
        let i = crate::commands::insert_channel(s, p, Channel { name, plugin, ..Channel::default() })?;
        return Ok(json!({"channel": i, "id": s.project.channels.get(i).map(|c| c.id), "uid": uid}));
    }
    let insert = index(p, "insert", s.insert)?;
    let effects = &mut insert_mut(s, p)?.effects;
    if effects.len() >= MAX_EFFECTS {
        return Err(Error::BadParam(format!("a mixer track holds at most {MAX_EFFECTS} effects")));
    }
    effects.push(EffectSlot { plugin, ..EffectSlot::default() });
    Ok(json!({"insert": insert, "slot": effects.len() - 1, "uid": uid}))
}

/// Writes the state each loaded copy has now into the project, so that what is written to disk
/// is what is heard. No undo step: the plugins' own editors changed it, not a command.
pub(crate) fn store_states(s: &mut Session) {
    if s.project.hosted().next().is_none() {
        return;
    }
    let hosts = s.with_renderer(|r| r.hosts());
    let mut project = (*s.project).clone();
    if hosts.store(&mut project) > 0 {
        s.project = Arc::new(project);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loopcraft_project::PluginKind;

    fn found(id: &str, instrument: bool) -> Found {
        Found { format: Format::Clap, path: "c:/plugins/maker.clap".into(), id: id.into(), name: id.to_uppercase(), vendor: "Maker".into(), instrument }
    }

    /// The same list for every test: they share the process's.
    fn install() {
        set_installed(vec![found("synth", true), found("verb", false)]);
    }

    #[test]
    fn an_installed_instrument_becomes_a_channel_and_an_effect_a_slot_each_with_a_uid_of_its_own() {
        install();
        let mut s = Session::default();
        let added = s.execute("plugin.addInstalled", &json!({"plugin": 0})).unwrap();
        let channel = &s.project.channels[added["channel"].as_u64().unwrap() as usize];
        assert_eq!((channel.plugin.kind, channel.name.as_str(), channel.plugin.name()), (PluginKind::HostedInstrument, "SYNTH", "SYNTH"));
        let named = json!({"plugin": {"format": "clap", "path": "c:/plugins/maker.clap", "id": "verb"}, "insert": 1});
        let slot = s.execute("plugin.addInstalled", &named).unwrap();
        assert_eq!(slot["slot"], 0);
        assert_eq!(s.project.mixer[1].effects[0].plugin.kind, PluginKind::HostedEffect);
        assert_ne!(added["uid"], slot["uid"]);
        assert!(s.execute("plugin.addInstalled", &json!({"plugin": 9})).is_err());
        assert!(s.execute("plugin.addInstalled", &json!({"plugin": {"format": "vst3", "path": "x", "id": "verb"}})).is_err());
        assert_eq!(s.execute("plugin.installed", &json!({})).unwrap().as_array().unwrap().len(), 2);
        // Undo takes it away again, like any other edit.
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.project.mixer[1].effects.is_empty());
    }

    #[test]
    fn favourites_come_first_hidden_plugins_are_not_offered_and_folders_are_kept() {
        install();
        let mut s = Session::default();
        // Synth (0) hidden, Verb (1) a favourite: the picker offers Verb alone, at its place in the list.
        s.execute("options.plugins", &json!({"installed": 0, "hidden": true})).unwrap();
        let marked = s.execute("options.plugins", &json!({"installed": 1, "favorite": true})).unwrap();
        assert_eq!((marked["favorite"].clone(), marked["key"].clone()), (json!(true), json!("clap:c:/plugins/maker.clap:verb")));
        let offered: Vec<(usize, String)> = offered().into_iter().map(|(n, f)| (n, f.id)).collect();
        assert_eq!(offered, vec![(1, "verb".to_string())]);
        let listed = s.execute("options.plugins", &json!({"open": true})).unwrap();
        assert_eq!(listed["installed"][0]["hidden"], json!(true));
        assert!(s.execute("options.plugins", &json!({"installed": 7, "hidden": true})).is_err());
        s.execute("options.plugins", &json!({"installed": 0, "hidden": false})).unwrap();
        s.execute("options.plugins", &json!({"installed": 1, "favorite": false})).unwrap();

        let dir = std::env::temp_dir().join(format!("loopcraft-plugin-folder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let folder = dir.to_string_lossy().into_owned();
        assert_eq!(s.execute("plugin.folders", &json!({"add": folder})).unwrap()["folders"], json!([folder]));
        assert!(s.execute("plugin.folders", &json!({"add": dir.join("nope").to_string_lossy()})).is_err(), "only a folder that is there");
        assert_eq!(s.execute("plugin.folders", &json!({"remove": folder})).unwrap()["folders"], json!([]));
        std::fs::remove_dir_all(&dir).unwrap();
        // This build has nothing that looks for plugins, and says so.
        assert!(s.execute("plugin.rescan", &json!({})).is_err());
    }

    #[test]
    fn a_copied_channel_gets_a_copy_of_its_own() {
        install();
        let mut s = Session::default();
        let added = s.execute("plugin.addInstalled", &json!({"plugin": 0})).unwrap();
        s.execute("channel.clone", &json!({"channel": added["channel"]})).unwrap();
        assert!(s.project.uids_given(), "{:?}", s.project.hosted().map(|h| h.uid).collect::<Vec<_>>());
        assert_eq!(s.project.hosted().count(), 2);
    }

    #[test]
    fn an_installed_instrument_is_inserted_at_a_row_of_the_shown_group_or_replaces_one() {
        use loopcraft_project::{Clip, ClipSource, Target};
        install();
        let mut s = Session::default();
        s.execute("channel.group", &json!({"channel": 2, "group": "Keys"})).unwrap();
        s.execute("channel.filter", &json!({"group": "Keys"})).unwrap();
        let added = s.execute("plugin.addInstalled", &json!({"plugin": 0, "at": 1})).unwrap();
        assert_eq!((added["channel"].clone(), s.channel), (json!(1), 1));
        let ch = &s.project.channels[1];
        assert_eq!((ch.plugin.kind, ch.group.as_str()), (PluginKind::HostedInstrument, "Keys"), "it stays in sight");

        // In place: the channel stays itself, what drove the old instrument's parameters goes.
        let id = s.project.channels[0].id;
        s.execute("automation.add", &json!({"target": {"type": "channel-param", "channel": id, "param": 0}})).unwrap();
        s.execute("automation.add", &json!({"target": {"type": "channel-pan", "channel": id}})).unwrap();
        let count = s.project.channels.len();
        let replaced = s.execute("plugin.addInstalled", &json!({"plugin": 0, "replace": 0})).unwrap();
        assert_eq!((replaced["id"].clone(), s.project.channels.len(), s.project.channels[0].plugin.kind), (json!(id), count, PluginKind::HostedInstrument));
        assert_eq!(s.project.automation.iter().map(|a| a.target.clone()).collect::<Vec<_>>(), [Target::ChannelPan { channel: id }]);

        // Not a channel whose sample plays audio clips in the playlist.
        let audio = s.project.channels[3].id;
        let clip =
            Clip { track: 0, start: 0, len: 96, offset: 0, source: ClipSource::Audio { channel: audio }, muted: false, group: 0, audio: Default::default() };
        s.edit().clips.push(clip);
        let kept = s.project.clone();
        assert!(s.execute("plugin.addInstalled", &json!({"plugin": 0, "replace": 3})).is_err());
        assert!(s.execute("plugin.addInstalled", &json!({"plugin": 0, "replace": 99})).is_err());
        assert!(s.execute("plugin.addInstalled", &json!({"plugin": 0, "replace": -1})).is_err());
        assert_eq!(s.project, kept);
    }

    #[test]
    fn a_null_replace_is_none_and_the_instrument_is_inserted_at_its_row() {
        install();
        let mut s = Session::default();
        s.execute("channel.select", &json!({"channel": 0})).unwrap();
        let (count, selected) = (s.project.channels.len(), s.project.channels[0].clone());
        let added = s.execute("plugin.addInstalled", &json!({"plugin": 0, "at": 1, "replace": null})).unwrap();
        assert_eq!((added["channel"].clone(), s.project.channels.len()), (json!(1), count + 1));
        assert_eq!(s.project.channels[1].plugin.kind, PluginKind::HostedInstrument);
        assert_eq!(s.project.channels[0], selected, "the selected channel keeps its instrument");
    }
}
