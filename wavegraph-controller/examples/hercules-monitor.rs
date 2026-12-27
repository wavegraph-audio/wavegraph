//! Retain the original command as an alias for the multi-controller monitor.

#[path = "controller-monitor.rs"]
mod monitor;

fn main() -> Result<(), Box<dyn core::error::Error>> {
    monitor::main()
}
