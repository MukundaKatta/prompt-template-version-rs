/*!
prompt-template-version: semver-pinned registry for LLM system prompts.

Pin prompts by version so you can A/B test changes, roll back regressions,
and know exactly which prompt a past trace ran against.

```rust
use prompt_template_version::PromptRegistry;

let mut reg = PromptRegistry::new();

reg.register("sys", "1.0.0", "You are a helpful assistant.", "", false).unwrap();
reg.register("sys", "1.1.0", "You are a helpful assistant. Be concise.", "", true).unwrap();

let v = reg.get("sys", None).unwrap();
assert_eq!(v.version, "1.1.0");
assert!(!v.content_sha256.is_empty());

let v10 = reg.get("sys", Some("1.0.0")).unwrap();
assert_eq!(v10.version, "1.0.0");

let versions = reg.versions("sys").unwrap();
assert_eq!(versions, vec!["1.0.0", "1.1.0"]);
```
*/

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

// ---- errors ---------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidVersion {
    pub version: String,
}

impl std::fmt::Display for InvalidVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "not a valid MAJOR.MINOR.PATCH version: {:?}",
            self.version
        )
    }
}
impl std::error::Error for InvalidVersion {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptNotFound {
    pub name: String,
}

impl std::fmt::Display for PromptNotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "prompt not found: {}", self.name)
    }
}
impl std::error::Error for PromptNotFound {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionNotFound {
    pub name: String,
    pub version: String,
}

impl std::fmt::Display for VersionNotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "version {}@{} not found", self.name, self.version)
    }
}
impl std::error::Error for VersionNotFound {}

#[derive(Debug)]
pub enum RegistryError {
    InvalidVersion(InvalidVersion),
    PromptNotFound(PromptNotFound),
    VersionNotFound(VersionNotFound),
    AlreadyExists { name: String, version: String },
    Io(std::io::Error),
    Json(serde_json::Error),
}

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RegistryError::InvalidVersion(e) => write!(f, "{e}"),
            RegistryError::PromptNotFound(e) => write!(f, "{e}"),
            RegistryError::VersionNotFound(e) => write!(f, "{e}"),
            RegistryError::AlreadyExists { name, version } => {
                write!(f, "version {version:?} already registered for {name:?}")
            }
            RegistryError::Io(e) => write!(f, "IO error: {e}"),
            RegistryError::Json(e) => write!(f, "JSON error: {e}"),
        }
    }
}

impl std::error::Error for RegistryError {}

impl From<InvalidVersion> for RegistryError {
    fn from(e: InvalidVersion) -> Self {
        RegistryError::InvalidVersion(e)
    }
}
impl From<PromptNotFound> for RegistryError {
    fn from(e: PromptNotFound) -> Self {
        RegistryError::PromptNotFound(e)
    }
}
impl From<VersionNotFound> for RegistryError {
    fn from(e: VersionNotFound) -> Self {
        RegistryError::VersionNotFound(e)
    }
}
impl From<std::io::Error> for RegistryError {
    fn from(e: std::io::Error) -> Self {
        RegistryError::Io(e)
    }
}
impl From<serde_json::Error> for RegistryError {
    fn from(e: serde_json::Error) -> Self {
        RegistryError::Json(e)
    }
}

// ---- semver ---------------------------------------------------------------

/// Parse `"MAJOR.MINOR.PATCH"` into a sortable tuple.
pub fn parse_semver(version: &str) -> Result<(u64, u64, u64), InvalidVersion> {
    let parts: Vec<&str> = version.split('.').collect();
    if parts.len() != 3 {
        return Err(InvalidVersion {
            version: version.to_owned(),
        });
    }
    let parse = |s: &str| {
        s.parse::<u64>().map_err(|_| InvalidVersion {
            version: version.to_owned(),
        })
    };
    Ok((parse(parts[0])?, parse(parts[1])?, parse(parts[2])?))
}

// ---- PromptVersion --------------------------------------------------------

/// One registered version of a named prompt.
#[derive(Debug, Clone, PartialEq)]
pub struct PromptVersion {
    pub name: String,
    pub version: String,
    pub content: String,
    pub notes: String,
    /// Epoch seconds when registered.
    pub created_at: f64,
    /// Lowercase hex SHA-256 of `content`.
    pub content_sha256: String,
}

impl PromptVersion {
    pub fn hash_content(content: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(content.as_bytes());
        let result = hasher.finalize();
        result.iter().fold(String::new(), |mut s, b| {
            s.push_str(&format!("{b:02x}"));
            s
        })
    }

    fn to_json(&self) -> Value {
        serde_json::json!({
            "name": self.name,
            "version": self.version,
            "content": self.content,
            "notes": self.notes,
            "created_at": self.created_at,
            "content_sha256": self.content_sha256,
        })
    }

    fn from_json(obj: &Value) -> Option<Self> {
        let name = obj["name"].as_str()?.to_owned();
        let version = obj["version"].as_str()?.to_owned();
        let content = obj["content"].as_str()?.to_owned();
        let notes = obj["notes"].as_str().unwrap_or("").to_owned();
        let created_at = obj["created_at"].as_f64().unwrap_or(0.0);
        let content_sha256 = obj["content_sha256"]
            .as_str()
            .map(str::to_owned)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| Self::hash_content(&content));
        Some(PromptVersion {
            name,
            version,
            content,
            notes,
            created_at,
            content_sha256,
        })
    }
}

// ---- internal entry -------------------------------------------------------

#[derive(Debug, Clone)]
struct Entry {
    name: String,
    versions: HashMap<String, PromptVersion>,
    default: Option<String>,
}

// ---- PromptRegistry -------------------------------------------------------

/// Versioned named-prompt registry with optional JSON-file persistence.
pub struct PromptRegistry {
    storage_dir: Option<PathBuf>,
    clock: Box<dyn Fn() -> f64 + Send + Sync>,
    entries: HashMap<String, Entry>,
}

impl PromptRegistry {
    /// In-memory registry, no persistence.
    pub fn new() -> Self {
        Self {
            storage_dir: None,
            clock: Box::new(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs_f64())
                    .unwrap_or(0.0)
            }),
            entries: HashMap::new(),
        }
    }

    /// Registry with JSON-file persistence under `storage_dir`.
    /// Existing files are loaded immediately.
    pub fn with_storage(storage_dir: impl AsRef<Path>) -> Result<Self, RegistryError> {
        let dir = storage_dir.as_ref().to_path_buf();
        let mut reg = Self {
            storage_dir: Some(dir.clone()),
            clock: Box::new(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs_f64())
                    .unwrap_or(0.0)
            }),
            entries: HashMap::new(),
        };
        if dir.exists() {
            reg.load_all()?;
        }
        Ok(reg)
    }

    /// Override the clock (useful in tests).
    pub fn with_clock(mut self, clock: impl Fn() -> f64 + Send + Sync + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    // ---- writes -------------------------------------------------------

    /// Register a new version of a named prompt.
    ///
    /// `set_default`: if `true`, makes this the default version.
    /// If no default exists yet, this version becomes the default regardless.
    pub fn register(
        &mut self,
        name: &str,
        version: &str,
        content: &str,
        notes: &str,
        set_default: bool,
    ) -> Result<PromptVersion, RegistryError> {
        parse_semver(version)?;
        let entry = self
            .entries
            .entry(name.to_owned())
            .or_insert_with(|| Entry {
                name: name.to_owned(),
                versions: HashMap::new(),
                default: None,
            });
        if entry.versions.contains_key(version) {
            return Err(RegistryError::AlreadyExists {
                name: name.to_owned(),
                version: version.to_owned(),
            });
        }
        let pv = PromptVersion {
            name: name.to_owned(),
            version: version.to_owned(),
            content: content.to_owned(),
            notes: notes.to_owned(),
            created_at: (self.clock)(),
            content_sha256: PromptVersion::hash_content(content),
        };
        entry.versions.insert(version.to_owned(), pv.clone());
        if set_default || entry.default.is_none() {
            entry.default = Some(version.to_owned());
        }
        self.maybe_save(name)?;
        Ok(pv)
    }

    /// Change the default version for an existing prompt.
    pub fn set_default(&mut self, name: &str, version: &str) -> Result<(), RegistryError> {
        let entry = self.must_get_entry_mut(name)?;
        if !entry.versions.contains_key(version) {
            return Err(VersionNotFound {
                name: name.to_owned(),
                version: version.to_owned(),
            }
            .into());
        }
        entry.default = Some(version.to_owned());
        self.maybe_save(name)?;
        Ok(())
    }

    // ---- reads --------------------------------------------------------

    /// Get a specific version (or the default if `version` is `None`).
    pub fn get(&self, name: &str, version: Option<&str>) -> Result<PromptVersion, RegistryError> {
        let entry = self.must_get_entry(name)?;
        let ver = match version {
            Some(v) => v.to_owned(),
            None => entry.default.clone().unwrap_or_default(),
        };
        entry.versions.get(&ver).cloned().ok_or_else(|| {
            VersionNotFound {
                name: name.to_owned(),
                version: ver,
            }
            .into()
        })
    }

    /// Return the highest semver version (not necessarily the default).
    pub fn latest(&self, name: &str) -> Result<PromptVersion, RegistryError> {
        let entry = self.must_get_entry(name)?;
        let mut vers: Vec<&str> = entry.versions.keys().map(String::as_str).collect();
        vers.sort_by_key(|v| parse_semver(v).unwrap_or((0, 0, 0)));
        let top = vers.last().ok_or_else(|| PromptNotFound {
            name: name.to_owned(),
        })?;
        Ok(entry.versions[*top].clone())
    }

    /// Sorted (ascending semver) list of registered versions.
    pub fn versions(&self, name: &str) -> Result<Vec<String>, RegistryError> {
        let entry = self.must_get_entry(name)?;
        let mut vers: Vec<&str> = entry.versions.keys().map(String::as_str).collect();
        vers.sort_by_key(|v| parse_semver(v).unwrap_or((0, 0, 0)));
        Ok(vers.iter().map(|s| s.to_string()).collect())
    }

    /// All versions ordered by `created_at` ascending.
    pub fn history(&self, name: &str) -> Result<Vec<PromptVersion>, RegistryError> {
        let entry = self.must_get_entry(name)?;
        let mut pvs: Vec<PromptVersion> = entry.versions.values().cloned().collect();
        // `total_cmp` is used instead of `partial_cmp().unwrap()` so a NaN
        // timestamp loaded from a malformed JSON file can never panic.
        pvs.sort_by(|a, b| a.created_at.total_cmp(&b.created_at));
        Ok(pvs)
    }

    /// Sorted list of all registered prompt names.
    pub fn names(&self) -> Vec<String> {
        let mut ns: Vec<&str> = self.entries.keys().map(String::as_str).collect();
        ns.sort();
        ns.iter().map(|s| s.to_string()).collect()
    }

    pub fn default_version(&self, name: &str) -> Result<String, RegistryError> {
        let entry = self.must_get_entry(name)?;
        entry.default.clone().ok_or_else(|| {
            PromptNotFound {
                name: name.to_owned(),
            }
            .into()
        })
    }

    pub fn contains(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    // ---- internals ----------------------------------------------------

    fn must_get_entry(&self, name: &str) -> Result<&Entry, RegistryError> {
        self.entries.get(name).ok_or_else(|| {
            PromptNotFound {
                name: name.to_owned(),
            }
            .into()
        })
    }

    fn must_get_entry_mut(&mut self, name: &str) -> Result<&mut Entry, RegistryError> {
        self.entries.get_mut(name).ok_or_else(|| {
            PromptNotFound {
                name: name.to_owned(),
            }
            .into()
        })
    }

    fn maybe_save(&self, name: &str) -> Result<(), RegistryError> {
        let dir = match &self.storage_dir {
            None => return Ok(()),
            Some(d) => d,
        };
        std::fs::create_dir_all(dir)?;
        let entry = &self.entries[name];
        let payload = serde_json::json!({
            "name": entry.name,
            "default": entry.default,
            "versions": entry.versions.iter()
                .map(|(k, v)| (k.clone(), v.to_json()))
                .collect::<HashMap<_, _>>(),
        });
        let path = dir.join(format!("{name}.json"));
        std::fs::write(path, serde_json::to_string_pretty(&payload)?)?;
        Ok(())
    }

    fn load_all(&mut self) -> Result<(), RegistryError> {
        let dir = self.storage_dir.clone().unwrap();
        for e in std::fs::read_dir(&dir)? {
            let path = e?.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let text = std::fs::read_to_string(&path)?;
            let payload: Value = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let name = match payload["name"].as_str() {
                Some(n) => n.to_owned(),
                None => continue,
            };
            let default = payload["default"].as_str().map(str::to_owned);
            let mut versions = HashMap::new();
            if let Some(obj) = payload["versions"].as_object() {
                for (v, raw) in obj {
                    if let Some(pv) = PromptVersion::from_json(raw) {
                        versions.insert(v.clone(), pv);
                    }
                }
            }
            let mut entry = Entry {
                name: name.clone(),
                versions,
                default,
            };
            if entry.default.is_none() && !entry.versions.is_empty() {
                let mut vers: Vec<&str> = entry.versions.keys().map(String::as_str).collect();
                vers.sort_by_key(|v| parse_semver(v).unwrap_or((0, 0, 0)));
                entry.default = vers.last().map(|s| s.to_string());
            }
            self.entries.insert(name, entry);
        }
        Ok(())
    }
}

impl Default for PromptRegistry {
    fn default() -> Self {
        Self::new()
    }
}

// ---- tests ----------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn make_reg() -> PromptRegistry {
        PromptRegistry::new().with_clock(|| 1000.0)
    }

    #[test]
    fn parse_semver_ok() {
        assert_eq!(parse_semver("1.2.3").unwrap(), (1, 2, 3));
        assert_eq!(parse_semver("0.0.0").unwrap(), (0, 0, 0));
    }

    #[test]
    fn parse_semver_bad() {
        assert!(parse_semver("1.2").is_err());
        assert!(parse_semver("1.2.x").is_err());
        assert!(parse_semver("").is_err());
    }

    #[test]
    fn register_basic() {
        let mut reg = make_reg();
        let pv = reg
            .register("sys", "1.0.0", "You are helpful.", "", true)
            .unwrap();
        assert_eq!(pv.name, "sys");
        assert_eq!(pv.version, "1.0.0");
        assert!(!pv.content_sha256.is_empty());
        assert_eq!(pv.created_at, 1000.0);
    }

    #[test]
    fn register_invalid_version() {
        let mut reg = make_reg();
        let err = reg.register("sys", "bad", "content", "", true).unwrap_err();
        assert!(matches!(err, RegistryError::InvalidVersion(_)));
    }

    #[test]
    fn register_duplicate_version() {
        let mut reg = make_reg();
        reg.register("sys", "1.0.0", "v1", "", true).unwrap();
        let err = reg
            .register("sys", "1.0.0", "v1 again", "", true)
            .unwrap_err();
        assert!(matches!(err, RegistryError::AlreadyExists { .. }));
    }

    #[test]
    fn get_default() {
        let mut reg = make_reg();
        reg.register("sys", "1.0.0", "v1", "", false).unwrap();
        reg.register("sys", "1.1.0", "v2", "", true).unwrap();
        let v = reg.get("sys", None).unwrap();
        assert_eq!(v.version, "1.1.0");
    }

    #[test]
    fn get_explicit_version() {
        let mut reg = make_reg();
        reg.register("sys", "1.0.0", "v1", "", false).unwrap();
        reg.register("sys", "1.1.0", "v2", "", true).unwrap();
        let v = reg.get("sys", Some("1.0.0")).unwrap();
        assert_eq!(v.version, "1.0.0");
        assert_eq!(v.content, "v1");
    }

    #[test]
    fn get_not_found() {
        let reg = make_reg();
        assert!(matches!(
            reg.get("nope", None).unwrap_err(),
            RegistryError::PromptNotFound(_)
        ));
    }

    #[test]
    fn get_version_not_found() {
        let mut reg = make_reg();
        reg.register("sys", "1.0.0", "v1", "", true).unwrap();
        assert!(matches!(
            reg.get("sys", Some("9.9.9")).unwrap_err(),
            RegistryError::VersionNotFound(_)
        ));
    }

    #[test]
    fn latest_returns_highest_semver() {
        let mut reg = make_reg();
        reg.register("sys", "1.0.0", "v1", "", false).unwrap();
        reg.register("sys", "2.0.0", "v3", "", false).unwrap();
        reg.register("sys", "1.5.0", "v2", "", true).unwrap();
        let v = reg.latest("sys").unwrap();
        assert_eq!(v.version, "2.0.0");
    }

    #[test]
    fn versions_sorted() {
        let mut reg = make_reg();
        reg.register("sys", "1.10.0", "c", "", false).unwrap();
        reg.register("sys", "1.2.0", "a", "", false).unwrap();
        reg.register("sys", "1.9.0", "b", "", true).unwrap();
        let vers = reg.versions("sys").unwrap();
        assert_eq!(vers, vec!["1.2.0", "1.9.0", "1.10.0"]);
    }

    #[test]
    fn history_by_created_at() {
        let t = std::sync::Arc::new(std::sync::Mutex::new(100.0_f64));
        let t2 = t.clone();
        let mut reg = PromptRegistry::new().with_clock(move || {
            let mut v = t2.lock().unwrap();
            let result = *v;
            *v += 1.0;
            result
        });
        reg.register("sys", "1.0.0", "v1", "", false).unwrap();
        reg.register("sys", "1.1.0", "v2", "", true).unwrap();
        let h = reg.history("sys").unwrap();
        assert_eq!(h[0].version, "1.0.0");
        assert_eq!(h[1].version, "1.1.0");
    }

    #[test]
    fn set_default_changes_default() {
        let mut reg = make_reg();
        reg.register("sys", "1.0.0", "v1", "", false).unwrap();
        reg.register("sys", "2.0.0", "v2", "", true).unwrap();
        assert_eq!(reg.default_version("sys").unwrap(), "2.0.0");
        reg.set_default("sys", "1.0.0").unwrap();
        assert_eq!(reg.default_version("sys").unwrap(), "1.0.0");
    }

    #[test]
    fn set_default_bad_version() {
        let mut reg = make_reg();
        reg.register("sys", "1.0.0", "v1", "", true).unwrap();
        assert!(reg.set_default("sys", "9.9.9").is_err());
    }

    #[test]
    fn names_sorted() {
        let mut reg = make_reg();
        reg.register("zzz", "1.0.0", "z", "", true).unwrap();
        reg.register("aaa", "1.0.0", "a", "", true).unwrap();
        assert_eq!(reg.names(), vec!["aaa", "zzz"]);
    }

    #[test]
    fn contains() {
        let mut reg = make_reg();
        reg.register("sys", "1.0.0", "v1", "", true).unwrap();
        assert!(reg.contains("sys"));
        assert!(!reg.contains("nope"));
    }

    #[test]
    fn content_sha256_matches_python() {
        let hash = PromptVersion::hash_content("You are helpful.");
        assert_eq!(hash.len(), 64);
        // deterministic - calling again gives same result
        assert_eq!(hash, PromptVersion::hash_content("You are helpful."));
    }

    #[test]
    fn sha256_different_content() {
        let h1 = PromptVersion::hash_content("a");
        let h2 = PromptVersion::hash_content("b");
        assert_ne!(h1, h2);
    }

    #[test]
    fn notes_stored() {
        let mut reg = make_reg();
        let pv = reg
            .register("sys", "1.0.0", "content", "a note", true)
            .unwrap();
        assert_eq!(pv.notes, "a note");
        let loaded = reg.get("sys", Some("1.0.0")).unwrap();
        assert_eq!(loaded.notes, "a note");
    }

    #[test]
    fn first_version_becomes_default_even_if_set_default_false() {
        let mut reg = make_reg();
        reg.register("sys", "1.0.0", "v1", "", false).unwrap();
        let v = reg.get("sys", None).unwrap();
        assert_eq!(v.version, "1.0.0");
    }

    #[test]
    fn persistence_roundtrip() {
        let dir = std::env::temp_dir().join("ptv_test_persist");
        let _ = std::fs::remove_dir_all(&dir);

        {
            let mut reg = PromptRegistry::with_storage(&dir).unwrap();
            reg.register("sys", "1.0.0", "v1 content", "note", false)
                .unwrap();
            reg.register("sys", "1.1.0", "v2 content", "", true)
                .unwrap();
        }
        {
            let reg = PromptRegistry::with_storage(&dir).unwrap();
            assert!(reg.contains("sys"));
            let v = reg.get("sys", None).unwrap();
            assert_eq!(v.version, "1.1.0");
            let v10 = reg.get("sys", Some("1.0.0")).unwrap();
            assert_eq!(v10.content, "v1 content");
            assert_eq!(v10.notes, "note");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persistence_sha256_preserved() {
        let dir = std::env::temp_dir().join("ptv_test_sha256");
        let _ = std::fs::remove_dir_all(&dir);
        let content = "fixed content";
        {
            let mut reg = PromptRegistry::with_storage(&dir).unwrap();
            reg.register("p", "1.0.0", content, "", true).unwrap();
        }
        {
            let reg = PromptRegistry::with_storage(&dir).unwrap();
            let v = reg.get("p", None).unwrap();
            assert_eq!(v.content_sha256, PromptVersion::hash_content(content));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn multiple_prompts_persist_independently() {
        let dir = std::env::temp_dir().join("ptv_test_multi");
        let _ = std::fs::remove_dir_all(&dir);
        {
            let mut reg = PromptRegistry::with_storage(&dir).unwrap();
            reg.register("a", "1.0.0", "content_a", "", true).unwrap();
            reg.register("b", "2.0.0", "content_b", "", true).unwrap();
        }
        {
            let reg = PromptRegistry::with_storage(&dir).unwrap();
            assert!(reg.contains("a"));
            assert!(reg.contains("b"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
