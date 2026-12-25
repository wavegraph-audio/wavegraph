#![no_std]
#![cfg_attr(not(feature = "ffi"), forbid(unsafe_code))]
#![cfg_attr(feature = "ffi", deny(unsafe_code))]
#![deny(unsafe_op_in_unsafe_fn)]
#![doc = include_str!("../README.md")]

#[cfg(feature = "std")]
extern crate std;

pub use wavegraph_core::{Event, Op, Port, Process, ProcessContext, Tuning, midi};

pub mod bytecode;
#[cfg(feature = "async")]
pub use wavegraph_vm::control;
pub mod dsp;
#[cfg(feature = "ffi")]
#[allow(unsafe_code)]
pub mod ffi;
#[cfg(target_has_atomic = "ptr")]
pub mod mailbox;
