//! Servo-backed HTML effect renderer (feature-gated).
//!
//! The renderer runs Servo on a dedicated worker thread so the public
//! [`EffectRenderer`](super::EffectRenderer) impl stays `Send` while the
//! Servo runtime itself remains pinned to one OS thread. This submodule
//! splits the previously monolithic `servo_renderer.rs` into focused
//! units so the 2400-line pile can evolve without churning one file.
//!
//! Submodule map:
//!
//! - [`circuit_breaker`] — consecutive-failure tracker with exponential
//!   cooldown so transient faults can't poison the shared worker forever.
//! - [`delegate`] — `WebViewDelegate` implementation exposing frame
//!   readiness, console messages, and page-load state to the worker.
//! - [`page_access`]: what a page may load: its own files, and the sites its
//!   owner allowed.
//! - [`renderer`] — `EffectRenderer` facade that drives the worker from
//!   the daemon's render loop.
//! - [`worker`] — OS thread spawn/teardown, `ServoWorkerRuntime`, and the
//!   shared `SERVO_WORKER` global.
//! - [`worker_client`] — client-side `Idle → Loading → Running` state machine
//!   wrapping the command channel.

mod circuit_breaker;
mod delegate;
#[cfg(feature = "servo-gpu-import")]
mod gpu_import;
#[cfg(feature = "servo-gpu-import")]
mod gpu_import_backend;
mod home_page;
mod memory;
mod page_access;
mod renderer;
mod session;
mod telemetry;
mod worker;
mod worker_client;

pub use delegate::{ConsoleMessage, HypercolorWebViewDelegate};
#[cfg(feature = "servo-gpu-import")]
pub use gpu_import::{
    ServoGpuImportAdapterInfo, install_servo_gpu_import_device, servo_gpu_import_adapter_info,
    servo_gpu_import_auto_backoff_remaining, servo_gpu_import_device, servo_gpu_import_mode,
    servo_gpu_import_note_failure, servo_gpu_import_note_success, servo_gpu_import_should_attempt,
    set_servo_gpu_import_mode,
};
pub use home_page::CONNECTION_POLICY;
pub use memory::{
    ServoMemoryReport, ServoMemoryReportKind, ServoMemoryReportSnapshot, ServoMemoryReportTotals,
    ServoProcessMemoryReport,
};
pub use renderer::ServoRenderer;
pub(crate) use session::{PageBusyCheck, ServoRenderStatus};
pub use session::{ServoSessionHandle, SessionConfig, note_servo_session_error};
pub use telemetry::{ServoTelemetrySnapshot, servo_telemetry_snapshot};
pub(crate) use worker::home_answers_changed;
pub use worker::{
    servo_memory_report_snapshot, servo_runtime_poison_reason, shutdown_servo_runtime,
};
pub(crate) use worker_client::{PageBusy, ServoProducerRole};
