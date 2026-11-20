//! Shared code of the firmware of the GeekMagic Cube-Max.
//!
//! Safety rules of this code:
//!
//! - It does not initialize, erase or write the NVS partition.
//! - It writes the flash only in the endpoints `/boot-official` (OTA
//!   data) and `/ota` (OTA data and the other application partition),
//!   and in `ota::mark_valid` and `ota::rollback` (OTA data).
//! - It does not mark the application as valid by itself. Only a
//!   firmware that calls `ota::mark_valid` leaves the OTA state
//!   "pending verify". Until then, a bootloader with the rollback
//!   option starts the previous application after a restart.

mod flash;
pub mod http;
pub mod memory;
pub mod network;
pub mod ota;
pub mod png;
pub mod system;
