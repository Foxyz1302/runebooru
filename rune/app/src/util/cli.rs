//! Permanent startup hooks for automated and scripted launches.
//!
//! These are supported interface, not experiment flags: automation must be
//! able to run without touching the owner's live profile and without
//! synthetic-input navigation.
//!
//! - `--profile-dir <path>` — sandbox every leafbooru state path under
//!   `<path>` (see `leafbooru_core::config::profile_dir` for the layout and
//!   the CLI > `$LEAFBOORU_PROFILE_DIR` > live XDG precedence). A sandbox
//!   with no config has no stored account, so it never reads the owner's
//!   credentials. Installed before the first frame, before the model is
//!   built, so the settings saver and every cache write stay inside it.
//! - `--fixtures` — run the synthetic fixture source for this launch,
//!   whatever the stored source is. In-memory only at model construction;
//!   there is no mode env var to unify with — `LEAFBOORU_FIXTURES` is the
//!   fixture *clip* directory (the Android host always sets it), not a
//!   source switch, and overloading it would pin Android to fixtures.
//! - `--search "<query>"` — run this search on ready instead of the
//!   restored one. On a profile with a stored account it replaces the
//!   restored query before auth answers, so it runs right after sign-in
//!   (or after "browse signed out" / retry); on a sandbox or fixture
//!   profile there is no hold and it runs at once.
//! - `--open <n>` — after the first successful grid load, open detail at
//!   0-based index `n` of the loaded posts. Indices past the loaded page
//!   clamp to the last loaded post (the pager's existing clamp); the hook
//!   does not auto-page to reach `n`.
//! - `--settings` — open the settings panel on launch.
//! - `--sheet` — with `--open`, also open the tags sheet on landing.
//! - `--source <id>` — run this source for this launch (`sankaku`,
//!   `gelbooru`, `fixture`); in-memory only at model construction,
//!   like `--fixtures` (the settings saver may still persist it).
//!
//! The same intents are available to the Android host as environment
//! variables (`LEAFBOORU_OPEN`, `LEAFBOORU_SEARCH`, `LEAFBOORU_SETTINGS`,
//! `LEAFBOORU_OPEN_SHEET`, `LEAFBOORU_PROFILE_DIR`), mapped from intent
//! extras by `LeafbooruActivity` before the runtime starts; `startup_intent`
//! falls back to them when no argv intent was installed (Android).
//!
//! `--flag value` and `--flag=value` forms both parse. Unknown arguments
//! are left alone: Rune's tooling flags (`--snap`, `--tree`, `--realtime`,
//! `--inspect-socket`, ...) are parsed by Rune from the same argv. A bare
//! `--` ends leafbooru's own flags. A malformed hook (missing or invalid
//! value) is a hard error before anything launches — automation must fail
//! loudly instead of falling back to the live profile.

use std::path::PathBuf;
use std::sync::OnceLock;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartupIntent {
    pub profile_dir: Option<PathBuf>,
    pub fixtures: bool,
    pub search: Option<String>,
    pub open: Option<usize>,
    pub settings: bool,
    pub sheet: bool,
    pub source: Option<String>,
}

/// The part of a [`StartupIntent`] the shell still owes after construction:
/// `--fixtures` and `--profile-dir` are consumed while the model is built,
/// the rest apply in `on_ready` / after the first page loads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PendingIntent {
    pub search: Option<String>,
    pub open: Option<usize>,
    pub settings: bool,
    pub sheet: bool,
}

impl From<&StartupIntent> for PendingIntent {
    fn from(intent: &StartupIntent) -> Self {
        Self {
            search: intent.search.clone(),
            open: intent.open,
            settings: intent.settings,
            sheet: intent.sheet,
        }
    }
}

static INTENT: OnceLock<StartupIntent> = OnceLock::new();

/// Parse the process command line, install the profile sandbox in core and
/// remember the intent for model/shell construction. Called once from
/// `run_desktop` before Rune builds anything; the first install wins.
pub(crate) fn install_from_env() -> Result<StartupIntent, String> {
    let argv: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    install(argv)
}

pub(crate) fn install(argv: Vec<String>) -> Result<StartupIntent, String> {
    let intent = parse_args(&argv)?;
    if let Some(profile) = &intent.profile_dir {
        leafbooru_core::config::set_profile_dir(profile.clone());
    }
    let stored = INTENT.get_or_init(|| intent.clone());
    Ok(stored.clone())
}

pub(crate) fn startup_intent() -> StartupIntent {
    if let Some(intent) = INTENT.get() {
        return intent.clone();
    }
    intent_from_env()
}

/// Android path: the host maps intent extras to `LEAFBOORU_*` env vars
/// before the runtime starts (no argv is ever installed there). Invalid
/// values are ignored — extras are typed at the host boundary, so a
/// malformed env value can only come from manual tampering.
fn intent_from_env() -> StartupIntent {
    fn flag(name: &str) -> bool {
        matches!(std::env::var(name).as_deref(), Ok("1") | Ok("true"))
    }
    let mut intent = StartupIntent::default();
    if let Ok(v) = std::env::var("LEAFBOORU_OPEN") {
        intent.open = v.trim().parse().ok();
    }
    if let Ok(v) = std::env::var("LEAFBOORU_SEARCH") {
        if !v.is_empty() {
            intent.search = Some(v);
        }
    }
    intent.settings = flag("LEAFBOORU_SETTINGS");
    intent.sheet = flag("LEAFBOORU_OPEN_SHEET");
    if let Ok(v) = std::env::var("LEAFBOORU_SOURCE") {
        if !v.is_empty() {
            intent.source = Some(v);
        }
    }
    intent
}

/// Session source override (`--source` / `LEAFBOORU_SOURCE`), consumed
/// at model construction like `--fixtures`.
pub(crate) fn source_override() -> Option<String> {
    startup_intent().source
}

pub(crate) fn fixtures_requested() -> bool {
    startup_intent().fixtures
}

pub fn parse_args(argv: &[String]) -> Result<StartupIntent, String> {
    let mut intent = StartupIntent::default();
    let mut i = 0;
    while i < argv.len() {
        let arg = &argv[i];
        if arg == "--" {
            break;
        }
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_owned())),
            _ => (arg.as_str(), None),
        };
        match name {
            "--profile-dir" => {
                let value = take_value(argv, &mut i, inline, "--profile-dir")?;
                if value.is_empty() {
                    return Err("--profile-dir needs a non-empty path".to_owned());
                }
                intent.profile_dir = Some(PathBuf::from(value));
            }
            "--fixtures" => {
                if inline.is_some() {
                    return Err("--fixtures takes no value".to_owned());
                }
                intent.fixtures = true;
            }
            "--search" => {
                intent.search = Some(take_value(argv, &mut i, inline, "--search")?);
            }
            "--open" => {
                let value = take_value(argv, &mut i, inline, "--open")?;
                intent.open = Some(value.trim().parse::<usize>().map_err(|_| {
                    format!("--open needs a non-negative integer index, got {value:?}")
                })?);
            }
            "--settings" => {
                if inline.is_some() {
                    return Err("--settings takes no value".to_owned());
                }
                intent.settings = true;
            }
            "--sheet" => {
                if inline.is_some() {
                    return Err("--sheet takes no value".to_owned());
                }
                intent.sheet = true;
            }
            "--source" => {
                intent.source = Some(take_value(argv, &mut i, inline, "--source")?);
            }
            _ => {}
        }
        i += 1;
    }
    Ok(intent)
}

fn take_value(
    argv: &[String],
    i: &mut usize,
    inline: Option<String>,
    flag: &str,
) -> Result<String, String> {
    if let Some(value) = inline {
        return Ok(value);
    }
    let value = argv
        .get(*i + 1)
        .ok_or_else(|| format!("{flag} needs a value"))?;
    *i += 1;
    Ok(value.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_owned()).collect()
    }

    #[test]
    fn parses_all_hooks_in_space_and_equals_forms() {
        let intent = parse_args(&argv(&[
            "--profile-dir",
            "/tmp/test-profile",
            "--fixtures",
            "--search",
            "scenery rating:g",
            "--open",
            "5",
            "--settings",
            "--sheet",
        ]))
        .unwrap();
        assert_eq!(intent.profile_dir, Some(PathBuf::from("/tmp/test-profile")));
        assert!(intent.fixtures);
        assert_eq!(intent.search.as_deref(), Some("scenery rating:g"));
        assert_eq!(intent.open, Some(5));
        assert!(intent.settings);
        assert!(intent.sheet);

        let intent =
            parse_args(&argv(&["--profile-dir=/tmp/p2", "--search=", "--open=0"])).unwrap();
        assert_eq!(intent.profile_dir, Some(PathBuf::from("/tmp/p2")));
        assert_eq!(
            intent.search.as_deref(),
            Some(""),
            "an empty search is kept"
        );
        assert_eq!(intent.open, Some(0));
        assert!(!intent.fixtures && !intent.settings);
    }

    #[test]
    fn ignores_rune_tooling_flags_and_their_values() {
        let intent = parse_args(&argv(&[
            "--snap",
            "/tmp/shot.png",
            "--tree",
            "/tmp/tree.json",
            "--realtime",
            "--size",
            "1280x800",
            "--inspect-socket",
            "/tmp/rune.sock",
            "--version",
        ]))
        .unwrap();
        assert_eq!(intent, StartupIntent::default());
    }

    #[test]
    fn a_bare_double_dash_ends_leafbooru_flags() {
        let intent = parse_args(&argv(&["--fixtures", "--", "--search", "late"])).unwrap();
        assert!(intent.fixtures);
        assert_eq!(intent.search, None);
    }

    #[test]
    fn malformed_hooks_are_errors_not_silent_fallbacks() {
        assert!(
            parse_args(&argv(&["--search"])).is_err(),
            "missing search value"
        );
        assert!(parse_args(&argv(&["--profile-dir"])).is_err());
        assert!(
            parse_args(&argv(&["--profile-dir="])).is_err(),
            "an empty profile would be a live-profile launch"
        );
        assert!(parse_args(&argv(&["--open"])).is_err());
        assert!(
            parse_args(&argv(&["--open", "five"])).is_err(),
            "a non-numeric index must not open a guessed post"
        );
        assert!(parse_args(&argv(&["--open", "-1"])).is_err());
        assert!(parse_args(&argv(&["--fixtures=1"])).is_err());
        assert!(parse_args(&argv(&["--settings=x"])).is_err());
    }

    #[test]
    fn repeated_value_flags_last_one_wins() {
        let intent = parse_args(&argv(&[
            "--search", "first", "--open", "1", "--search", "second", "--open=2",
        ]))
        .unwrap();
        assert_eq!(intent.search.as_deref(), Some("second"));
        assert_eq!(intent.open, Some(2));
    }

    #[test]
    fn pending_intent_drops_profile_and_fixtures() {
        let intent = StartupIntent {
            profile_dir: Some(PathBuf::from("/tmp/p")),
            fixtures: true,
            search: Some("video".to_owned()),
            open: Some(3),
            settings: true,
            sheet: true,
            source: None,
        };
        assert_eq!(
            PendingIntent::from(&intent),
            PendingIntent {
                search: Some("video".to_owned()),
                open: Some(3),
                settings: true,
                sheet: true,
            }
        );
    }
}
