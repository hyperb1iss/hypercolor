//! Effect rendering — renderer traits, pooling, and registry.
//!
//! This module defines the `EffectRenderer` trait that both the wgpu (native shader)
//! and Servo (HTML/Canvas) rendering backends implement. `EffectPool`
//! reconciles per-scene zones into live renderer instances, and `EffectRegistry` indexes
//! all discovered effects from the filesystem.

pub mod builtin;
mod bundle;
pub mod console;
mod factory;
pub mod home_access;
mod lightscript;
mod loader;
pub mod media;
mod meta_parser;
mod network_approvals;
mod paths;
mod pool;
mod registry;
#[cfg(feature = "servo")]
mod servo;
#[cfg(feature = "servo")]
mod servo_bootstrap;
mod traits;
pub mod watcher;

pub use bundle::{
    HTML_EFFECT_BUNDLE_MANIFEST, HTML_EFFECT_BUNDLE_PENDING, HtmlEffectBundle,
    HtmlEffectBundleManifest, html_effect_bundle,
};
pub use factory::{
    EffectRendererAccelerationResolution, create_renderer_for_metadata,
    create_renderer_for_metadata_with_effect_acceleration,
    resolve_effect_renderer_acceleration_mode,
};
pub use lightscript::{
    LightScriptFrameUpdateOptions, LightscriptRuntime, is_page_control_name, normalized_level_to_db,
};
pub use loader::{
    HtmlDiscoveryError, HtmlDiscoveryReport, bundled_html_effect_id, default_effect_search_paths,
    describe_html_effect, load_html_effect_file, register_html_effects,
    register_html_effects_stepped,
};
pub use meta_parser::{
    HtmlControlKind, HtmlControlMetadata, ParsedHtmlEffectMetadata, parse_html_effect_metadata,
};
pub use network_approvals::{NetworkApproval, NetworkApprovals};
pub use paths::{
    EFFECTS_DIR_ENV, bundled_effects_root, bundled_screenshots_root, resolve_html_source_path,
    set_bundled_effects_root,
};
pub use pool::{EffectPool, PreparedEffectPoolReconcile};
pub use registry::{EffectEntry, EffectRegistry, RescanReport};
#[cfg(feature = "servo")]
pub use servo::{
    CONNECTION_POLICY, ConsoleMessage, HypercolorWebViewDelegate, ServoMemoryReport,
    ServoMemoryReportKind, ServoMemoryReportSnapshot, ServoMemoryReportTotals,
    ServoProcessMemoryReport, ServoRenderer, ServoTelemetrySnapshot, servo_memory_report_snapshot,
    servo_runtime_poison_reason, servo_telemetry_snapshot, shutdown_servo_runtime,
};
#[cfg(feature = "servo-gpu-import")]
pub use servo::{
    ServoGpuImportAdapterInfo, install_servo_gpu_import_device, servo_gpu_import_adapter_info,
    servo_gpu_import_auto_backoff_remaining, servo_gpu_import_device, servo_gpu_import_mode,
    servo_gpu_import_note_failure, servo_gpu_import_note_success, servo_gpu_import_should_attempt,
    set_servo_gpu_import_mode,
};
#[cfg(feature = "servo")]
pub use servo_bootstrap::bootstrap_software_rendering_context;
pub use traits::{
    EffectRenderOutput, EffectRenderer, FrameDataSources, FrameInput, ImportedEffectFrame,
    ImportedFrameFormat, ImportedFrameTimings, InputSourceAvailability,
};
pub use watcher::{EffectWatchEvent, EffectWatcher};
