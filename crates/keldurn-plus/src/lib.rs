//! Browser admission and opaque local relays for the native Keldurn client.

pub mod auth;
pub mod cli;
pub mod data;
pub mod finder;
pub mod quest_history;
pub mod session;
pub mod transport;
pub mod vault;

#[cfg(test)]
mod test_support;
