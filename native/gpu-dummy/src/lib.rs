//! Dependency-free policy for the experimental BrowserPane Xorg DDX: bounded
//! geometry, the synthetic Present clock and its opt-in pacing, frame-lease
//! slots, mode validation and the lease wire format. This crate contains no
//! `unsafe` and no Xorg types; the `driver/` crate is the only code that calls
//! Xorg, on its single event-loop thread, and uses this API directly.

#![forbid(unsafe_code)]

pub mod clock;
pub mod geometry;
pub mod lease;
pub mod lease_wire;
pub mod pacing;
pub mod policy;

#[cfg(test)]
mod lease_tests;

#[cfg(test)]
mod lease_wire_tests;

#[cfg(test)]
mod pacing_sim_tests;

#[cfg(test)]
mod pacing_tests;

#[cfg(test)]
mod policy_tests;

#[cfg(test)]
mod tests;
