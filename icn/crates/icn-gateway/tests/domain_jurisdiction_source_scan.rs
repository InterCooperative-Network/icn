//! Source guard: governance-originated Commons reads and writes address a
//! domain's jurisdiction only through `DomainJurisdiction`, which is the
//! domain id byte for byte. None of the routed paths may re-spell a
//! jurisdiction with a prefix convention, strip one, or parse one.
//!
//! Scanned (production code only; a trailing `#[cfg(test)]` module is cut):
//! - `icn-gateway/src/domain_jurisdiction.rs`: the governance-side routing;
//! - `icn-gateway/src/server.rs`: the member-standing checker and the
//!   FreezeMember / UnfreezeMember Commons side effects;
//! - `icn-governance/src/domain.rs`: the correspondence type itself.

use std::path::{Path, PathBuf};

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn production_source(path: &Path) -> String {
    let src = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    match src.find("\n#[cfg(test)]\nmod tests") {
        Some(i) => src[..i].to_string(),
        None => src,
    }
}

/// Patterns that re-spell or parse a jurisdiction. Assembled so this file does
/// not itself match a naive grep for them.
fn respelling_patterns() -> Vec<String> {
    vec![
        ["format!(\"", "coop:"].concat(),
        ["strip_prefix(\"", "coop:\")"].concat(),
        ["jurisdiction_", "type()"].concat(),
    ]
}

fn assert_absent(label: &str, src: &str, patterns: &[String]) {
    for p in patterns {
        let hits: Vec<usize> = src
            .lines()
            .enumerate()
            .filter(|(_, l)| l.contains(p.as_str()))
            .map(|(n, _)| n + 1)
            .collect();
        assert!(
            hits.is_empty(),
            "{label}: forbidden `{p}` in an authority path at line(s) {hits:?}"
        );
    }
}

#[test]
fn routing_module_never_respells_or_parses_a_jurisdiction() {
    let src = production_source(&crate_dir().join("src/domain_jurisdiction.rs"));
    let mut patterns = respelling_patterns();
    // `JurisdictionId::name()` truncates at the second ':'.
    patterns.push(".name()".to_string());
    // Every jurisdiction here comes from `DomainJurisdiction`.
    patterns.push("JurisdictionId::new(".to_string());
    patterns.push("JurisdictionId(".to_string());
    patterns.push("JurisdictionId::coop(".to_string());
    assert_absent("domain_jurisdiction.rs", &src, &patterns);
    assert!(src.contains("DomainJurisdiction::resolved("));
}

#[test]
fn gateway_server_builds_no_jurisdiction_of_its_own() {
    let src = production_source(&crate_dir().join("src/server.rs"));
    let mut patterns = respelling_patterns();
    patterns.push("JurisdictionId::new(".to_string());
    patterns.push("JurisdictionId(".to_string());
    patterns.push("JurisdictionId::coop(".to_string());
    assert_absent("server.rs", &src, &patterns);

    // The governance-side sites are routed through the typed correspondence.
    assert!(
        src.contains("domain_jurisdiction::member_standing_checker("),
        "member_checker must be built by domain_jurisdiction::member_standing_checker"
    );
    assert_eq!(
        src.matches("set_domain_commons_status(").count(),
        2,
        "FreezeMember and UnfreezeMember must both use set_domain_commons_status"
    );
}

#[test]
fn correspondence_type_never_respells_or_parses_a_jurisdiction() {
    let path = crate_dir().join("../icn-governance/src/domain.rs");
    let src = production_source(&path);
    let mut patterns = respelling_patterns();
    patterns.push(".name()".to_string());
    patterns.push("JurisdictionId::coop(".to_string());
    assert_absent("icn-governance domain.rs", &src, &patterns);
    assert!(
        src.contains("pub struct DomainJurisdiction {\n    domain: GovernanceDomainId,\n}"),
        "DomainJurisdiction must keep its single private field"
    );
}
