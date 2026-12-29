//! Shared by the server and by every device app, so both sides of the wire are built from the same code.
//! The messages and rules are described in `docs/api/devices-v1.md`.

pub mod files;
pub mod messages;
pub mod proof;
pub mod signing;
