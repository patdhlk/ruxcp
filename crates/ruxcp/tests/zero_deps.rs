//! Mechanical guard for the zero-dependency guarantee (ADR_0006,
//! ADR_0007): `ruxcp-core` and `ruxcp-a2l` must keep a literally
//! empty `[dependencies]` section. Their manifests carry that rule
//! only as a comment; this test makes a landed dependency fail the
//! build. It lives in the facade (which already depends on both
//! crates) so the guarded crates themselves stay dependency-free.
//!
//! The scan is hand-rolled on purpose — pulling in a TOML crate to
//! assert zero dependencies would be its own punchline.

use std::path::Path;

/// Collects every `key = value` entry declared inside the manifest's
/// `[dependencies]` section, tolerant of comments and whitespace.
/// Section headers that smuggle dependencies in through other doors
/// (`[dependencies.foo]`, `[target.'cfg(..)'.dependencies]`) are
/// reported as entries too.
fn dependency_entries(manifest: &str) -> Vec<String> {
    let mut in_deps = false;
    let mut entries = Vec::new();
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_deps = line == "[dependencies]";
            if line.starts_with("[dependencies.") || line.ends_with(".dependencies]") {
                entries.push(line.to_string());
            }
            continue;
        }
        if !in_deps || line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.contains('=') {
            entries.push(line.to_string());
        }
    }
    entries
}

fn assert_empty_dependencies(crate_dir: &str) {
    let manifest_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(crate_dir)
        .join("Cargo.toml");
    let manifest = std::fs::read_to_string(&manifest_path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", manifest_path.display()));
    let entries = dependency_entries(&manifest);
    assert!(
        entries.is_empty(),
        "{crate_dir} must keep an empty [dependencies] section \
         (ADR_0006/ADR_0007), but its manifest declares: {entries:#?}"
    );
}

#[test]
fn ruxcp_core_has_zero_dependencies() {
    assert_empty_dependencies("ruxcp-core");
}

#[test]
fn ruxcp_a2l_has_zero_dependencies() {
    assert_empty_dependencies("ruxcp-a2l");
}
