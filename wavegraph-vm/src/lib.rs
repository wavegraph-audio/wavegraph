#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

pub use wavegraph_core::{Dsp, Event, Port, Process, ProcessContext};

pub mod bytecode;
#[cfg(feature = "async")]
pub mod control;

pub use bytecode::{DecodeError, Error, Op, Patch, Program, Resources, VERSION, verify};
