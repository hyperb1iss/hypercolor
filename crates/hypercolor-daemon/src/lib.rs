//! Hypercolor daemon — render loop, device orchestration, HTTP/WebSocket API,
//! MCP server, and system integration.

// wgpu 30 deepens the auto-trait tree behind `AppState` enough that proving
// the WebSocket session future `Send` sits at the default limit; a session
// whose sends race a credential revocation goes past it.
#![recursion_limit = "256"]

// Test support is written against the crate's public name, so unit and
// integration tests share it.
#[cfg(test)]
extern crate self as hypercolor_daemon;

pub mod api;
pub mod app_state;
pub mod attachment_profiles;
pub mod audit_log;
pub mod canvas_capture;
pub mod daemon;
pub(crate) mod deadline;
pub mod device_aliases;
pub(crate) mod device_binding_journal;
pub mod device_metrics;
pub mod device_settings;
pub mod discovery;
pub mod display_frames;
pub mod display_output;
pub mod display_preferences;
pub mod domain;
pub mod driver_inventory;
pub mod durable_stores;
pub(crate) mod effect_cover_keeper;
pub(crate) mod effect_covers;
pub mod extensions;
pub mod first_run;
pub mod interaction_routing;
pub mod interactive_preview;
pub(crate) mod key_surfaces;
pub mod launcher_claim;
pub mod layout_auto_exclusions;
pub mod layout_store;
pub mod library;
pub mod logical_devices;
pub mod macos_owner;
pub mod macos_service_identity;
/// ScreenCaptureKit TCC canary harness; the feature is macOS-only and the
/// module refuses other targets with a clear error.
#[cfg(feature = "macos-tcc-canary")]
pub mod macos_tcc_canary;
pub mod mcp;
pub mod mdns;
pub mod network;
pub mod output_demand;
pub mod output_power;
pub mod panic_hook;
pub mod path_migration;
pub mod performance;
pub mod release_notifications;
pub use hypercolor_core::persistence;
pub mod playlist_runtime;
mod portable_setup_state;
pub mod preview_runtime;
pub mod process;
pub(crate) mod profile_import;
pub mod render_thread;
mod request_lifetime;
pub(crate) mod resource_summary;
pub mod runtime_state;
pub mod scene_store;
pub(crate) mod scene_transactions;
#[doc(hidden)]
pub use scene_transactions::SceneTransactionQueue;
#[cfg(feature = "persistence-test-hooks")]
#[doc(hidden)]
pub use scene_transactions::{LayoutPublicationTestExecutor, LayoutTransactionRejection};
pub mod session;
pub mod simulators;
pub(crate) mod software_conflicts;
pub mod startup;
pub mod state_history;
pub mod stored_rig;
#[cfg(test)]
#[path = "../tests/support/rig.rs"]
pub(crate) mod test_rig;
pub mod zone_layout_preview;
