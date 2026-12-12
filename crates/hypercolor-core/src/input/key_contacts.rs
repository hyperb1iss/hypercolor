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
//! Several keys can be behind one touch: two keyboards Hypercolor does not
//! light can hold the same key, and a capture being replaced overlaps its
//! replacement. So every press owns a hold on the touches it lands on, the
//! fold that saw the press owns that hold, and a touch lasts from its first
//! hold to its last. A hold names the input publication it landed on rather
//! than the keyboard, so it has no claim on a later publication of the same
//! keyboard.
//!
//! Nothing here captures input or creates demand: with host capture off no
//! key reaches the observer, and the device publication stays silent until
//! a consumer demands interaction, like any other device input.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::sync::{Arc, Mutex, MutexGuard};

use hypercolor_types::device::DeviceId;
use hypercolor_types::device_input::{DeviceInputEdge, TouchPosition};
use hypercolor_types::host_input::HostUsbId;
use hypercolor_types::key_layout::{KeyCell, KeyGrid, key_cell};
use tracing::debug;

use super::device::{
    DeviceInputAttachment, DeviceInputHandle, DeviceInputPublicationId, DeviceInputStamp,
};
use super::host_fold::{HostKeyHold, HostKeyObserver, HostKeyPress};
use super::input_mono_ms;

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
    surfaces: Mutex<Vec<AttachedSurface>>,
}

struct AttachedSurface {
    surface: KeySurface,
    attachment: DeviceInputAttachment,
    /// The touches on this publication, by contact.
    touches: BTreeMap<u32, KeyTouch>,
}

struct KeyTouch {
    position: TouchPosition,
    /// Held keys keeping the touch down, never zero.
    holds: usize,
}

impl KeyContacts {
    /// Publish key touches through `device_input`.
    #[must_use]
    pub fn new(device_input: DeviceInputHandle) -> Self {
        Self {
            inner: Arc::new(KeyContactsInner {
                device_input,
                surfaces: Mutex::new(Vec::new()),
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
        let mut attached = self.inner.lock();
        let mut previous = std::mem::take(&mut *attached);
        *attached = surfaces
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
                    touches: BTreeMap::new(),
                })
            })
            .collect();
        // Detached keyboards drop here; their publications close and the
        // router cancels what they held.
        drop(previous);
    }

    /// The observer that feeds this bridge from host key capture.
    #[must_use]
    pub fn observer(&self) -> Arc<dyn HostKeyObserver> {
        Arc::new(self.clone())
    }
}

impl KeyContactsInner {
    fn lock(&self) -> MutexGuard<'_, Vec<AttachedSurface>> {
        self.surfaces
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl HostKeyObserver for KeyContacts {
    fn key_pressed(&self, press: HostKeyPress<'_>) -> Option<Box<dyn HostKeyHold>> {
        let (index, cell) = key_cell(press.key)?;
        let contact = u32::try_from(index).ok()?;
        let mut surfaces = self.inner.lock();
        let attributed = press.usb_id.is_some()
            && surfaces
                .iter()
                .any(|attached| attached.surface.usb_id == press.usb_id);
        let stamp = DeviceInputStamp {
            at_ms: press.at_ms,
            physical_code: Some(press.physical_code),
        };
        let mut publications = Vec::new();
        for attached in surfaces.iter_mut() {
            if attributed && attached.surface.usb_id != press.usb_id {
                continue;
            }
            if attached.hold(contact, cell, stamp) {
                publications.push(attached.attachment.publication_id());
            }
        }
        if publications.is_empty() {
            return None;
        }
        Some(Box::new(KeyHold {
            contacts: Arc::clone(&self.inner),
            contact,
            physical_code: Arc::from(press.physical_code),
            publications,
            released_at_ms: None,
        }))
    }
}

/// One held key's share of the touches it landed on, given up on drop.
struct KeyHold {
    contacts: Arc<KeyContactsInner>,
    contact: u32,
    physical_code: Arc<str>,
    publications: Vec<DeviceInputPublicationId>,
    /// When the key lifted, if the capture saw it lift.
    released_at_ms: Option<u64>,
}

impl HostKeyHold for KeyHold {
    fn release(mut self: Box<Self>, at_ms: u64) {
        self.released_at_ms = Some(at_ms);
    }
}

impl Drop for KeyHold {
    fn drop(&mut self) {
        let stamp = DeviceInputStamp {
            at_ms: self.released_at_ms.unwrap_or_else(input_mono_ms),
            physical_code: Some(&self.physical_code),
        };
        for attached in self.contacts.lock().iter_mut() {
            if self
                .publications
                .contains(&attached.attachment.publication_id())
            {
                attached.let_go(self.contact, stamp);
            }
        }
    }
}

impl AttachedSurface {
    /// Add a hold to `contact`, beginning its touch with the first one.
    ///
    /// Returns whether the key is on this keyboard and now holds its touch.
    fn hold(&mut self, contact: u32, cell: &KeyCell, stamp: DeviceInputStamp<'_>) -> bool {
        let slot = match self.touches.entry(contact) {
            Entry::Occupied(mut touch) => {
                touch.get_mut().holds += 1;
                return true;
            }
            Entry::Vacant(slot) => slot,
        };
        let Some((x, y)) = self.surface.grid.position(cell) else {
            return false;
        };
        let position = TouchPosition {
            x,
            y,
            pressure: 1.0,
        };
        let edge = DeviceInputEdge::TouchBegan {
            contact,
            position,
            segment: self.surface.segment.clone(),
        };
        if self.attachment.inject_stamped(&[edge], stamp).is_err() {
            debug!(
                device = %self.surface.device_id,
                "keyboard input publication closed; key touch dropped"
            );
            return false;
        }
        slot.insert(KeyTouch { position, holds: 1 });
        true
    }

    /// Give up one hold on `contact`, ending its touch with the last one.
    fn let_go(&mut self, contact: u32, stamp: DeviceInputStamp<'_>) {
        let Entry::Occupied(mut touch) = self.touches.entry(contact) else {
            return;
        };
        touch.get_mut().holds -= 1;
        if touch.get().holds > 0 {
            return;
        }
        let KeyTouch { position, .. } = touch.remove();
        // A closed publication already cancelled the touch.
        let _ = self
            .attachment
            .inject_stamped(&[DeviceInputEdge::TouchEnded { contact, position }], stamp);
    }
}
