//! Hidden native window hosting Servo's CPU-readback context on Windows.
//!
//! Servo's software WARP context can load pages on Windows, but WebGL
//! effects panic during ANGLE surface import before any pixels can be read
//! back, so the CPU path renders through a hidden window's offscreen
//! context instead.
//!
//! Windows expects the thread that owns a window to keep servicing its
//! message queue, and treats the window as hung when the thread does not.
//! The Servo worker never pumps messages, so the hidden windows, and the
//! target window the event loop creates for itself, live on a dedicated
//! thread that runs that loop for the life of the process. The worker only
//! borrows each hidden window's handle.

use std::num::NonZeroIsize;
use std::rc::Rc;
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Mutex, PoisonError};
use std::thread;

use anyhow::{Context, anyhow};
use dpi::PhysicalSize;
use raw_window_handle::{DisplayHandle, RawWindowHandle, Win32WindowHandle, WindowHandle};
use servo::{RenderingContext, WindowRenderingContext};
use tao::error::OsError;
use tao::event::Event;
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::platform::windows::{EventLoopBuilderExtWindows, WindowExtWindows};
use tao::window::WindowBuilder;

/// Proxy to the window thread's event loop, set once the thread is running.
static WINDOW_THREAD: Mutex<Option<EventLoopProxy<WindowRequest>>> = Mutex::new(None);

/// Asks the window thread for one hidden window and carries its `HWND` back.
struct WindowRequest {
    width: u32,
    height: u32,
    reply: SyncSender<Result<isize, OsError>>,
}

/// Create a hidden-window offscreen rendering context.
///
/// The window is created on the window thread and stays alive there for the
/// life of the process, so the offscreen context's parent stays valid.
///
/// # Errors
///
/// Returns an error when the hidden window, its handle, or the Servo window
/// rendering context cannot be created.
pub fn hidden_window_rendering_context(
    width: u32,
    height: u32,
) -> anyhow::Result<Rc<dyn RenderingContext>> {
    let hwnd = create_hidden_window(width, height)?;
    let raw_window_handle = RawWindowHandle::Win32(Win32WindowHandle::new(hwnd));
    // SAFETY: The handle names a window the window thread never destroys, so
    // it outlives the rendering context built on it. The window belongs to
    // another thread, which is sound here because the only consumer is
    // ANGLE's window surface: it reads the client size of the `HWND` and
    // attaches a swap chain to it, and Win32 allows both from any thread
    // while the owner services its messages.
    let window_handle = unsafe { WindowHandle::borrow_raw(raw_window_handle) };
    let size = PhysicalSize::new(width, height);
    let parent = Rc::new(
        WindowRenderingContext::new(DisplayHandle::windows(), window_handle, size).map_err(
            |error| {
                anyhow!(
                    "failed to create Servo WindowRenderingContext ({width}x{height}): {error:?}"
                )
            },
        )?,
    );
    let context = parent.offscreen_context(size);

    Ok(Rc::new(context))
}

/// Create one hidden window on the window thread, starting that thread on
/// first use, and return its `HWND`.
fn create_hidden_window(width: u32, height: u32) -> anyhow::Result<NonZeroIsize> {
    let mut window_thread = WINDOW_THREAD.lock().unwrap_or_else(PoisonError::into_inner);
    let proxy = match window_thread.as_ref() {
        Some(proxy) => proxy,
        None => window_thread.insert(spawn_window_thread()?),
    };

    let (reply, created) = mpsc::sync_channel(1);
    proxy
        .send_event(WindowRequest {
            width,
            height,
            reply,
        })
        .map_err(|_| anyhow!("Servo window thread is no longer running"))?;
    let hwnd = created
        .recv()
        .context("Servo window thread exited before creating a window")?
        .map_err(|error| {
            anyhow!("failed to create hidden Servo rendering window ({width}x{height}): {error}")
        })?;

    NonZeroIsize::new(hwnd)
        .ok_or_else(|| anyhow!("hidden Servo rendering window ({width}x{height}) has no handle"))
}

/// Start the window thread and wait for its event loop to accept requests.
fn spawn_window_thread() -> anyhow::Result<EventLoopProxy<WindowRequest>> {
    let (ready, started) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("hypercolor-servo-window".to_owned())
        .spawn(move || run_window_thread(&ready))
        .context("failed to spawn the Servo window thread")?;
    started
        .recv()
        .context("Servo window thread exited before starting its event loop")
}

/// Own every hidden window and service their messages until the process
/// exits.
fn run_window_thread(ready: &SyncSender<EventLoopProxy<WindowRequest>>) {
    let mut event_loop = EventLoopBuilder::<WindowRequest>::with_user_event()
        .with_any_thread(true)
        .build();
    if ready.send(event_loop.create_proxy()).is_err() {
        return;
    }

    let mut windows = Vec::new();
    event_loop.run_return(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;
        let Event::UserEvent(request) = event else {
            return;
        };
        let created = WindowBuilder::new()
            .with_title("Hypercolor Servo Renderer")
            .with_visible(false)
            .with_decorations(false)
            .with_inner_size(tao::dpi::PhysicalSize::new(request.width, request.height))
            .build(target)
            .map(|window| {
                let hwnd = window.hwnd();
                windows.push(window);
                hwnd
            });
        // The send fails only when the requester has stopped waiting.
        let _ = request.reply.send(created);
    });
}
