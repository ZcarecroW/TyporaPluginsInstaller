//! The plugin system's own files, as text: `loader.json` (which core version Typora loads),
//! a plugin's `manifest.json`, and `settings/plugins.json` (which plugins are switched on).
//!
//! All of them are written by other programs and are untrusted: sizes are checked, unknown
//! fields are kept when a file is changed, and nothing here panics on odd input.

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::release::Version;

/// The largest of these files read. They are a few hundred bytes in practice.
pub const MAX_JSON_BYTES: usize = 256 * 1024;
/// Longest text taken from a manifest field.
const MAX_FIELD_CHARS: usize = 500;

/// What `loader.json` says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loader {
    /// The core version Typora loads (`<plugins>/<version>/core.js`).
    pub core_version: Version,
    /// The plugin system's debug logging.
    pub debug: bool,
}

/// Reads `loader.json`.
pub fn read_loader(bytes: &[u8]) -> Result<Loader, String> {
    let object = object(bytes)?;
    let version = object.get("coreVersion").and_then(Value::as_str).ok_or("loader.json names no core version")?;
    let core_version = Version::parse(version).ok_or_else(|| format!("loader.json names an odd core version: {version}"))?;
    let debug = object.get("debug").and_then(Value::as_bool).unwrap_or(false);
    Ok(Loader { core_version, debug })
}

/// `loader.json` for `version`: the existing file's other settings (debug and anything newer
/// versions add) are kept. `existing` may be `None` or unreadable: then the defaults are used.
pub fn write_loader(existing: Option<&[u8]>, version: Version) -> String {
    let mut object = existing.and_then(|bytes| object(bytes).ok()).unwrap_or_default();
    object.insert("coreVersion".to_owned(), Value::String(version.to_string()));
    object.entry("debug").or_insert(Value::Bool(false));
    // The project writes it on one line; so do we.
    Value::Object(object).to_string()
}

/// A plugin's `manifest.json`, as far as this app shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    /// The repository, when the manifest names one.
    pub repo: Option<String>,
}

#[derive(Deserialize)]
struct RawManifest {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    repo: Option<String>,
}

/// Reads a plugin's `manifest.json`.
pub fn read_manifest(bytes: &[u8]) -> Result<Manifest, String> {
    if bytes.len() > MAX_JSON_BYTES {
        return Err("manifest.json is too large".to_owned());
    }
    let raw: RawManifest = serde_json::from_slice(strip_bom(bytes)).map_err(|error| format!("manifest.json could not be read: {error}"))?;
    let field = |text: Option<String>| text.unwrap_or_default().chars().filter(|c| !c.is_control()).take(MAX_FIELD_CHARS).collect::<String>();
    let id = field(Some(raw.id));
    if id.trim().is_empty() {
        return Err("manifest.json has no id".to_owned());
    }
    let name = Some(field(raw.name)).filter(|name| !name.trim().is_empty()).unwrap_or_else(|| id.clone());
    // Only a plain GitHub `owner/name` or an https address is offered as a link.
    let repo = raw.repo.map(|repo| field(Some(repo))).and_then(|repo| {
        if repo.starts_with("https://") {
            Some(repo)
        } else if repo.split('/').count() == 2 && repo.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c)) {
            Some(format!("https://github.com/{repo}"))
        } else {
            None
        }
    });
    Ok(Manifest { id, name, version: field(raw.version), author: field(raw.author), description: field(raw.description), repo })
}

/// Which plugins `settings/plugins.json` switches on: `{"<id>": true, …}`.
pub fn read_enabled(bytes: &[u8]) -> Vec<String> {
    let Ok(object) = object(bytes) else { return Vec::new() };
    object.into_iter().filter(|(_, on)| on.as_bool() == Some(true)).map(|(id, _)| id).collect()
}

fn strip_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)
}

fn object(bytes: &[u8]) -> Result<Map<String, Value>, String> {
    if bytes.len() > MAX_JSON_BYTES {
        return Err("the file is too large".to_owned());
    }
    match serde_json::from_slice(strip_bom(bytes)) {
        Ok(Value::Object(object)) => Ok(object),
        Ok(_) => Err("the file is not a JSON object".to_owned()),
        Err(error) => Err(format!("the file could not be read: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loader_json_is_read_and_rewritten_keeping_other_settings() {
        let loader = read_loader(br#"{"coreVersion":"2.10.92","debug":true,"extra":1}"#).unwrap();
        assert_eq!(loader, Loader { core_version: Version::new(2, 10, 92), debug: true });
        let written = write_loader(Some(br#"{"coreVersion":"2.10.92","debug":true,"extra":1}"#), Version::new(2, 10, 96));
        let again: Value = serde_json::from_str(&written).unwrap();
        assert_eq!(again["coreVersion"], "2.10.96");
        assert_eq!(again["debug"], true);
        assert_eq!(again["extra"], 1);
        // From nothing, or from a broken file: the defaults.
        for existing in [None, Some(&b"{broken"[..])] {
            let fresh = read_loader(write_loader(existing, Version::new(2, 10, 96)).as_bytes()).unwrap();
            assert_eq!(fresh, Loader { core_version: Version::new(2, 10, 96), debug: false });
        }
        for refused in [&b"[]"[..], b"{}", br#"{"coreVersion":"../x"}"#, b"\xff"] {
            assert!(read_loader(refused).is_err());
        }
    }

    #[test]
    fn manifests_are_read_with_safe_fields_and_links() {
        let manifest = read_manifest(
            "\u{feff}{\"id\":\"callout\",\"name\":\"Callout\",\"version\":\"1.1.3\",\"author\":\"a\",\"repo\":\"typora-community-plugin/typora-plugin-callout\"}"
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(manifest.name, "Callout");
        assert_eq!(manifest.repo.as_deref(), Some("https://github.com/typora-community-plugin/typora-plugin-callout"));
        let odd = read_manifest(br#"{"id":"x","name":"","repo":"javascript:alert(1)"}"#).unwrap();
        assert_eq!((odd.name.as_str(), odd.repo), ("x", None));
        assert!(read_manifest(br#"{"name":"no id"}"#).is_err());
        assert!(read_manifest(br#"{"id":"  "}"#).is_err());
    }

    #[test]
    fn only_plugins_switched_on_count_as_enabled() {
        let mut enabled = read_enabled(br#"{"callout":true,"tag":false,"odd":"yes"}"#);
        enabled.sort();
        assert_eq!(enabled, ["callout"]);
        assert!(read_enabled(b"nonsense").is_empty());
    }
}
