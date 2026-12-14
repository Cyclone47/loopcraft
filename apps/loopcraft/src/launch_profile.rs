//! Nightly-v1 bootstrap powered by `craft-nightly`. Selected before logging, updates, fonts or
//! saved state. Stable launches retain their original arguments and directory policy. Direct
//! nightly launches self-isolate into `craft_nightly::canonical_profile_root("loopcraft")`.

use std::ffi::OsString;

pub use craft_nightly::{BuildFlavor, Launch, Profile, ProfileError, StartupOptions};

/// Returns the active process-wide launch profile (defaulting to [`Profile::Stable`] before
/// initialization, such as in unit tests).
#[allow(dead_code)]
pub fn current() -> &'static Profile {
    craft_nightly::current().unwrap_or(&Profile::Stable)
}

/// Parses startup arguments for `flavor`, validates and prepares the isolated profile root when
/// running as [`BuildFlavor::NightlyV1`], and installs the resolved [`Profile`] process-wide.
/// Version queries return without touching the filesystem or installing a profile.
pub fn prepare_launch(flavor: BuildFlavor, args: impl IntoIterator<Item = OsString>) -> Result<Launch, ProfileError> {
    let spec = crate::profile_root::spec();
    craft_nightly::prepare_launch(flavor, &spec, args, &StartupOptions::default())
}

/// Whether a person started this process, so a refused launch may stop to show them why. The app
/// starts itself with `--scan-plugin <file>` to look inside one plugin, and a script asking for
/// `--help` or `--version` reads the console: neither run waits for anybody to close a box.
pub fn is_interactive(args: &[OsString]) -> bool {
    !args.iter().any(|arg| ["--scan-plugin", "--help", "-h", "--version", "-V"].iter().any(|flag| arg == flag))
}

/// What the person who launched the app is told when [`prepare_launch`] refuses to start: the
/// release build has no console, so this goes in a message box rather than only to stderr.
pub fn failure_message(error: &ProfileError) -> String {
    let advice = match error {
        ProfileError::PortableModeUnsupported { marker, path } => {
            let folder = path.parent().unwrap_or(path);
            format!(
                "Nightly builds keep their settings in a profile of their own and cannot run in portable mode. Delete {marker} from {} and start LoopCraft Nightly again.",
                folder.display()
            )
        }
        _ => "LoopCraft could not prepare its profile and has not started.".to_owned(),
    };
    format!("{advice}\n\nDetails: {error}")
}

#[cfg(test)]
pub fn parse_startup(flavor: BuildFlavor, args: impl IntoIterator<Item = OsString>) -> Result<Launch, ProfileError> {
    let spec = crate::profile_root::spec();
    craft_nightly::parse_startup(flavor, &spec, args, &StartupOptions::default())
}

#[cfg(test)]
mod tests {
    use super::{BuildFlavor, Profile, ProfileError, current, failure_message, is_interactive, parse_startup};
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    fn absolute() -> &'static str {
        if cfg!(windows) { r"C:\NightlyData\profiles\loopcraft" } else { "/nightly-data/profiles/loopcraft" }
    }

    #[test]
    fn stable_arguments_and_directory_policy_are_unchanged() {
        assert_eq!(current(), &Profile::Stable);
        for argv in [args(&[]), args(&["a.loopproj"]), args(&["--", "--launch-profile", "file.loopproj"])] {
            let launch = parse_startup(BuildFlavor::Stable, argv.clone()).unwrap();
            assert_eq!(launch.profile, Profile::Stable);
            assert_eq!(launch.passthrough_args, argv);
            assert!(!launch.has_launcher_separator());
        }
    }

    #[test]
    fn direct_nightly_launch_self_isolates_and_preserves_user_arguments() {
        let expected = craft_nightly::canonical_profile_root(crate::profile_root::APP_ID).unwrap();
        let launch = parse_startup(BuildFlavor::NightlyV1, args(&["beat.loopproj"])).unwrap();
        assert_eq!(launch.profile, Profile::NightlyV1(expected));
        assert_eq!(launch.passthrough_args, args(&["beat.loopproj"]));
        assert!(!launch.has_launcher_separator());
    }

    #[test]
    fn launcher_arguments_round_trip_without_reinterpreting_file_names() {
        let argv = craft_nightly::launch_arguments(Path::new(absolute()), &args(&["--profile-root", "beat with spaces.loopproj"]));
        let launch = parse_startup(BuildFlavor::NightlyV1, argv).unwrap();
        assert_eq!(launch.profile, Profile::NightlyV1(PathBuf::from(absolute())));
        assert_eq!(launch.passthrough_args, args(&["--profile-root", "beat with spaces.loopproj"]));
        assert!(launch.has_launcher_separator());
    }

    #[test]
    fn a_refused_launch_says_why_and_what_to_do() {
        let folder = PathBuf::from(if cfg!(windows) { r"C:\Apps\LoopCraft" } else { "/apps/loopcraft" });
        let portable = ProfileError::PortableModeUnsupported { marker: "portable.txt", path: folder.join("portable.txt") };
        let message = failure_message(&portable);
        assert!(message.contains("cannot run in portable mode"), "{message}");
        assert!(message.contains(&format!("Delete portable.txt from {}", folder.display())), "{message}");
        assert!(message.ends_with(&portable.to_string()), "{message}");

        let other = ProfileError::NightlyFlagsInStableBuild;
        let message = failure_message(&other);
        assert!(message.contains("has not started"), "{message}");
        assert!(message.ends_with(&other.to_string()), "{message}");
    }

    #[test]
    fn command_line_queries_are_refused_without_a_message_box() {
        for flag in ["--help", "-h", "--version", "-V"] {
            assert!(!is_interactive(&args(&[flag])), "{flag}");
            assert!(!is_interactive(&args(&["beat.loopproj", flag])), "{flag}");
            assert!(!is_interactive(&craft_nightly::launch_arguments(Path::new(absolute()), &args(&[flag]))), "{flag}");
        }
    }

    #[test]
    fn only_a_plugin_scan_is_refused_without_a_message_box() {
        assert!(is_interactive(&args(&[])));
        assert!(is_interactive(&args(&["beat.loopproj"])));
        assert!(is_interactive(&args(&["--demo", "--control", "9878"])));
        assert!(!is_interactive(&args(&["--scan-plugin", r"C:\Plugins\Synth.clap"])));
        let launched = craft_nightly::launch_arguments(Path::new(absolute()), &args(&["--scan-plugin", "synth.vst3"]));
        assert!(!is_interactive(&launched));
    }

    #[test]
    fn version_queries_are_recognized_for_plain_and_launcher_invocations() {
        let ver = craft_nightly::NIGHTLY_V1_CONTRACT;
        for flag in ["--version", "-V"] {
            assert!(parse_startup(BuildFlavor::NightlyV1, args(&[flag])).unwrap().is_version_query());
            assert!(parse_startup(BuildFlavor::NightlyV1, args(&["--launch-profile", ver, "--profile-root", absolute(), flag])).unwrap().is_version_query());
            assert!(parse_startup(BuildFlavor::NightlyV1, args(&["--profile-root", absolute(), "--launch-profile", ver, flag])).unwrap().is_version_query());
        }
        assert!(!parse_startup(BuildFlavor::NightlyV1, args(&["--", "--version"])).unwrap().is_version_query());
        assert!(!parse_startup(BuildFlavor::NightlyV1, args(&["--version", "beat.loopproj"])).unwrap().is_version_query());
        assert!(!parse_startup(BuildFlavor::NightlyV1, args(&[])).unwrap().is_version_query());
        assert!(parse_startup(BuildFlavor::NightlyV1, args(&["--launch-profile", ver, "--version"])).is_err());
    }
}
