//! Bind the 909's WGL note and signal outlets to the same Rust voices.

mod patch;

fn main() -> std::io::Result<()> {
    wavegraph_compiler::build::module_bindings("tr909.wg", patch::schedule, patch::bind)
}
