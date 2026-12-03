//! S4-a (ADR-0094): production gateway construction has exactly one site, and it
//! sits behind the governance-evidence ingress-ordering guard.
//!
//! `init_gateway::spawn_gateway` refuses to start the gateway while a governance
//! actor is present and governance evidence initialization has not settled. A
//! second production path that constructs `icn_gateway::GatewayServer` without that
//! guard would let HTTP ingress reach governance before its evidence is ready.
//!
//! This is a source-structure test over the daemon's composition roots
//! (`icn-core/src` and `icnd/src`). Every `GatewayServer::new*` constructor call
//! there must be inside `spawn_gateway` in `supervisor/init_gateway.rs`, and after
//! the guard. A test module that constructs a gateway inside these trees would also
//! be reported. That is deliberate (fail closed): move such tests under `tests/`
//! or into `icn-gateway`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

const GUARD: &str = "handles.governance_evidence.is_none()";
const GUARDED_FN: &str = "pub async fn spawn_gateway(";

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// `(file, 1-based line)` of every non-comment `GatewayServer::new*(` call.
fn constructor_sites(roots: &[PathBuf]) -> Vec<(PathBuf, usize)> {
    let mut files = Vec::new();
    for root in roots {
        rust_files(root, &mut files);
    }
    files.sort();
    let mut sites = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for (i, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            if let Some(pos) = code.find("GatewayServer::new") {
                let rest = &code[pos + "GatewayServer::new".len()..];
                let ident_tail: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if rest[ident_tail.len()..].trim_start().starts_with('(') {
                    sites.push((file.clone(), i + 1));
                }
            }
        }
    }
    sites
}

fn line_of(text: &str, needle: &str) -> Option<usize> {
    text.lines().position(|l| l.contains(needle)).map(|i| i + 1)
}

#[test]
fn production_gateway_construction_is_single_and_guarded() {
    let core = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let roots = vec![core.join("src"), core.join("../../bins/icnd/src")];
    for root in &roots {
        assert!(
            root.is_dir(),
            "composition root missing: {}",
            root.display()
        );
    }

    let init_gateway = core.join("src/supervisor/init_gateway.rs");
    let text = std::fs::read_to_string(&init_gateway).unwrap();
    let fn_start = line_of(&text, GUARDED_FN).expect("spawn_gateway must exist");
    let guard = line_of(&text, GUARD).expect("governance-evidence guard must exist");
    assert!(
        guard > fn_start,
        "the governance-evidence guard must be inside spawn_gateway"
    );
    // End of `spawn_gateway`: the next top-level item after its start.
    let fn_end = text
        .lines()
        .enumerate()
        .skip(fn_start)
        .find(|(_, l)| {
            l.starts_with("pub ")
                || l.starts_with("fn ")
                || l.starts_with("async fn ")
                || l.starts_with("#[")
                || l.starts_with("impl")
                || l.starts_with("mod ")
        })
        .map(|(i, _)| i + 1)
        .unwrap_or(usize::MAX);

    let sites = constructor_sites(&roots);
    assert!(
        !sites.is_empty(),
        "no GatewayServer construction found; the scanner is broken"
    );
    let offending: Vec<String> = sites
        .iter()
        .filter(|(file, line)| {
            !(file.ends_with("supervisor/init_gateway.rs") && *line > guard && *line < fn_end)
        })
        .map(|(file, line)| format!("{}:{line}", file.display()))
        .collect();
    assert!(
        offending.is_empty(),
        "GatewayServer is constructed outside init_gateway::spawn_gateway's \
         governance-evidence guard (lines {guard}..{fn_end}): {offending:?}"
    );
}
