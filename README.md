# prompt-template-version

A semver-pinned registry for LLM system prompts, written in Rust.

Pin your prompts by version so you can A/B test prompt changes, roll back
regressions, and know exactly which prompt a past trace ran against. Each
registered version is content-addressed with a SHA-256 hash, so identical
content is verifiable across runs and machines. Persistence to JSON files is
optional.

## Features

- **Semver versioning** — register prompts as `MAJOR.MINOR.PATCH` and look them
  up by exact version, by the configured default, or by highest semver.
- **Content hashing** — every version stores a lowercase hex SHA-256 of its
  content so you can detect drift and verify reproducibility.
- **Default + history** — promote any version to the default, list versions in
  ascending semver order, or walk the full history by registration time.
- **Optional JSON persistence** — back the registry with a directory of
  per-prompt JSON files that load automatically on startup.
- **Injectable clock** — override the timestamp source for deterministic tests.

## Installation

Add the crate to your `Cargo.toml`:

```toml
[dependencies]
prompt-template-version = "0.1"
```

Or from the command line:

```sh
cargo add prompt-template-version
```

## Usage

```rust
use prompt_template_version::PromptRegistry;

let mut reg = PromptRegistry::new();

// Register two versions of a prompt named "sys".
reg.register("sys", "1.0.0", "You are a helpful assistant.", "", false).unwrap();
reg.register("sys", "1.1.0", "You are a helpful assistant. Be concise.", "", true).unwrap();

// Look up the default version (1.1.0, because set_default was true).
let v = reg.get("sys", None).unwrap();
assert_eq!(v.version, "1.1.0");
assert!(!v.content_sha256.is_empty());

// Pin a specific version for a reproducible run / rollback.
let v10 = reg.get("sys", Some("1.0.0")).unwrap();
assert_eq!(v10.version, "1.0.0");

// List versions in ascending semver order.
let versions = reg.versions("sys").unwrap();
assert_eq!(versions, vec!["1.0.0", "1.1.0"]);
```

### Persisting to disk

```rust
use prompt_template_version::PromptRegistry;

// Reads any existing prompt JSON files in the directory on construction,
// and writes back on every register / set_default.
let mut reg = PromptRegistry::with_storage("./prompts").unwrap();
reg.register("sys", "1.0.0", "You are a helpful assistant.", "initial", true).unwrap();
```

## API overview

- `PromptRegistry::new()` — in-memory registry, no persistence.
- `PromptRegistry::with_storage(dir)` — JSON-file-backed registry; existing
  files load immediately.
- `register(name, version, content, notes, set_default)` — add a new version.
- `get(name, version)` — fetch a specific version, or the default when `None`.
- `latest(name)` — fetch the highest semver version.
- `set_default(name, version)` / `default_version(name)` — manage the default.
- `versions(name)` — versions sorted ascending by semver.
- `history(name)` — versions ordered by registration time.
- `names()` / `contains(name)` — inspect registered prompts.

## Tech stack

- **Rust** (edition 2021)
- [`serde_json`](https://crates.io/crates/serde_json) for JSON persistence
- [`sha2`](https://crates.io/crates/sha2) for content hashing

## Development

```sh
cargo build
cargo test
```

## License

Licensed under the MIT License. See the `license` field in `Cargo.toml`.
