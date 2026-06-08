//! Integration tests that drive the public API exactly as a downstream
//! consumer would. These complement the unit tests in `src/lib.rs` and focus on
//! end-to-end behaviour, edge cases, and persistence round-trips.

use prompt_template_version::{parse_semver, PromptRegistry, PromptVersion, RegistryError};

/// A registry with a fixed clock so `created_at` is deterministic.
fn reg() -> PromptRegistry {
    PromptRegistry::new().with_clock(|| 1234.0)
}

/// A unique temp directory for persistence tests so parallel test runs do not
/// stomp on each other.
fn temp_dir(tag: &str) -> std::path::PathBuf {
    let unique = format!(
        "ptv_it_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    std::env::temp_dir().join(unique)
}

#[test]
fn register_and_get_default() {
    let mut r = reg();
    r.register("sys", "1.0.0", "be helpful", "first", true)
        .unwrap();
    let v = r.get("sys", None).unwrap();
    assert_eq!(v.name, "sys");
    assert_eq!(v.version, "1.0.0");
    assert_eq!(v.content, "be helpful");
    assert_eq!(v.notes, "first");
    assert_eq!(v.created_at, 1234.0);
    assert_eq!(v.content_sha256.len(), 64);
}

#[test]
fn content_sha256_is_known_value() {
    // SHA-256 of the empty string is a well-known constant; this pins the
    // hashing behaviour so a regression in `hash_content` is caught.
    assert_eq!(
        PromptVersion::hash_content(""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    // SHA-256 of "abc".
    assert_eq!(
        PromptVersion::hash_content("abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn first_registration_is_default_even_when_flag_false() {
    let mut r = reg();
    r.register("p", "2.3.4", "content", "", false).unwrap();
    assert_eq!(r.default_version("p").unwrap(), "2.3.4");
}

#[test]
fn set_default_does_not_change_latest() {
    let mut r = reg();
    r.register("p", "1.0.0", "a", "", false).unwrap();
    r.register("p", "1.2.0", "b", "", false).unwrap();
    r.register("p", "1.1.0", "c", "", false).unwrap();
    r.set_default("p", "1.0.0").unwrap();
    assert_eq!(r.default_version("p").unwrap(), "1.0.0");
    // `latest` is independent of the default and reflects highest semver.
    assert_eq!(r.latest("p").unwrap().version, "1.2.0");
    // `get(None)` follows the default, not the latest.
    assert_eq!(r.get("p", None).unwrap().version, "1.0.0");
}

#[test]
fn versions_sorts_numerically_not_lexicographically() {
    let mut r = reg();
    for v in ["1.0.0", "1.10.0", "1.2.0", "2.0.0", "1.9.0"] {
        r.register("p", v, "x", "", false).unwrap();
    }
    assert_eq!(
        r.versions("p").unwrap(),
        vec!["1.0.0", "1.2.0", "1.9.0", "1.10.0", "2.0.0"]
    );
}

#[test]
fn duplicate_registration_is_rejected_and_preserves_original() {
    let mut r = reg();
    r.register("p", "1.0.0", "original", "", true).unwrap();
    let err = r
        .register("p", "1.0.0", "overwrite attempt", "", true)
        .unwrap_err();
    assert!(matches!(err, RegistryError::AlreadyExists { .. }));
    // The original content must be untouched.
    assert_eq!(r.get("p", Some("1.0.0")).unwrap().content, "original");
}

#[test]
fn invalid_versions_are_rejected() {
    let mut r = reg();
    for bad in ["1", "1.2", "1.2.3.4", "v1.0.0", "1.0.0-rc1", "", "a.b.c"] {
        let err = r.register("p", bad, "x", "", true).unwrap_err();
        assert!(
            matches!(err, RegistryError::InvalidVersion(_)),
            "expected InvalidVersion for {bad:?}"
        );
    }
    // None of the bad registrations should have created the prompt.
    assert!(!r.contains("p"));
}

#[test]
fn unknown_prompt_and_version_errors() {
    let mut r = reg();
    assert!(matches!(
        r.get("missing", None).unwrap_err(),
        RegistryError::PromptNotFound(_)
    ));
    assert!(matches!(
        r.latest("missing").unwrap_err(),
        RegistryError::PromptNotFound(_)
    ));
    assert!(matches!(
        r.set_default("missing", "1.0.0").unwrap_err(),
        RegistryError::PromptNotFound(_)
    ));

    r.register("p", "1.0.0", "x", "", true).unwrap();
    assert!(matches!(
        r.get("p", Some("9.9.9")).unwrap_err(),
        RegistryError::VersionNotFound(_)
    ));
    assert!(matches!(
        r.set_default("p", "9.9.9").unwrap_err(),
        RegistryError::VersionNotFound(_)
    ));
}

#[test]
fn names_are_sorted_and_contains_reflects_state() {
    let mut r = reg();
    assert!(r.names().is_empty());
    r.register("gamma", "1.0.0", "x", "", true).unwrap();
    r.register("alpha", "1.0.0", "x", "", true).unwrap();
    r.register("beta", "1.0.0", "x", "", true).unwrap();
    assert_eq!(r.names(), vec!["alpha", "beta", "gamma"]);
    assert!(r.contains("alpha"));
    assert!(!r.contains("delta"));
}

#[test]
fn history_is_ordered_by_registration_time() {
    // A monotonically increasing clock so registration order is well defined
    // regardless of the order versions sort in.
    let counter = std::sync::Arc::new(std::sync::Mutex::new(0.0_f64));
    let c = counter.clone();
    let mut r = PromptRegistry::new().with_clock(move || {
        let mut v = c.lock().unwrap();
        *v += 1.0;
        *v
    });
    // Register out of semver order; history must follow time, not semver.
    r.register("p", "2.0.0", "second-registered", "", false)
        .unwrap();
    r.register("p", "1.0.0", "first-in-semver", "", false)
        .unwrap();
    let h = r.history("p").unwrap();
    assert_eq!(h.len(), 2);
    assert_eq!(h[0].version, "2.0.0");
    assert_eq!(h[1].version, "1.0.0");
    assert!(h[0].created_at < h[1].created_at);
}

#[test]
fn parse_semver_round_trips() {
    assert_eq!(parse_semver("0.0.0").unwrap(), (0, 0, 0));
    assert_eq!(parse_semver("10.20.30").unwrap(), (10, 20, 30));
    assert!(parse_semver("1.2").is_err());
    assert!(parse_semver("x.y.z").is_err());
}

#[test]
fn persistence_round_trip_preserves_everything() {
    let dir = temp_dir("roundtrip");
    let _ = std::fs::remove_dir_all(&dir);

    let sha;
    {
        let mut r = PromptRegistry::with_storage(&dir)
            .unwrap()
            .with_clock(|| 42.0);
        r.register("sys", "1.0.0", "v1", "note one", false).unwrap();
        let v2 = r.register("sys", "1.1.0", "v2", "note two", true).unwrap();
        sha = v2.content_sha256.clone();
    }

    // A brand-new registry pointed at the same dir must rebuild identical state.
    {
        let r = PromptRegistry::with_storage(&dir).unwrap();
        assert!(r.contains("sys"));
        assert_eq!(r.versions("sys").unwrap(), vec!["1.0.0", "1.1.0"]);
        assert_eq!(r.default_version("sys").unwrap(), "1.1.0");

        let v1 = r.get("sys", Some("1.0.0")).unwrap();
        assert_eq!(v1.content, "v1");
        assert_eq!(v1.notes, "note one");
        assert_eq!(v1.created_at, 42.0);

        let def = r.get("sys", None).unwrap();
        assert_eq!(def.version, "1.1.0");
        assert_eq!(def.content_sha256, sha);
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn persistence_picks_up_set_default_changes() {
    let dir = temp_dir("setdefault");
    let _ = std::fs::remove_dir_all(&dir);

    {
        let mut r = PromptRegistry::with_storage(&dir).unwrap();
        r.register("p", "1.0.0", "a", "", true).unwrap();
        r.register("p", "2.0.0", "b", "", true).unwrap();
        r.set_default("p", "1.0.0").unwrap();
    }
    {
        let r = PromptRegistry::with_storage(&dir).unwrap();
        assert_eq!(r.default_version("p").unwrap(), "1.0.0");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn empty_storage_dir_starts_empty() {
    let dir = temp_dir("empty");
    let _ = std::fs::remove_dir_all(&dir);
    let r = PromptRegistry::with_storage(&dir).unwrap();
    assert!(r.names().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
