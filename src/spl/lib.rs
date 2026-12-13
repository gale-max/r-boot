//! Allocation-free SPL library. The ddr crate name is kept for existing BSPs.
#![no_std]
pub mod boot;
#[path = "../drivers/ram/mod.rs"]
mod controller;
#[path = "../dm/early.rs"]
pub mod early;
#[path = "../fdt.rs"]
pub mod fdt;
pub mod handoff;
#[path = "../dm/ram.rs"]
mod ram;
#[path = "load.rs"]
pub mod spl;
pub use controller::*;
