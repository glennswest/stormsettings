//! A page's `manifest.toml` (SET-102).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::{API_VERSION, Key, Kind, Value};

/// How a page runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PageKind {
    /// A program (SET-103).
    Native,
    /// A Wasm component, `extension.wasm` beside the manifest (SET-104).
    SettingsPage,
}

/// The sidebar's groups, in their order (SET-120).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Group {
    Desktop,
    Devices,
    Network,
    System,
    Apps,
}

impl Group {
    /// What the sidebar calls it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop",
            Self::Devices => "Devices",
            Self::Network => "Network",
            Self::System => "System",
            Self::Apps => "Apps",
        }
    }
}

/// Who keeps a page's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SettingsIn {
    /// Settings itself (SET-113).
    #[default]
    Stormsettings,
    /// stormdesk-settingsd (SET-115).
    Stormdesk,
}

/// What a Wasm page may reach (SET-105).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Capability {
    /// Read below this directory.
    Files(PathBuf),
    /// Call this service on the system bus.
    SystemBus(String),
    /// Call this service on the session bus.
    SessionBus(String),
}

impl Capability {
    /// As written in a manifest; `None` for one there is not.
    pub fn parse(text: &str) -> Option<Self> {
        let (kind, of) = text.split_once(':')?;
        match kind {
            "files" => {
                let path = Path::new(of);
                let plain = path.is_absolute()
                    && !path
                        .components()
                        .any(|c| matches!(c, std::path::Component::ParentDir));
                plain.then(|| Self::Files(path.to_owned()))
            }
            "system-bus" => bus_name(of).then(|| Self::SystemBus(of.to_owned())),
            "session-bus" => bus_name(of).then(|| Self::SessionBus(of.to_owned())),
            _ => None,
        }
    }

    /// What it lets the page do, for the user who is asked.
    pub fn describe(&self) -> String {
        match self {
            Self::Files(dir) => format!("Read the files in {}", dir.display()),
            Self::SystemBus(name) => format!("Use the system service {name}"),
            Self::SessionBus(name) => format!("Use the service {name} of your session"),
        }
    }
}

impl std::fmt::Display for Capability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Files(dir) => write!(f, "files:{}", dir.display()),
            Self::SystemBus(name) => write!(f, "system-bus:{name}"),
            Self::SessionBus(name) => write!(f, "session-bus:{name}"),
        }
    }
}

/// Whether `s` is a well-known bus name.
fn bus_name(s: &str) -> bool {
    s.len() <= 255
        && s.split('.').count() >= 2
        && s.split('.').all(|part| {
            !part.is_empty()
                && !part.starts_with(|c: char| c.is_ascii_digit())
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        })
}

/// What must be there for a page to be shown (SET-109).
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Requires {
    /// Absolute paths; a `*` in a name stands for any characters. All must match something.
    #[serde(default)]
    pub paths: Vec<PathBuf>,
}

impl Requires {
    /// Whether everything is there now.
    pub fn met(&self) -> bool {
        self.paths.iter().all(|p| matches_something(p))
    }
}

/// Whether a path matches `pattern`.
fn matches_something(pattern: &Path) -> bool {
    fn below(at: PathBuf, rest: &[std::ffi::OsString]) -> bool {
        let Some((first, rest)) = rest.split_first() else {
            return at.exists();
        };
        let name = first.to_string_lossy();
        if !name.contains('*') {
            return below(at.join(first), rest);
        }
        let Ok(entries) = std::fs::read_dir(&at) else {
            return false;
        };
        entries.filter_map(Result::ok).any(|e| {
            glob(&name, &e.file_name().to_string_lossy()) && below(at.join(e.file_name()), rest)
        })
    }
    let parts: Vec<_> = pattern.iter().skip(1).map(ToOwned::to_owned).collect();
    pattern.is_absolute() && below(PathBuf::from("/"), &parts)
}

/// Whether `name` is `pattern`, in which `*` stands for any characters.
fn glob(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    rest.ends_with(last)
}

/// A page's manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// Its name in deep links: `stormsettings wifi`.
    pub id: String,
    pub title: String,
    pub version: String,
    pub kind: PageKind,
    /// A name in the icon theme `stormdesk` or `hicolor`, or the absolute path of an SVG or PNG file.
    pub icon: String,
    pub group: Group,
    /// The place in the group; pages with the same are by title.
    pub order: i32,
    /// A native page's program: absolute, or relative to the manifest's directory.
    pub program: Option<PathBuf>,
    /// Words the page is found by, besides its title and its keys' descriptions.
    pub search: Vec<String>,
    pub capabilities: BTreeSet<Capability>,
    /// Ask the page itself, when it is found, whether it is available.
    pub probe: bool,
    pub requires: Requires,
    pub settings_in: SettingsIn,
    pub settings: Vec<Key>,
}

/// Why a manifest is not one.
#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    #[error("{0}")]
    Parse(#[from] toml::de::Error),
    #[error("it is for version {0} of the page API; this is {API_VERSION}")]
    ApiVersion(String),
    #[error("id \"{0}\": use up to 40 lower-case letters, digits and dashes, a letter first")]
    BadId(String),
    #[error("the {0} is empty or longer than {1} characters")]
    BadText(&'static str, usize),
    #[error("a native page names its `program`, and a settings-page has none")]
    Program,
    #[error("capability \"{0}\": use files:/directory, system-bus:name or session-bus:name")]
    Capability(String),
    #[error("only a settings-page has capabilities; a native page has the user's rights")]
    NativeCapabilities,
    #[error("keys kept by stormdesk need the capability session-bus:org.stormdesk.Settings1")]
    StormdeskKeys,
    #[error("requires.paths has \"{0}\", which is not absolute")]
    Path(PathBuf),
    #[error("setting \"{0}\": {1}")]
    Setting(String, &'static str),
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Raw {
    id: String,
    title: String,
    version: String,
    api_version: String,
    kind: PageKind,
    #[serde(default)]
    icon: String,
    group: Group,
    #[serde(default = "middle")]
    order: i32,
    program: Option<PathBuf>,
    #[serde(default)]
    search: Vec<String>,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default)]
    probe: bool,
    #[serde(default)]
    requires: Requires,
    #[serde(default)]
    settings_in: SettingsIn,
    #[serde(default)]
    setting: Vec<RawKey>,
}

fn middle() -> i32 {
    100
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct RawKey {
    id: String,
    #[serde(rename = "type")]
    kind: RawKind,
    default: Value,
    description: String,
    min: Option<i64>,
    max: Option<i64>,
    step: Option<i64>,
    choices: Option<Vec<String>>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum RawKind {
    Bool,
    Int,
    Choice,
    String,
}

/// The bus name of stormdesk-settingsd.
const STORMDESK_SETTINGS: &str = "org.stormdesk.Settings1";

fn is_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn text(what: &'static str, s: &str, most: usize) -> Result<(), ManifestError> {
    if s.trim().is_empty() || s.chars().count() > most || s.contains('\n') {
        return Err(ManifestError::BadText(what, most));
    }
    Ok(())
}

fn key(raw: RawKey) -> Result<Key, ManifestError> {
    let bad = |why| ManifestError::Setting(raw.id.clone(), why);
    if raw.id.split('.').count() < 2 || !raw.id.split('.').all(is_name) {
        return Err(bad(
            "its id is two or more dotted lower-case names, such as wifi.auto-join",
        ));
    }
    if raw.description.trim().is_empty() {
        return Err(bad("it has no description"));
    }
    let is_int = matches!(raw.kind, RawKind::Int);
    if !is_int && (raw.min.is_some() || raw.max.is_some() || raw.step.is_some()) {
        return Err(bad("only an int has min, max and step"));
    }
    if !matches!(raw.kind, RawKind::Choice) && raw.choices.is_some() {
        return Err(bad("only a choice has choices"));
    }
    let kind = match raw.kind {
        RawKind::Bool => Kind::Bool,
        RawKind::String => Kind::Str,
        RawKind::Int => {
            let (Some(min), Some(max)) = (raw.min, raw.max) else {
                return Err(bad("an int has min and max"));
            };
            let step = raw.step.unwrap_or(1);
            if min >= max || step < 1 {
                return Err(bad("min is below max, and step is 1 or more"));
            }
            Kind::Int { min, max, step }
        }
        RawKind::Choice => match &raw.choices {
            Some(all) if !all.is_empty() => Kind::Choice(all.clone()),
            _ => return Err(bad("a choice has choices")),
        },
    };
    let key = Key {
        id: raw.id.clone(),
        kind,
        default: raw.default.clone(),
        description: raw.description.clone(),
    };
    if !key.accepts(&key.default) {
        return Err(bad("its default is not one of its values"));
    }
    Ok(key)
}

impl Manifest {
    /// Read a `manifest.toml`.
    pub fn parse(toml: &str) -> Result<Self, ManifestError> {
        let raw: Raw = toml::from_str(toml)?;
        if raw.api_version != API_VERSION {
            return Err(ManifestError::ApiVersion(raw.api_version));
        }
        if !is_name(&raw.id) || raw.id.len() > 40 {
            return Err(ManifestError::BadId(raw.id));
        }
        text("title", &raw.title, 60)?;
        text("version", &raw.version, 40)?;
        let native = raw.kind == PageKind::Native;
        if native != raw.program.is_some() {
            return Err(ManifestError::Program);
        }
        let mut capabilities = BTreeSet::new();
        for c in raw.capabilities {
            capabilities.insert(Capability::parse(&c).ok_or(ManifestError::Capability(c))?);
        }
        if native && !capabilities.is_empty() {
            return Err(ManifestError::NativeCapabilities);
        }
        let desk = raw.settings_in == SettingsIn::Stormdesk;
        let settingsd = Capability::SessionBus(STORMDESK_SETTINGS.into());
        if desk && !native && !capabilities.contains(&settingsd) {
            return Err(ManifestError::StormdeskKeys);
        }
        if let Some(p) = raw.requires.paths.iter().find(|p| !p.is_absolute()) {
            return Err(ManifestError::Path(p.clone()));
        }
        let mut settings: Vec<Key> = Vec::new();
        for k in raw.setting {
            let k = key(k)?;
            if settings.iter().any(|other| other.id == k.id) {
                return Err(ManifestError::Setting(k.id, "it is there twice"));
            }
            settings.push(k);
        }
        Ok(Self {
            id: raw.id,
            title: raw.title,
            version: raw.version,
            kind: raw.kind,
            icon: raw.icon,
            group: raw.group,
            order: raw.order,
            program: raw.program,
            search: raw.search,
            capabilities,
            probe: raw.probe,
            requires: raw.requires,
            settings_in: raw.settings_in,
            settings,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIFI: &str = r#"
id = "wifi"
title = "Wi-Fi"
version = "0.1.0"
api-version = "0.2"
kind = "native"
icon = "network-wireless"
group = "network"
order = 10
program = "/usr/libexec/wifi-page"
search = ["wireless", "hotspot"]
probe = true
[requires]
paths = ["/sys/class/ieee80211/*"]
[[setting]]
id = "wifi.auto-join"
type = "bool"
default = true
description = "Join known networks"
[[setting]]
id = "wifi.scan-seconds"
type = "int"
min = 5
max = 60
step = 5
default = 30
description = "Seconds between scans"
"#;

    fn why(toml: &str) -> String {
        Manifest::parse(toml).unwrap_err().to_string()
    }

    #[test]
    fn set_102_a_manifest() {
        let m = Manifest::parse(WIFI).unwrap();
        assert_eq!(
            (m.id.as_str(), m.group, m.order),
            ("wifi", Group::Network, 10)
        );
        assert_eq!(m.settings.len(), 2);
        assert_eq!(
            m.settings[1].kind,
            Kind::Int {
                min: 5,
                max: 60,
                step: 5
            }
        );
        assert!(m.probe && m.capabilities.is_empty());
    }

    #[test]
    fn set_102_a_what_is_wrong_is_said() {
        assert!(why(&format!("colour = 1\n{WIFI}")).contains("colour"));
        assert!(why(&WIFI.replace("\"wifi\"", "\"Wi Fi\"")).contains("Wi Fi"));
        assert!(why(&WIFI.replace("\"0.2\"", "\"9.9\"")).contains("9.9"));
        assert!(why(&WIFI.replace("default = 30", "default = 99")).contains("wifi.scan-seconds"));
        assert!(why(&WIFI.replace("max = 60", "")).contains("min and max"));
        assert!(why(&WIFI.replace("wifi.auto-join", "auto")).contains("dotted"));
        assert!(why(&WIFI.replace("wifi.scan-seconds", "wifi.auto-join")).contains("twice"));
        assert!(why(&WIFI.replace("\"native\"", "\"settings-page\"")).contains("program"));
        assert!(why(&WIFI.replace("\"/sys/", "\"sys/")).contains("not absolute"));
        assert!(
            why(&WIFI.replace("probe = true", "capabilities = [\"files:/x\"]")).contains("rights")
        );
    }

    #[test]
    fn set_105_capabilities() {
        for good in ["files:/etc/x", "system-bus:org.a.B", "session-bus:org.a.B"] {
            assert_eq!(Capability::parse(good).unwrap().to_string(), good);
        }
        for bad in [
            "files:etc",
            "files:/a/../b",
            "system-bus:org",
            "bus:org.a",
            "clock",
            "system-bus:.a",
        ] {
            assert_eq!(Capability::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn set_115_a_wasm_page_asks_for_stormdesk_keys() {
        let page = "id = \"p\"\ntitle = \"P\"\nversion = \"1\"\napi-version = \"0.2\"\n\
            kind = \"settings-page\"\ngroup = \"desktop\"\nsettings-in = \"stormdesk\"\n";
        assert!(why(page).contains("org.stormdesk.Settings1"));
        let with = format!("{page}capabilities = [\"session-bus:org.stormdesk.Settings1\"]\n");
        assert_eq!(
            Manifest::parse(&with).unwrap().settings_in,
            SettingsIn::Stormdesk
        );
    }

    #[test]
    fn set_109_required_paths() {
        let dir = std::env::temp_dir().join(format!("requires-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let needs = |p: &str| Requires {
            paths: vec![dir.join(p)],
        };
        assert!(Requires::default().met());
        assert!(!needs("phy*").met());
        std::fs::create_dir(dir.join("phy0")).unwrap();
        assert!(needs("phy*").met() && needs("*").met() && needs("phy0").met());
        assert!(!needs("phy*/name").met());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn globs() {
        assert!(glob("a*c", "abc") && glob("*", "") && glob("a*b*c", "a-b-b-c"));
        assert!(!glob("a*c", "ab") && !glob("ab", "abc") && !glob("a*b*c", "ac"));
    }
}
