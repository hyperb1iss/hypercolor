//! Shared type definitions for the Hypercolor RGB lighting engine.
//!
//! This crate contains domain types used across crate boundaries together
//! with their validation and canonicalization. It performs no I/O and owns
//! no async runtime.
pub mod api;
pub mod asset;
pub mod attachment;
pub mod audio;
pub mod canvas;
pub mod client_preferences;
pub mod config;
pub mod config_registry;
pub mod control;
pub mod controls;
pub mod device;
pub mod device_input;
pub mod display;
pub mod effect;
pub mod effect_network;
pub mod event;
pub mod home_address;
pub mod host_input;
pub mod host_software;
pub mod identity;
pub mod key_layout;
pub mod layer;
pub mod library;
pub mod lighting;
pub mod media;
pub mod motherboard;
pub mod net;
pub mod pairing;
pub mod portable;
pub mod portable_setup;
pub mod scene;
pub mod scheduling;
pub mod sensor;
pub mod server;
pub mod service;
pub mod session;
pub mod source_status;
pub mod spatial;
pub mod usb;
pub mod viewport;
