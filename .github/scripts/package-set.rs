//! Print the workspace packages needed to stage a crate in Cargo's local registry.

use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    error::Error,
    io,
};

fn main() -> Result<(), Box<dyn Error>> {
    let root = env::args()
        .nth(1)
        .ok_or("expected a workspace package name")?;
    let input = io::read_to_string(io::stdin())?;
    let mut graph = BTreeMap::new();
    let mut root_manifest = None;

    // Each row names a package, its manifest, and its dependency manifests.
    // Manifest paths distinguish a renamed dependency from a different source.
    for line in input.lines() {
        let mut fields = line.split('\t');
        let name = fields.next().ok_or("missing package name")?;
        let manifest = fields.next().ok_or("missing manifest path")?;
        if name == root {
            root_manifest = Some(manifest);
        }
        graph.insert(manifest, (name, fields.collect::<Vec<_>>()));
    }

    let mut pending = vec![root_manifest.ok_or("unknown workspace package")?];
    let mut selected = BTreeSet::new();
    while let Some(manifest) = pending.pop() {
        if let Some((name, dependencies)) = graph.get(manifest)
            && selected.insert(*name)
        {
            pending.extend(dependencies.iter().copied());
        }
    }
    for name in selected {
        println!("{name}");
    }
    Ok(())
}
