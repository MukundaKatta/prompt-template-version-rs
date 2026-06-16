//! A runnable end-to-end tour of the registry.
//!
//! Run with:
//!
//! ```sh
//! cargo run --example basic
//! ```

use prompt_template_version::PromptRegistry;

fn main() {
    let mut reg = PromptRegistry::new();

    // Register two versions of a system prompt. The `set_default` flag on the
    // second call promotes 1.1.0 to be the default.
    reg.register(
        "assistant",
        "1.0.0",
        "You are a helpful assistant.",
        "initial",
        false,
    )
    .expect("register 1.0.0");
    reg.register(
        "assistant",
        "1.1.0",
        "You are a helpful assistant. Be concise.",
        "tightened tone",
        true,
    )
    .expect("register 1.1.0");

    // The default version is what `get(name, None)` returns.
    let default = reg.get("assistant", None).expect("get default");
    println!("default version : {}", default.version);
    println!("content         : {}", default.content);
    println!("sha-256         : {}", default.content_sha256);

    // Pin a specific version for a reproducible run or a rollback.
    let pinned = reg.get("assistant", Some("1.0.0")).expect("get 1.0.0");
    println!("\npinned 1.0.0    : {}", pinned.content);

    // The highest semver version, regardless of which one is the default.
    let latest = reg.latest("assistant").expect("latest");
    println!("latest semver   : {}", latest.version);

    // All registered versions, ascending by semver.
    println!("all versions    : {:?}", reg.versions("assistant").unwrap());

    // Roll the default back to 1.0.0.
    reg.set_default("assistant", "1.0.0").expect("set_default");
    println!(
        "default after rollback: {}",
        reg.default_version("assistant").unwrap()
    );

    // Full history in registration order.
    println!("\nhistory:");
    for v in reg.history("assistant").expect("history") {
        println!("  {} (notes: {:?})", v.version, v.notes);
    }
}
