//! Host key presses as touches on the keyboards Hypercolor lights.
//!
//! A per-key keyboard is a touch surface whose contacts the host already
//! captures: every key sits over an LED. While host keyboard capture runs,
//! [`KeyContacts`] restates each key the fold holds down as a device touch
//! on the keyboard it was pressed on, at the key's place on that board's LED
//! matrix. The touch enters the same device publication a driver-fed
//! surface uses, so routing, layer placement, and delivery to effects treat
//! it exactly like a finger on a pad, and the key event itself is untouched.
//!
//! A key is attributed by USB identity. When the capture backend names the
//! USB device a key came from and one or more lit keyboards share that
//! vendor and product, the touch lands on those keyboards only. A key from
//! anywhere else, such as a laptop's built-in keyboard, a keyboard Hypercolor
//! does not light, or a backend that cannot tell devices apart, lands on
//! every lit keyboard.
//!
//! Where a key lands, and which keys a smaller board has at all, is decided
//! by [`KeyGrid`]. A contact is numbered by its key's index in
//! [`KEY_CELLS`](hypercolor_types::key_layout::KEY_CELLS), so it is stable
//! for the life of the press, and its pressure is always full.
//!
//! Nothing here captures input or creates demand: with host capture off no
//! key reaches the observer, and the device publication stays silent until
//! a consumer demands interaction, like any other device input.

use std::sync::{Arc, Mutex, MutexGuard};

use hypercolor_types::device::DeviceId;
use hypercolor_types::device_input::{DeviceInputEdge, TouchPosition};
use hypercolor_types::host_input::HostUsbId;
use hypercolor_types::key_layout::{KEY_CELLS, KeyGrid, key_cell};
use tracing::debug;

use super::device::{DeviceInputAttachment, DeviceInputHandle, DeviceInputStamp};
use super::host_fold::{HostKeyObserver, HostKeyPress};

/// One keyboard a key press can land on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeySurface {
    /// The lit keyboard.
    pub device_id: DeviceId,
    /// Name shown for the keyboard's input publication.
    pub label: Arc<str>,
    /// The keyboard's USB identity, when it is a USB device.
    pub usb_id: Option<HostUsbId>,
    /// The device segment holding the key matrix, named only when the
    /// device has other segments beside it.
    pub segment: Option<Arc<str>>,
    /// The key grid fitted to the segment's LED matrix.
    pub grid: KeyGrid,
}

/// Restates held host keys as touches on lit keyboards.
///
/// Cloning shares the same state.
#[derive(Clone)]
pub struct KeyContacts {
    inner: Arc<KeyContactsInner>,
}

struct KeyContactsInner {
    device_input: DeviceInputHandle,
    state: Mutex<KeyContactsState>,
}

#[derive(Default)]
struct KeyContactsState {
    surfaces: Vec<AttachedSurface>,
    held: Vec<HeldKey>,
}

/// One key a capture source holds down, and the keyboards it touches.
struct HeldKey {
    source_id: Arc<str>,
    contact: u32,
    physical_code: Arc<str>,
    devices: Vec<DeviceId>,
}

struct AttachedSurface {
    surface: KeySurface,
    attachment: DeviceInputAttachment,
}

impl KeyContacts {
    /// Publish key touches through `device_input`.
    #[must_use]
    pub fn new(device_input: DeviceInputHandle) -> Self {
        Self {
            inner: Arc::new(KeyContactsInner {
                device_input,
                state: Mutex::new(KeyContactsState::default()),
            }),
        }
    }

    /// Replace the keyboards key presses land on.
    ///
    /// A keyboard described exactly as before keeps its input publication
    /// and its held touches. One that left or changed is detached, which
    /// cancels its touches, and a new one is attached before any key can
    /// land on it. Attaching replaces a device's earlier input publication,
    /// so a keyboard whose driver publishes input of its own must not be
    /// listed here.
    pub fn set_surfaces(&self, surfaces: Vec<KeySurface>) {
        let mut state = self.inner.lock();
        let mut previous = std::mem::take(&mut state.surfaces);
        state.surfaces = surfaces
            .into_iter()
            .map(|surface| {
                let kept = previous
                    .iter()
                    .position(|attached| attached.surface == surface)
                    .map(|index| previous.swap_remove(index));
                kept.unwrap_or_else(|| AttachedSurface {
                    attachment: self
                        .inner
                        .device_input
                        .attach(surface.device_id, &surface.label),
                    surface,
                })
            })
            .collect();
        // Detached keyboards drop here; their publications close and the
        // router cancels what they held.
        drop(previous);
        let KeyContactsState { surfaces, held } = &mut *state;
        held.retain_mut(|key| {
            key.devices.retain(|device_id| {
                surfaces
                    .iter()
                    .any(|attached| attached.surface.device_id == *device_id)
            });
            !key.devices.is_empty()
        });
    }

    /// The observer that feeds this bridge from host key capture.
    #[must_use]
    pub fn observer(&self) -> Arc<dyn HostKeyObserver> {
        Arc::clone(&self.inner) as Arc<dyn HostKeyObserver>
    }
}

impl KeyContactsInner {
    fn lock(&self) -> MutexGuard<'_, KeyContactsState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl HostKeyObserver for KeyContactsInner {
    fn key_pressed(&self, press: HostKeyPress<'_>) {
        let Some((index, _)) = key_cell(press.key) else {
            return;
        };
        let Ok(contact) = u32::try_from(index) else {
            return;
        };
        let mut state = self.lock();
        let attributed = press.usb_id.is_some()
            && state
                .surfaces
                .iter()
                .any(|attached| attached.surface.usb_id == press.usb_id);
        let stamp = DeviceInputStamp {
            at_ms: press.at_ms,
            physical_code: Some(press.physical_code),
        };
        let mut touched = Vec::new();
        for attached in &state.surfaces {
            let surface = &attached.surface;
            if attributed && surface.usb_id != press.usb_id {
                continue;
            }
            let Some(position) = touch_position(surface.grid, index) else {
                continue;
            };
            let edge = DeviceInputEdge::TouchBegan {
                contact,
                position,
                segment: surface.segment.clone(),
            };
            if attached.attachment.inject_stamped(&[edge], stamp).is_ok() {
                touched.push(surface.device_id);
            } else {
                debug!(
                    device = %surface.device_id,
                    "keyboard input publication closed; key touch dropped"
                );
            }
        }
        state
            .held
            .retain(|key| !(key.contact == contact && *key.source_id == *press.source_id));
        if !touched.is_empty() {
            state.held.push(HeldKey {
                source_id: Arc::from(press.source_id),
                contact,
                physical_code: Arc::from(press.physical_code),
                devices: touched,
            });
        }
    }

    fn key_released(&self, source_id: &str, key: &str, at_ms: u64) {
        let Some((index, _)) = key_cell(key) else {
            return;
        };
        let Ok(contact) = u32::try_from(index) else {
            return;
        };
        let mut state = self.lock();
        let Some(held) = state
            .held
            .iter()
            .position(|key| key.contact == contact && *key.source_id == *source_id)
        else {
            return;
        };
        let held = state.held.swap_remove(held);
        let stamp = DeviceInputStamp {
            at_ms,
            physical_code: Some(&held.physical_code),
        };
        for device_id in held.devices {
            // The same key held on another capture source keeps the touch.
            let still_held = state
                .held
                .iter()
                .any(|key| key.contact == contact && key.devices.contains(&device_id));
            if !still_held {
                state.end_touch(device_id, index, contact, Some(stamp));
            }
        }
    }

    fn session_ended(&self) {
        let mut state = self.lock();
        let held = std::mem::take(&mut state.held);
        for key in held {
            let Ok(index) = usize::try_from(key.contact) else {
                continue;
            };
            for device_id in key.devices {
                state.end_touch(device_id, index, key.contact, None);
            }
        }
    }
}

impl KeyContactsState {
    fn end_touch(
        &self,
        device_id: DeviceId,
        index: usize,
        contact: u32,
        stamp: Option<DeviceInputStamp<'_>>,
    ) {
        let Some(attached) = self
            .surfaces
            .iter()
            .find(|attached| attached.surface.device_id == device_id)
        else {
            return;
        };
        let Some(position) = touch_position(attached.surface.grid, index) else {
            return;
        };
        let edge = [DeviceInputEdge::TouchEnded { contact, position }];
        // A closed publication already cancelled the touch.
        let _ = match stamp {
            Some(stamp) => attached.attachment.inject_stamped(&edge, stamp),
            None => attached.attachment.inject(&edge),
        };
    }
}

fn touch_position(grid: KeyGrid, index: usize) -> Option<TouchPosition> {
    let (x, y) = grid.position(KEY_CELLS.get(index)?)?;
    Some(TouchPosition {
        x,
        y,
        pressure: 1.0,
    })
}
