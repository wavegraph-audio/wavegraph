//! Compile one mapping per brand/model file. No parser runs on the device.
#![forbid(unsafe_code)]

#[path = "build/mapping.rs"]
mod mapping;

use std::{env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn core::error::Error>> {
    println!("cargo:rerun-if-changed=mappings");
    let mut paths = Vec::new();
    for brand in fs::read_dir("mappings")? {
        let brand = brand?;
        if brand.file_type()?.is_dir() {
            for file in fs::read_dir(brand.path())? {
                let path = file?.path();
                if path.extension().is_some_and(|ext| ext == "toml") {
                    paths.push(path);
                }
            }
        }
    }
    paths.sort();
    let mut registry = mapping::Registry::default();
    for path in paths {
        let name = path.display();
        let source = fs::read_to_string(&path).map_err(|err| format!("{name}: {err}"))?;
        registry
            .add(&path, &source)
            .map_err(|err| format!("{name}: {err}"))?;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing OUT_DIR")?);
    fs::write(out.join("mappings.rs"), registry.finish()?)?;
    Ok(())
}
