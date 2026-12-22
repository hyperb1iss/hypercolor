use std::cell::Cell;
use std::os::fd::OwnedFd;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use pipewire as pw;
use pw::properties::properties;

use super::{ProcessBuffer, format};
use crate::{
    CallbackAction, FormatOffer, LoopReceiver, NegotiatedVideoFormat, PortalRemote, StateChange,
    StreamConnectError, StreamError, StreamEventHandler, StreamState,
};

type NativeStream<H> = (
    pw::main_loop::MainLoopRc,
    pw::stream::StreamRc,
    pw::stream::StreamListener<H>,
    Rc<CallbackState>,
);

struct CallbackState {
    failure: Cell<Option<&'static str>>,
    quit: Cell<bool>,
    formats: format::StreamFormats,
}

/// Opaque synchronous control over the active native stream.
pub struct StreamControl<'a> {
    pub(super) stream: &'a pw::stream::Stream,
    pub(super) formats: &'a format::StreamFormats,
}

impl StreamControl<'_> {
    /// Activates or deactivates native buffer production.
    ///
    /// # Errors
    ///
    /// Returns a native operation error when PipeWire rejects the change.
    pub fn set_active(&self, active: bool) -> Result<(), StreamError> {
        self.stream
            .set_active(active)
            .map_err(|error| operation("failed to update PipeWire stream activity", error))
    }

    /// Replaces the active native format offer.
    ///
    /// # Errors
    ///
    /// Returns a native operation error when serialization or update fails.
    pub fn update_format(&self, offer: &FormatOffer) -> Result<(), StreamError> {
        let bytes = self.formats.offers(offer)?;
        self.stream
            .update_params(&mut pods(&bytes)?)
            .map_err(|error| operation("failed to update PipeWire format", error))
    }

    /// Returns the producer's fixed DRM modifier, including zero for linear DMA-BUF.
    #[must_use]
    pub fn dma_buf_modifier(&self) -> Option<u64> {
        self.formats.dma_buf().map(|layout| layout.modifier)
    }

    /// Renegotiates shared memory and omits DMA-BUF from future format offers
    /// on this stream. Call after returning the failed buffer.
    ///
    /// # Errors
    ///
    /// Returns a native operation error if the replacement offer fails.
    pub fn use_shared_memory(&self, offer: &FormatOffer) -> Result<(), StreamError> {
        if self.formats.request_shared_memory() {
            self.update_format(offer)?;
        }
        Ok(())
    }

    /// Advertises the fixed storage type and supported frame metadata.
    ///
    /// # Errors
    ///
    /// Returns a native operation error when serialization or update fails.
    pub fn acknowledge_format(&self, format: NegotiatedVideoFormat) -> Result<(), StreamError> {
        let bytes = format::serialize_buffer_contract(format, self.dma_buf_modifier().is_some())?;
        self.stream
            .update_params(&mut pods(&bytes)?)
            .map_err(|error| operation("failed to update PipeWire buffer contract", error))
    }
}

fn pods(bytes: &[Vec<u8>]) -> Result<Vec<&pw::spa::pod::Pod>, StreamError> {
    bytes
        .iter()
        .map(|bytes| {
            pw::spa::pod::Pod::from_bytes(bytes).ok_or_else(|| StreamError::Operation {
                operation: "failed to deserialize PipeWire stream parameters",
                detail: "serialized parameter was not a complete SPA pod".to_owned(),
            })
        })
        .collect()
}

/// One owned native stream session and its retained command lane.
pub struct StreamSession<C: 'static, H, K>
where
    H: StreamEventHandler,
    K: Fn(&StreamControl<'_>, C) -> CallbackAction + 'static,
{
    // The native hook must unlink before PipeWire destroys its stream.
    _listener: pw::stream::StreamListener<H>,
    stream: pw::stream::StreamRc,
    mainloop: pw::main_loop::MainLoopRc,
    receiver: Option<LoopReceiver<C>>,
    command_handler: Option<K>,
    callback_state: Rc<CallbackState>,
    has_run: bool,
}

impl<C: 'static, H, K> StreamSession<C, H, K>
where
    H: StreamEventHandler,
    K: Fn(&StreamControl<'_>, C) -> CallbackAction + 'static,
{
    /// Runs the native loop once and restores the detached command receiver.
    ///
    /// # Errors
    ///
    /// Returns an error when this session has already run.
    pub fn run(&mut self) -> Result<(), StreamError> {
        if self.has_run {
            return Err(StreamError::Operation {
                operation: "failed to run PipeWire stream",
                detail: "stream session already ran".to_owned(),
            });
        }
        self.has_run = true;
        if let Some(callback) = self.callback_state.failure.take() {
            return Err(StreamError::CallbackPanicked { callback });
        }
        if self.callback_state.quit.take() {
            return Ok(());
        }
        let receiver = self
            .receiver
            .take()
            .expect("stream session owns its receiver before the loop runs");
        let command_handler = self
            .command_handler
            .take()
            .expect("stream session owns its command handler before the loop runs");
        let callback_state = Rc::clone(&self.callback_state);
        let mainloop = self.mainloop.clone();
        let stream = self.stream.clone();
        let attached = receiver
            ._inner
            .attach(self.mainloop.loop_(), move |command| {
                if callback_state.quit.get() {
                    mainloop.quit();
                    return;
                }
                let control = StreamControl {
                    stream: &stream,
                    formats: &callback_state.formats,
                };
                if invoke_callback("command", &callback_state, || {
                    command_handler(&control, command)
                }) == CallbackAction::Quit
                {
                    mainloop.quit();
                }
            });
        self.mainloop.run();
        self.receiver = Some(LoopReceiver {
            _inner: attached.deattach(),
        });
        self.callback_state
            .failure
            .take()
            .map_or(Ok(()), |callback| {
                Err(StreamError::CallbackPanicked { callback })
            })
    }

    /// Disconnects the native stream and returns the command receiver.
    pub fn disconnect(self) -> (LoopReceiver<C>, Result<(), StreamError>) {
        let native_result = self
            .stream
            .disconnect()
            .map_err(|error| operation("failed to disconnect PipeWire stream", error));
        let result = match self.callback_state.failure.take() {
            Some(callback) => Err(StreamError::CallbackPanicked { callback }),
            None => native_result,
        };
        let receiver = self
            .receiver
            .expect("stream session owns its receiver outside the running loop");
        (receiver, result)
    }
}

/// Constructs and connects one native capture stream.
///
/// # Errors
///
/// Returns the native failure together with the retained command receiver.
pub fn connect_stream<C, H, K>(
    remote: PortalRemote,
    offer: &FormatOffer,
    receiver: LoopReceiver<C>,
    handler: H,
    command_handler: K,
) -> Result<StreamSession<C, H, K>, StreamConnectError<C>>
where
    C: 'static,
    H: StreamEventHandler,
    K: Fn(&StreamControl<'_>, C) -> CallbackAction + 'static,
{
    match connect_native(remote, offer, handler) {
        Ok((mainloop, stream, listener, callback_state)) => Ok(StreamSession {
            mainloop,
            stream,
            _listener: listener,
            receiver: Some(receiver),
            command_handler: Some(command_handler),
            callback_state,
            has_run: false,
        }),
        Err(error) => Err(StreamConnectError::new(error, receiver)),
    }
}

fn connect_native<H>(
    remote: PortalRemote,
    offer: &FormatOffer,
    handler: H,
) -> Result<NativeStream<H>, StreamError>
where
    H: StreamEventHandler,
{
    pw::init();
    let (descriptor, file) = remote.into_parts();
    let mainloop = pw::main_loop::MainLoopRc::new(None)
        .map_err(|error| operation("failed to create PipeWire main loop", error))?;
    let context = pw::context::ContextRc::new(&mainloop, None)
        .map_err(|error| operation("failed to create PipeWire context", error))?;
    let fd: OwnedFd = file.into();
    let core = context
        .connect_fd_rc(fd, None)
        .map_err(|error| operation("failed to connect to screencast PipeWire remote", error))?;
    let stream = pw::stream::StreamRc::new(
        core,
        "hypercolor-screen-capture",
        properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )
    .map_err(|error| operation("failed to create PipeWire capture stream", error))?;
    let callback_state = Rc::new(CallbackState {
        failure: Cell::new(None),
        quit: Cell::new(false),
        formats: format::StreamFormats::new(handler.dma_buf_formats()),
    });
    let listener = stream
        .add_local_listener_with_user_data(handler)
        .param_changed({
            let mainloop = mainloop.clone();
            let callback_state = Rc::clone(&callback_state);
            move |stream, handler, id, param| {
                if id != pw::spa::param::ParamType::Format.as_raw() {
                    return;
                }
                let control = StreamControl {
                    stream,
                    formats: &callback_state.formats,
                };
                if invoke_callback("format", &callback_state, || {
                    let Some(event) = control.formats.receive(param) else {
                        return CallbackAction::Continue;
                    };
                    handler.format_changed(&control, event)
                }) == CallbackAction::Quit
                {
                    mainloop.quit();
                }
            }
        })
        .state_changed({
            let mainloop = mainloop.clone();
            let callback_state = Rc::clone(&callback_state);
            move |_, handler, previous, current| {
                let event = StateChange {
                    previous: stream_state(previous),
                    current: stream_state(current),
                };
                if invoke_callback("state", &callback_state, || handler.state_changed(event))
                    == CallbackAction::Quit
                {
                    mainloop.quit();
                }
            }
        })
        .process({
            let mainloop = mainloop.clone();
            let callback_state = Rc::clone(&callback_state);
            move |stream, handler| {
                if invoke_callback("process", &callback_state, || {
                    handler.process(ProcessBuffer::new(StreamControl {
                        stream,
                        formats: &callback_state.formats,
                    }))
                }) == CallbackAction::Quit
                {
                    mainloop.quit();
                }
            }
        })
        .register()
        .map_err(|error| operation("failed to register PipeWire capture listener", error))?;

    let bytes = callback_state.formats.offers(offer)?;
    let native_result = stream
        .connect(
            pw::spa::utils::Direction::Input,
            Some(descriptor.node_id()),
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut pods(&bytes)?,
        )
        .map_err(|error| operation("failed to connect PipeWire capture stream", error));
    if let Err(error) = native_result {
        return Err(match callback_state.failure.take() {
            Some(callback) => StreamError::CallbackPanicked { callback },
            None => error,
        });
    }
    Ok((mainloop, stream, listener, callback_state))
}

fn invoke_callback(
    callback: &'static str,
    exit: &CallbackState,
    invoke: impl FnOnce() -> CallbackAction,
) -> CallbackAction {
    match catch_unwind(AssertUnwindSafe(invoke)) {
        Ok(action) => {
            if action == CallbackAction::Quit {
                exit.quit.set(true);
            }
            action
        }
        Err(_) => {
            if exit.failure.get().is_none() {
                exit.failure.set(Some(callback));
            }
            exit.quit.set(true);
            CallbackAction::Quit
        }
    }
}

fn stream_state(state: pw::stream::StreamState) -> StreamState {
    match state {
        pw::stream::StreamState::Unconnected => StreamState::Unconnected,
        pw::stream::StreamState::Connecting => StreamState::Connecting,
        pw::stream::StreamState::Paused => StreamState::Paused,
        pw::stream::StreamState::Streaming => StreamState::Streaming,
        pw::stream::StreamState::Error(error) => StreamState::Error(error.to_owned()),
    }
}

fn operation(operation: &'static str, error: impl std::fmt::Display) -> StreamError {
    StreamError::Operation {
        operation,
        detail: error.to_string(),
    }
}
