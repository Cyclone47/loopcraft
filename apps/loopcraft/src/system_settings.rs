//! The operating system's own accessibility settings: high contrast, text scale and reduced
//! motion, which interface scale, high contrast and reduce motion follow unless the user set them
//! in Settings.
//!
//! - Windows: the contrast theme, Accessibility ▸ Text size and Visual effects ▸ Animation
//!   effects, as the system's view settings report them.
//! - macOS: Accessibility ▸ Display ▸ Increase contrast and Reduce motion (`defaults`). macOS has
//!   no text size for every app, so the interface scale stays as it comes there.
//! - Linux and the BSDs: what the desktop tells the Settings portal (contrast, reduced motion),
//!   else the active desktop's own: KDE's animation speed; Cinnamon's high-contrast theme, text
//!   scaling factor and desktop effects; GNOME's (and the desktops built on it) high-contrast
//!   switch, text scaling factor and animations. In the Flatpak those desktop tools run on the
//!   host (`flatpak-spawn --host`), where the desktop's settings are. Where the window is on
//!   X11 under GNOME or Cinnamon, the window's own scale already carries the text size.
//!
//! The settings are read on a thread of its own, as the window opens and every few seconds
//! after; a change is handed over a channel and wakes the window, so the interface thread never
//! waits on the system (or on a tool of it that hangs).

use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use loopcraft_ui_egui::{SystemSettingsHost, SystemSight};

/// How often the settings are read again.
const EVERY: Duration = Duration::from_secs(3);

pub struct SystemSettings {
    /// What the settings said, each time they changed; none where the thread could not be started.
    changes: Option<Receiver<SystemSight>>,
    /// The first reading has been handed over.
    answered: bool,
}

impl SystemSettings {
    /// `display` is the window system the app's window is on, as the window reports it.
    pub fn new(ctx: egui::Context, display: Option<raw_window_handle::RawDisplayHandle>) -> Self {
        let x11 = on_x11(display);
        let (tx, rx) = mpsc::channel();
        let watching = std::thread::Builder::new().name("system settings".into()).spawn(move || {
            let mut last = None;
            loop {
                let now = read(x11);
                if last != Some(now) {
                    // The app is gone: so is the reason to look.
                    if tx.send(now).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                    last = Some(now);
                }
                std::thread::sleep(EVERY);
            }
        });
        SystemSettings { changes: watching.is_ok().then_some(rx), answered: false }
    }
}

impl SystemSettingsHost for SystemSettings {
    fn poll(&mut self) -> Option<SystemSight> {
        // Only the latest matters.
        let latest = self.changes.as_ref().and_then(|changes| changes.try_iter().last());
        self.answered |= latest.is_some();
        latest
    }

    fn waiting(&self) -> bool {
        // The thread always hands over its first reading, whatever it found; without one there
        // is nothing to wait for.
        self.changes.is_some() && !self.answered
    }
}

/// The window is on X11 (through Xlib or XCB), as its display handle says: not where the
/// environment suggests it might be.
fn on_x11(display: Option<raw_window_handle::RawDisplayHandle>) -> bool {
    matches!(display, Some(raw_window_handle::RawDisplayHandle::Xlib(_) | raw_window_handle::RawDisplayHandle::Xcb(_)))
}

#[cfg(windows)]
fn read(_x11: bool) -> SystemSight {
    use windows::UI::ViewManagement::{AccessibilitySettings, UISettings};
    let view = UISettings::new().ok();
    SystemSight {
        high_contrast: AccessibilitySettings::new().and_then(|settings| settings.HighContrast()).ok(),
        text_scale: view.as_ref().and_then(|view| view.TextScaleFactor().ok()),
        reduce_motion: view.as_ref().and_then(|view| view.AnimationsEnabled().ok()).map(|on| !on),
        text_scale_in_window: false,
    }
}

#[cfg(target_os = "macos")]
fn read(_x11: bool) -> SystemSight {
    let universal = |key: &str| said(&["defaults", "read", "com.apple.universalaccess", key]).as_deref().and_then(boolean);
    SystemSight { high_contrast: universal("increaseContrast"), text_scale: None, reduce_motion: universal("reduceMotion"), text_scale_in_window: false }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn read(x11: bool) -> SystemSight {
    // A Flatpak names itself in this file; it may run the desktop's own tools on the host.
    let sandboxed = std::path::Path::new("/.flatpak-info").exists();
    let current = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    in_window(desktop(&current, sandboxed, said), &current, x11, |name| std::env::var(name).ok())
}

#[cfg(not(any(windows, unix)))]
fn read(_x11: bool) -> SystemSight {
    SystemSight::default()
}

/// The settings of a Linux or BSD desktop called `current` (as `XDG_CURRENT_DESKTOP` names it),
/// asking its tools through `run`: the Settings portal first (desktop-neutral; it says only what
/// it has a preference for), then the desktop's own. GNOME's schemas are asked only on GNOME and
/// the desktops built on it, where they are the desktop's settings.
///
/// `sandboxed` is the Flatpak: there the desktop's own tools (gsettings, kreadconfig) would read
/// the sandbox's defaults, so they are run on the host (`flatpak-spawn --host`, which the
/// package may already talk to); the portal is asked from inside, as it is meant to be.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn desktop(current: &str, sandboxed: bool, run: impl Fn(&[&str]) -> Option<String>) -> SystemSight {
    let host = |command: &[&str]| if sandboxed { run(&[&["flatpak-spawn", "--host"][..], command].concat()) } else { run(command) };
    let read = |namespace: &str, key: &str| {
        let args = ["gdbus", "call", "--session", "--timeout", "2", "--dest", "org.freedesktop.portal.Desktop"];
        let call = ["--object-path", "/org/freedesktop/portal/desktop", "--method", "org.freedesktop.portal.Settings.ReadOne", namespace, key];
        run(&[&args[..], &call[..]].concat())
    };
    // 1 is "more contrast" or "reduced motion"; 0 is no preference, which says nothing.
    let portal = |key: &str| read("org.freedesktop.appearance", key).as_deref().and_then(portal_uint).filter(|value| *value == 1).map(|_| true);
    let names: Vec<String> = current.split(':').map(str::to_ascii_lowercase).collect();
    let is = |any: &[&str]| names.iter().any(|name| any.contains(&name.as_str()));
    let gnome = is(&["gnome", "unity", "budgie", "pantheon", "ubuntu"]);
    // Linux Mint names its session X-Cinnamon; Cinnamon keeps its own schemas.
    let cinnamon = is(&["cinnamon", "x-cinnamon"]);
    let gsettings = |schema: &str, key: &str| if gnome { host(&["gsettings", "get", schema, key]) } else { None };
    let cinnamon_settings = |schema: &str, key: &str| if cinnamon { host(&["gsettings", "get", schema, key]) } else { None };
    // Cinnamon's high contrast is its high-contrast theme (gsettings prints the name quoted).
    let cinnamon_contrast = || cinnamon_settings("org.cinnamon.desktop.interface", "gtk-theme").map(|theme| theme.contains("HighContrast"));
    // KDE switches animations off by making them take no time.
    let kde_motion = || {
        if !is(&["kde"]) {
            return None;
        }
        let key = ["--file", "kdeglobals", "--group", "KDE", "--key", "AnimationDurationFactor"];
        let factor = host(&[&["kreadconfig6"][..], &key[..]].concat()).or_else(|| host(&[&["kreadconfig5"][..], &key[..]].concat()))?;
        // Unset (printed as nothing) is the default speed.
        Some(factor.trim().parse::<f64>().is_ok_and(|factor| factor == 0.0))
    };
    // A setting of the desktop's own schemas, as its portal passes it on (GNOME's does; Cinnamon's
    // XApp backend passes on none, so there the desktop's own tool on the host answers).
    let portal_scale = |namespace: &str| read(namespace, "text-scaling-factor").as_deref().and_then(portal_number);
    let text_scale = if cinnamon {
        portal_scale("org.cinnamon.desktop.interface")
            .or_else(|| cinnamon_settings("org.cinnamon.desktop.interface", "text-scaling-factor").as_deref().and_then(number))
            .or_else(|| portal_scale("org.gnome.desktop.interface"))
    } else if gnome {
        portal_scale("org.gnome.desktop.interface").or_else(|| gsettings("org.gnome.desktop.interface", "text-scaling-factor").as_deref().and_then(number))
    } else {
        None
    };
    // GNOME's portal before the standard key (GNOME 46) passes on its animations switch.
    let gnome_portal_motion =
        || if gnome { read("org.gnome.desktop.interface", "enable-animations").as_deref().and_then(portal_boolean).map(|on| !on) } else { None };
    SystemSight {
        high_contrast: portal("contrast")
            .or_else(cinnamon_contrast)
            .or_else(|| gsettings("org.gnome.desktop.a11y.interface", "high-contrast").as_deref().and_then(boolean)),
        text_scale,
        reduce_motion: portal("reduced-motion")
            .or_else(gnome_portal_motion)
            .or_else(kde_motion)
            // Cinnamon: desktop effects and window animations off.
            .or_else(|| cinnamon_settings("org.cinnamon", "desktop-effects").as_deref().and_then(boolean).map(|on| !on))
            .or_else(|| gsettings("org.gnome.desktop.interface", "enable-animations").as_deref().and_then(boolean).map(|on| !on)),
        text_scale_in_window: false,
    }
}

/// Marks the text size as already in the window's own scale where the window system puts it
/// there: on X11 (`x11`, the window's own display), GNOME's and Cinnamon's settings daemons turn
/// the text size into the Xft DPI, which the window toolkit reads as the window's scale (unless
/// `WINIT_X11_SCALE_FACTOR` sets it outright). Wayland and the other desktops keep the two apart.
/// `var` reads the environment.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn in_window(mut sight: SystemSight, current: &str, x11: bool, var: impl Fn(&str) -> Option<String>) -> SystemSight {
    let xsettings = ["gnome", "unity", "budgie", "pantheon", "ubuntu", "cinnamon", "x-cinnamon"];
    let daemon = current.split(':').any(|name| xsettings.contains(&name.to_ascii_lowercase().as_str()));
    let told = var("WINIT_X11_SCALE_FACTOR").is_some_and(|value| !value.is_empty());
    sight.text_scale_in_window = x11 && daemon && !told;
    sight
}

/// What `command` prints, where it runs and succeeds.
#[cfg(unix)]
fn said(command: &[&str]) -> Option<String> {
    let (program, args) = command.split_first()?;
    let out = std::process::Command::new(program).args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A switch as the system's tools print it.
#[cfg(any(test, unix))]
fn boolean(said: &str) -> Option<bool> {
    match said.trim() {
        "1" | "true" => Some(true),
        "0" | "false" => Some(false),
        _ => None,
    }
}

/// A scale as the system's tools print it (gsettings writes a double plainly or as `double 1.25`).
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn number(said: &str) -> Option<f64> {
    let said = said.trim();
    said.strip_prefix("double ").unwrap_or(said).trim().parse::<f64>().ok().filter(|scale| scale.is_finite() && *scale > 0.0)
}

/// The scale in a portal's answer as gdbus prints it: `(<1.25>,)`, `(<<1.25>>,)` or with its type
/// (`<double 1.25>`).
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn portal_number(said: &str) -> Option<f64> {
    number(portal_value(said)?)
}

/// A switch in a portal's answer as gdbus prints it: `(<<false>>,)`.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn portal_boolean(said: &str) -> Option<bool> {
    boolean(portal_value(said)?)
}

/// What is inside the innermost `<…>` of a portal's answer.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn portal_value(said: &str) -> Option<&str> {
    let inner = &said[said.rfind('<')? + 1..];
    Some(&inner[..inner.find('>')?])
}

/// The number in a portal's answer as gdbus prints it: `(<uint32 1>,)`, or `(<<uint32 1>>,)`.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn portal_uint(said: &str) -> Option<u32> {
    let after = &said[said.find("uint32 ")? + "uint32 ".len()..];
    after.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_system_tools_print_is_read_and_anything_else_is_none() {
        assert_eq!(["1\n", "true\n", "0", " false ", "", "yes", "2"].map(boolean), [Some(true), Some(true), Some(false), Some(false), None, None, None]);
        assert_eq!(["1.25\n", "double 1.5", "1", "", "NaN", "-1", "0", "big"].map(number), [Some(1.25), Some(1.5), Some(1.0), None, None, None, None, None]);
        assert_eq!(["(<uint32 1>,)\n", "(<<uint32 0>>,)", "()", "Error: no such key"].map(portal_uint), [Some(1), Some(0), None, None]);
        assert_eq!(["(<1.25>,)\n", "(<<1.5>>,)", "(<double 2.0>,)", "()", "(<0.0>,)"].map(portal_number), [Some(1.25), Some(1.5), Some(2.0), None, None]);
    }

    /// A desktop whose tools answer from `known` (a command's words joined by spaces); anything
    /// else is a tool that is not there. Every call is noted.
    fn answers(known: &[(&str, &str)], asked: &std::cell::RefCell<Vec<String>>) -> impl Fn(&[&str]) -> Option<String> {
        let known: Vec<(String, String)> = known.iter().map(|(command, out)| (command.to_string(), out.to_string())).collect();
        move |command: &[&str]| {
            let command = command.join(" ");
            asked.borrow_mut().push(command.clone());
            known.iter().find(|(asked, _)| command.ends_with(asked.as_str()) || *asked == command).map(|(_, out)| out.clone())
        }
    }

    #[test]
    fn a_desktop_without_gnome_is_read_from_the_portal_and_its_own_settings() {
        let asked = std::cell::RefCell::new(Vec::new());
        // Plasma: the portal says more contrast; animations are off in KDE's own settings.
        let plasma =
            [("org.freedesktop.appearance contrast", "(<uint32 1>,)"), ("kreadconfig6 --file kdeglobals --group KDE --key AnimationDurationFactor", "0\n")];
        let sight = desktop("KDE", false, answers(&plasma, &asked));
        assert_eq!(sight, SystemSight { high_contrast: Some(true), text_scale: None, reduce_motion: Some(true), text_scale_in_window: false });
        assert!(asked.borrow().iter().all(|command| !command.starts_with("gsettings")), "GNOME is not asked off GNOME: {:?}", asked.borrow());
        // Animations at their speed, and a portal with no preference, say off and nothing.
        let normal =
            [("org.freedesktop.appearance contrast", "(<uint32 0>,)"), ("kreadconfig6 --file kdeglobals --group KDE --key AnimationDurationFactor", "1\n")];
        assert_eq!(
            desktop("KDE", false, answers(&normal, &asked)),
            SystemSight { high_contrast: None, text_scale: None, reduce_motion: Some(false), text_scale_in_window: false }
        );
        // Nothing installed at all: nothing known.
        assert_eq!(desktop("XFCE", false, answers(&[], &asked)), SystemSight::default());
    }

    #[test]
    fn cinnamon_is_read_from_its_own_schemas_under_either_session_name() {
        let asked = std::cell::RefCell::new(Vec::new());
        // Linux Mint: no GNOME schemas, no portal preference; a larger text size, the high-contrast
        // theme and the desktop effects off.
        let mint = [
            ("gsettings get org.cinnamon.desktop.interface text-scaling-factor", "1.3\n"),
            ("gsettings get org.cinnamon.desktop.interface gtk-theme", "'HighContrast'\n"),
            ("gsettings get org.cinnamon desktop-effects", "false\n"),
        ];
        for session in ["X-Cinnamon", "Cinnamon"] {
            asked.borrow_mut().clear();
            assert_eq!(
                desktop(session, false, answers(&mint, &asked)),
                SystemSight { high_contrast: Some(true), text_scale: Some(1.3), reduce_motion: Some(true), text_scale_in_window: false },
                "{session}"
            );
            assert!(asked.borrow().iter().all(|command| !command.starts_with("gsettings get org.gnome")), "{session}: {:?}", asked.borrow());
        }
        // The everyday theme, effects on.
        let plain = [("gsettings get org.cinnamon.desktop.interface gtk-theme", "'Mint-Y'\n"), ("gsettings get org.cinnamon desktop-effects", "true\n")];
        assert_eq!(
            desktop("X-Cinnamon", false, answers(&plain, &asked)),
            SystemSight { high_contrast: Some(false), text_scale: None, reduce_motion: Some(false), text_scale_in_window: false }
        );
    }

    #[test]
    fn in_a_sandbox_the_text_size_is_the_one_the_portal_passes_on() {
        let asked = std::cell::RefCell::new(Vec::new());
        // The Flatpak: gsettings answers the sandbox's own default; the portal, the desktop's.
        let gnome = [
            ("ReadOne org.gnome.desktop.interface text-scaling-factor", "(<<1.5>>,)\n"),
            ("gsettings get org.gnome.desktop.interface text-scaling-factor", "1.0\n"),
        ];
        assert_eq!(desktop("GNOME", false, answers(&gnome, &asked)).text_scale, Some(1.5));
        let mint = [
            ("ReadOne org.cinnamon.desktop.interface text-scaling-factor", "(<1.2>,)\n"),
            ("gsettings get org.cinnamon.desktop.interface text-scaling-factor", "1.0\n"),
        ];
        assert_eq!(desktop("X-Cinnamon", false, answers(&mint, &asked)).text_scale, Some(1.2));
        // A Cinnamon portal that passes on only GNOME's namespace.
        let mint = [("ReadOne org.gnome.desktop.interface text-scaling-factor", "(<1.4>,)\n")];
        assert_eq!(desktop("X-Cinnamon", false, answers(&mint, &asked)).text_scale, Some(1.4));
        // Off GNOME and Cinnamon the portal is not asked for a text size.
        asked.borrow_mut().clear();
        assert_eq!(desktop("KDE", false, answers(&gnome, &asked)).text_scale, None);
        assert!(asked.borrow().iter().all(|command| !command.contains("text-scaling-factor")), "{:?}", asked.borrow());
    }

    #[test]
    fn in_the_flatpak_the_desktops_own_settings_are_read_on_the_host() {
        let asked = std::cell::RefCell::new(Vec::new());
        // Linux Mint: the XApp portal passes on neither text size (asking is an error, so no
        // answer); gsettings in the sandbox has its defaults, on the host the desktop's.
        let mint = [
            ("flatpak-spawn --host gsettings get org.cinnamon.desktop.interface text-scaling-factor", "1.3\n"),
            ("flatpak-spawn --host gsettings get org.cinnamon desktop-effects", "false\n"),
            ("gsettings get org.cinnamon.desktop.interface text-scaling-factor", "1.0\n"),
            ("gsettings get org.cinnamon desktop-effects", "true\n"),
        ];
        let sight = desktop("X-Cinnamon", true, answers(&mint, &asked));
        assert_eq!((sight.text_scale, sight.reduce_motion), (Some(1.3), Some(true)));
        assert!(
            asked.borrow().iter().filter(|command| command.contains("gsettings")).all(|command| command.starts_with("flatpak-spawn --host gsettings")),
            "{:?}",
            asked.borrow()
        );
        // Outside the sandbox the same tools run as they are.
        asked.borrow_mut().clear();
        assert_eq!(desktop("X-Cinnamon", false, answers(&mint, &asked)).text_scale, Some(1.0));
        assert!(asked.borrow().iter().all(|command| !command.starts_with("flatpak-spawn")), "{:?}", asked.borrow());
        // KDE's own settings too.
        let plasma = [("flatpak-spawn --host kreadconfig6 --file kdeglobals --group KDE --key AnimationDurationFactor", "0\n")];
        assert_eq!(desktop("KDE", true, answers(&plasma, &asked)).reduce_motion, Some(true));
    }

    #[test]
    fn gnome_46_tells_its_animations_through_the_portal() {
        let asked = std::cell::RefCell::new(Vec::new());
        // No standard reduced-motion key yet; animations off on the host, on in the sandbox.
        let gnome = [
            ("ReadOne org.gnome.desktop.interface enable-animations", "(<<false>>,)\n"),
            ("gsettings get org.gnome.desktop.interface enable-animations", "true\n"),
        ];
        assert_eq!(desktop("GNOME", true, answers(&gnome, &asked)).reduce_motion, Some(true));
        let on = [("ReadOne org.gnome.desktop.interface enable-animations", "(<true>,)\n")];
        assert_eq!(desktop("GNOME", true, answers(&on, &asked)).reduce_motion, Some(false));
    }

    #[test]
    fn gnome_is_read_from_its_schemas_where_the_portal_has_no_preference() {
        let asked = std::cell::RefCell::new(Vec::new());
        let gnome = [
            ("gsettings get org.gnome.desktop.a11y.interface high-contrast", "true\n"),
            ("gsettings get org.gnome.desktop.interface text-scaling-factor", "1.25\n"),
            ("gsettings get org.gnome.desktop.interface enable-animations", "false\n"),
        ];
        let sight = desktop("ubuntu:GNOME", false, answers(&gnome, &asked));
        assert_eq!(sight, SystemSight { high_contrast: Some(true), text_scale: Some(1.25), reduce_motion: Some(true), text_scale_in_window: false });
        // The portal's preference comes first.
        let portal =
            [("org.freedesktop.appearance reduced-motion", "(<uint32 1>,)"), ("gsettings get org.gnome.desktop.interface enable-animations", "true\n")];
        assert_eq!(desktop("GNOME", false, answers(&portal, &asked)).reduce_motion, Some(true));
    }

    #[test]
    fn on_x11_gnome_and_cinnamon_already_scale_the_window_by_the_text_size() {
        use raw_window_handle::{RawDisplayHandle, WaylandDisplayHandle, WindowsDisplayHandle, XcbDisplayHandle, XlibDisplayHandle};
        let read = SystemSight { text_scale: Some(1.25), ..SystemSight::default() };
        // The window's display, as the window reports it; whatever the environment says.
        let xlib = Some(RawDisplayHandle::Xlib(XlibDisplayHandle::new(None, 0)));
        let xcb = Some(RawDisplayHandle::Xcb(XcbDisplayHandle::new(None, 0)));
        let wayland = Some(RawDisplayHandle::Wayland(WaylandDisplayHandle::new(std::ptr::NonNull::dangling())));
        assert!(on_x11(xlib) && on_x11(xcb));
        assert!(!on_x11(wayland) && !on_x11(Some(RawDisplayHandle::Windows(WindowsDisplayHandle::new()))) && !on_x11(None));

        let nothing = |_: &str| None;
        let carried = |current, display| in_window(read, current, on_x11(display), nothing).text_scale_in_window;
        for current in ["X-Cinnamon", "Cinnamon", "ubuntu:GNOME", "GNOME"] {
            assert!(carried(current, xlib), "{current}");
            assert!(!carried(current, wayland), "{current} on Wayland");
        }
        // The desktops whose text size is no DPI.
        assert!(!carried("KDE", xlib) && !carried("XFCE", xlib));
        // Told the window's scale outright, the toolkit leaves the DPI alone.
        let told = |name: &str| (name == "WINIT_X11_SCALE_FACTOR").then(|| "1".to_string());
        assert!(!in_window(read, "GNOME", true, told).text_scale_in_window);
        // The rest of what was read is as it was.
        assert_eq!(in_window(read, "GNOME", true, nothing), SystemSight { text_scale_in_window: true, ..read });
    }

    #[test]
    fn only_the_latest_change_is_answered_then_nothing() {
        let (tx, rx) = mpsc::channel();
        let mut host = SystemSettings { changes: Some(rx), answered: false };
        assert_eq!(host.poll(), None, "nothing read yet");
        assert!(host.waiting(), "the first reading is on its way");
        let (first, later) =
            (SystemSight { high_contrast: Some(true), ..SystemSight::default() }, SystemSight { text_scale: Some(1.5), ..SystemSight::default() });
        tx.send(first).unwrap();
        tx.send(later).unwrap();
        assert_eq!((host.poll(), host.poll()), (Some(later), None));
        assert!(!host.waiting());
        // A first reading that found nothing is an answer all the same; no reader, nothing to wait for.
        let (tx, rx) = mpsc::channel();
        let mut host = SystemSettings { changes: Some(rx), answered: false };
        tx.send(SystemSight::default()).unwrap();
        assert_eq!(host.poll(), Some(SystemSight::default()));
        assert!(!host.waiting());
        assert!(!SystemSettings { changes: None, answered: false }.waiting());
    }

    #[test]
    fn reading_the_system_never_fails() {
        let sight = read(false);
        assert!(sight.text_scale.is_none_or(|scale| scale.is_finite() && scale > 0.0));
    }
}
