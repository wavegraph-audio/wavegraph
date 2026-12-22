//! Bind the 909's WGL note and signal outlets to the same Rust voices.

mod patch;

fn main() -> std::io::Result<()> {
    wavegraph_compiler::build::instrument_bindings("tr909.wg", patch::compile, patch::bind)
}
