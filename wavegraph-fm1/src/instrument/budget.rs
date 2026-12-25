//! Storage shared by both rack routings. The build checks the WGL graph
//! against these limits before the device reserves its fixed tables.

/// Nine native calls and up to two master gain instructions.
pub(crate) const OPS: usize = 11;
/// The inserts and master each read eight mono signals.
pub(crate) const PORTS: usize = 8;
/// Four pairs of channel signals, six insert outputs, three mixer
/// outputs, and two effect returns precede the master.
pub(crate) const MASTER_BUS: usize = 4 * 2 + 6 + 3 + 2;
/// Two master outputs and their optional half-gain copies.
pub(crate) const BUS_COUNT: usize = MASTER_BUS + 4;
