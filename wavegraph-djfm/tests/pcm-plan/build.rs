//! Keep the proof independent of the board, USB stack, and codec crates.
//! Compile the player's planning methods on the smaller types in src/lib.rs.
//! include_str! keeps source edits visible to Cargo. Fail the build on a
//! missing or ambiguous item instead of checking an outdated copy.
use std::{env, fs, path::PathBuf};

fn item(source: &str, start: &str, end: &str) -> String {
    let (_, rest) = source
        .split_once(start)
        .unwrap_or_else(|| panic!("missing {start}"));
    assert!(!rest.contains(start), "ambiguous {start}");
    let (body, _) = rest
        .split_once(end)
        .unwrap_or_else(|| panic!("unterminated {start}"));
    format!("{start}{body}{end}\n")
}

// In rustfmt output the closing brace of a method has exactly one
// indentation level. Discard its visibility, retaining parameter attributes.
fn methods(source: &str, names: &[&str]) -> String {
    names
        .iter()
        .map(|name| item(source, &format!("fn {name}("), "\n    }"))
        .collect()
}

fn main() {
    let player = include_str!("../../src/stream.rs");
    let disk = include_str!("../../src/browser/reconnect.rs");
    let medium = include_str!("../../src/browser/medium.rs");
    let source = format!(
        "mod stream {{ #[derive(Clone, Copy)] {} {} }}
         {}
         impl ReadBuffer {{ {} }}
         impl Medium {{ {} }}
         impl Server {{ {} }}",
        item(player, "pub(crate) struct PcmDemand {", "\n}"),
        item(player, "impl PcmDemand {", "\n}"),
        item(disk, "const BURST_LIMIT:", ";"),
        methods(disk, &["continuation"]),
        methods(
            medium,
            &["identifiable", "may_prefetch", "same_cluster", "may_pair"]
        ),
        methods(disk, &["singles_only", "burst_page", "ahead"]),
    );
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    fs::write(out.join("planner.rs"), source).expect("write projected planner");
}
