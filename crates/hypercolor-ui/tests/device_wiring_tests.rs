//! What the page believes about a device after a change to its components,
//! answered or not.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use hypercolor_types::attachment::ComponentTemplate;
use hypercolor_ui::api::client::{install_http_transport, install_verified_daemon_connection};
use hypercolor_ui::api::http_transport::{
    HttpMethod, HttpRequest, HttpRequestBody, HttpResponse, HttpTransport, HttpTransportError,
    HttpTransportFuture,
};
use hypercolor_ui::api::{ApiError, ComponentBinding, ComponentBindingSummary};
use hypercolor_ui::components::attachment_editor::{ComponentDraft, DraftRow};
use hypercolor_ui::components::attachment_panel::wiring::{
    Unwired, Wired, place_rows, rebind, rewire,
};
use serde_json::{Value, json};

/// What becomes of a change sent to the device.
#[derive(Clone, Copy)]
enum Change {
    /// Stored, and the answer says so.
    Answered,
    /// Stored, but no answer comes back.
    LostAnswer,
    /// Never stored, and no answer comes back.
    Lost,
    /// Shown by the daemon, which answers that it could not keep it.
    Refused,
}

struct Daemon {
    bindings: RefCell<Vec<Value>>,
    change: Change,
    /// Whether it still answers reads once a change was sent.
    reads_after: bool,
    changed: Cell<bool>,
}

/// A binding as the daemon stores and lists it.
fn stored(sent: &Value) -> Value {
    let name = sent["name"].as_str().map(str::trim).unwrap_or_default();
    let mut stored = sent.clone();
    stored["name"] = if name.is_empty() {
        Value::Null
    } else {
        name.into()
    };
    stored["template_name"] = sent["template_id"].clone();
    stored["effective_led_count"] = json!(8);
    stored
}

impl HttpTransport for Daemon {
    fn send(&self, request: HttpRequest) -> HttpTransportFuture<'_> {
        assert_eq!(request.path, "/api/v1/devices/hub/attachments");
        let lost = || {
            Err(HttpTransportError {
                message: "no answer".to_owned(),
            })
        };
        let mut status = 200;
        if request.method == HttpMethod::Put {
            self.changed.set(true);
            let body: Value = match &request.body {
                HttpRequestBody::Bytes(bytes) => {
                    serde_json::from_slice(bytes).expect("a JSON body")
                }
                _ => panic!("a change carries a JSON body"),
            };
            if !matches!(self.change, Change::Lost) {
                let sent = body["bindings"].as_array().expect("a list of bindings");
                *self.bindings.borrow_mut() = sent.iter().map(stored).collect();
            }
            match self.change {
                Change::Answered => {}
                Change::Refused => status = 500,
                Change::Lost | Change::LostAnswer => return Box::pin(async move { lost() }),
            }
        } else if self.changed.get() && !self.reads_after {
            return Box::pin(async move { lost() });
        }
        let data = json!({
            "device_id": "hub", "device_name": "Hub", "slots": [],
            "bindings": *self.bindings.borrow(), "suggested_zones": [],
            "needs_layout_update": true,
        });
        Box::pin(async move {
            Ok(HttpResponse {
                status,
                headers: Vec::new(),
                body: serde_json::to_vec(&json!({
                    "data": data,
                    "meta": {"api_version": "1.0", "request_id": "test", "timestamp": "1970-01-01T00:00:00Z"}
                }))
                .expect("valid response"),
            })
        })
    }
}

fn ready<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("the daemon unexpectedly yielded"),
    }
}

fn fan(slot: &str, name: Option<&str>) -> ComponentBinding {
    ComponentBinding {
        slot_id: slot.to_owned(),
        template_id: "fan".to_owned(),
        name: name.map(str::to_owned),
        enabled: true,
        instances: 1,
        led_offset: 0,
    }
}

/// Put a fan called " Top " on the second channel of a hub that has one on
/// each of two, the way a channel is saved: the others first, then its own.
fn save_second_channel(change: Change, reads_after: bool) -> Result<Wired, Unwired> {
    let first = [fan("channel-2", None), fan("channel-1", None)];
    install_verified_daemon_connection("http://127.0.0.1:9420", None);
    install_http_transport(Rc::new(Daemon {
        bindings: RefCell::new(
            first
                .iter()
                .map(|binding| stored(&serde_json::to_value(binding).expect("a binding")))
                .collect(),
        ),
        change,
        reads_after,
        changed: Cell::new(false),
    }))
    .expect("daemon installed");
    ready(rewire("hub", |current| {
        current
            .bindings
            .iter()
            .filter(|binding| binding.slot_id != "channel-2")
            .map(rebind)
            .chain([fan("channel-2", Some(" Top "))])
            .collect()
    }))
}

fn slots(bindings: &[ComponentBindingSummary]) -> Vec<&str> {
    bindings
        .iter()
        .map(|binding| binding.slot_id.as_str())
        .collect()
}

#[test]
fn an_answered_change_is_in_place() {
    let wired = save_second_channel(Change::Answered, true).expect("in place");
    assert_eq!(slots(&wired.bindings), ["channel-1", "channel-2"]);
}

#[test]
fn a_change_whose_answer_was_lost_is_in_place_when_the_device_holds_it() {
    let wired = save_second_channel(Change::LostAnswer, true).expect("in place");
    assert_eq!(slots(&wired.bindings), ["channel-1", "channel-2"]);
    assert_eq!(wired.bindings[1].name.as_deref(), Some("Top"));
}

#[test]
fn a_lost_change_says_what_the_device_holds_instead() {
    let unwired = save_second_channel(Change::Lost, true).expect_err("not in place");
    assert!(matches!(unwired.error, ApiError::Network(_)));
    let held = unwired.bindings.expect("the device was asked");
    assert_eq!(slots(&held), ["channel-2", "channel-1"]);
}

#[test]
fn a_change_nobody_can_confirm_is_not_in_place() {
    let unwired = save_second_channel(Change::LostAnswer, false).expect_err("not known");
    assert!(matches!(unwired.error, ApiError::Network(_)));
    assert!(unwired.bindings.is_none());
}

/// A daemon that could not write the change to disk still shows it until it
/// restarts, so its refusal stands.
#[test]
fn a_refused_change_is_not_in_place_even_when_the_device_shows_it() {
    let unwired = save_second_channel(Change::Refused, true).expect_err("refused");
    assert!(matches!(unwired.error, ApiError::Http { status: 500, .. }));
    assert!(unwired.bindings.is_none());
}

/// A component library that takes `room` more templates, then refuses.
struct Library {
    made: RefCell<Vec<ComponentTemplate>>,
    room: Cell<usize>,
}

impl HttpTransport for Library {
    fn send(&self, request: HttpRequest) -> HttpTransportFuture<'_> {
        assert_eq!(request.path, "/api/v1/attachments/templates");
        assert_eq!(request.method, HttpMethod::Post);
        let HttpRequestBody::Bytes(bytes) = &request.body else {
            panic!("a template is a JSON body");
        };
        let template: ComponentTemplate = serde_json::from_slice(bytes).expect("a template");
        let status = match self.room.get().checked_sub(1) {
            Some(room) => {
                self.room.set(room);
                self.made.borrow_mut().push(template.clone());
                201
            }
            None => 500,
        };
        let mut data = serde_json::to_value(&template).expect("a template");
        data["led_count"] = json!(template.led_count());
        Box::pin(async move {
            Ok(HttpResponse {
                status,
                headers: Vec::new(),
                body: serde_json::to_vec(&json!({
                    "data": data,
                    "meta": {"api_version": "1.0", "request_id": "test", "timestamp": "1970-01-01T00:00:00Z"}
                }))
                .expect("valid response"),
            })
        })
    }
}

fn library(room: usize) -> Rc<Library> {
    let library = Rc::new(Library {
        made: RefCell::default(),
        room: Cell::new(room),
    });
    install_verified_daemon_connection("http://127.0.0.1:9420", None);
    install_http_transport(library.clone()).expect("library installed");
    library
}

fn ids(placed: &[ComponentBinding]) -> Vec<&str> {
    placed
        .iter()
        .map(|binding| binding.template_id.as_str())
        .collect()
}

#[test]
fn parts_alike_share_one_template_across_rows_and_saves() {
    let daemon = library(usize::MAX);
    let mut known = Vec::new();
    let mut matrix = DraftRow::new_strip(1);
    matrix.kind = ComponentDraft::Matrix { cols: 8, rows: 2 };
    let mut rows = vec![DraftRow::new_strip(30), DraftRow::new_strip(30), matrix];
    rows[1].name = "Shelf".to_owned();

    let first = ready(place_rows("channel-1", &rows, &mut known)).expect("placed");
    assert_eq!(first[0].template_id, first[1].template_id);
    assert_eq!(first[1].name.as_deref(), Some("Shelf"));
    let offsets: Vec<_> = first.iter().map(|binding| binding.led_offset).collect();
    assert_eq!(offsets, [0, 30, 60]);

    // The same channel again, and another with the same strip.
    let again = ready(place_rows("channel-1", &rows, &mut known)).expect("placed");
    assert_eq!(ids(&again), ids(&first));
    let other = ready(place_rows("channel-2", &rows[..1], &mut known)).expect("placed");
    assert_eq!(ids(&other), ids(&first)[..1]);

    let made = daemon.made.borrow();
    let names: Vec<_> = made.iter().map(|template| template.name.as_str()).collect();
    assert_eq!(
        names,
        ["Custom Strip - 30 LEDs", "Custom Matrix - 8\u{d7}2"]
    );
}

/// What was made before a save failed is there for the next try.
#[test]
fn a_retry_makes_only_what_is_still_missing() {
    let daemon = library(1);
    let mut known = Vec::new();
    let rows = [DraftRow::new_strip(10), DraftRow::new_strip(20)];
    ready(place_rows("channel-1", &rows, &mut known)).expect_err("the second is refused");
    daemon.room.set(1);
    ready(place_rows("channel-1", &rows, &mut known)).expect("placed");
    let sizes: Vec<_> = daemon
        .made
        .borrow()
        .iter()
        .map(ComponentTemplate::led_count)
        .collect();
    assert_eq!(sizes, [10, 20]);
}
