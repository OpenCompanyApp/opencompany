//! Agent Code Mode. The shared engine owns process isolation, Ruby admission,
//! and framing. Avok owns the invocation profile and the host capability boundary.

pub mod sandbox;

pub mod spec;
