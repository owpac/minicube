//! Logic of the minicube firmware that does not use ESP-IDF.
//!
//! The code of this crate has no hardware access and no allocation that
//! depends on the network. Thus its tests run on the computer:
//! `cargo test -p minicube-logic --target aarch64-apple-darwin`.

pub mod animation;
pub mod boot;
pub mod button;
pub mod cache;
pub mod cycle;
pub mod firmware;
pub mod form;
pub mod night;
pub mod settings;
pub mod transport;
pub mod trmnl;
