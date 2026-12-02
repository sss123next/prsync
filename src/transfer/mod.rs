//! Transfer engine: wire protocol, transports, and pipeline.
//!
//! The pipeline orchestrates scanning → hashing → matching → writing
//! for efficient file synchronisation.

pub mod pipeline;
pub mod proto;
pub mod receiver;
pub mod sender;
pub mod transport;

pub mod checkpoint;
pub mod workpool;

pub mod negotiate;
pub mod ssh_orchestrate;
