//! Bind the 808's WGL message and signal outlets to the same Rust voices.

mod patch;

fn main() -> std::io::Result<()> {
    wavegraph_compiler::build::module_bindings("tr808.wg", patch::schedule, patch::bind)
}
