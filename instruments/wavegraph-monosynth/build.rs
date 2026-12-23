//! Bind the single voice to its WGL controls.

fn main() -> std::io::Result<()> {
    wavegraph_voices::build::subtractive_bindings()
}
