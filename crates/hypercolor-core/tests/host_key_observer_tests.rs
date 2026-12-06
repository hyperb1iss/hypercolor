//! The input manager hands its host key observer to every interaction
//! source, however the source came to be registered.

use std::sync::{Arc, Mutex};

use hypercolor_core::input::{
    HostInputFold, HostInputPublishOutcome, HostInputSink, HostKeyHold, HostKeyObserver,
    HostKeyPress, InputData, InputManager, InteractionSource, InteractionSourceRole, ManagedSource,
    ManagedSourceKey, ManagedSourceRole, SourceRoleBinding, SourceSwapTarget,
};
use hypercolor_types::host_input::{
    HostInputBatch, HostInputCapabilities, HostInputEvent, HostKeyIdentity, HostKeySignal,
    HostRepeatEvidence,
};

#[derive(Clone, Default)]
struct Recorder {
    edges: Arc<Mutex<Vec<String>>>,
}

impl Recorder {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.edges.lock().expect("recorder lock"))
    }

    fn record(&self, edge: String) {
        self.edges.lock().expect("recorder lock").push(edge);
    }
}

impl HostKeyObserver for Recorder {
    fn key_pressed(&self, press: HostKeyPress<'_>) -> Option<Box<dyn HostKeyHold>> {
        let key = format!("{} {}", press.source_id, press.key);
        self.record(format!("down {key}"));
        Some(Box::new(RecordedHold {
            recorder: self.clone(),
            key,
            lifted: false,
        }))
    }
}

/// Records whether its key lifted or the fold dropped it still held.
struct RecordedHold {
    recorder: Recorder,
    key: String,
    lifted: bool,
}

impl HostKeyHold for RecordedHold {
    fn release(mut self: Box<Self>, _at_ms: u64) {
        self.lifted = true;
    }
}

impl Drop for RecordedHold {
    fn drop(&mut self) {
        let end = if self.lifted { "up" } else { "dropped" };
        self.recorder.record(format!("{end} {}", self.key));
    }
}

/// A host capture source reduced to its fold, wired the way the platform
/// sources wire theirs.
struct FoldSource {
    name: &'static str,
    fold: HostInputFold,
    running: bool,
}

impl FoldSource {
    fn new(name: &'static str) -> (Self, HostInputSink) {
        let mut fold = HostInputFold::new(16);
        let sink = fold.begin_session(
            name,
            HostInputCapabilities {
                keyboard: true,
                pointer: false,
            },
        );
        (
            Self {
                name,
                fold,
                running: false,
            },
            sink,
        )
    }
}

impl ManagedSource for FoldSource {
    fn name(&self) -> &'static str {
        self.name
    }

    fn start(&mut self) -> anyhow::Result<()> {
        self.running = true;
        Ok(())
    }

    fn stop(&mut self) {
        self.running = false;
        self.fold.end_session();
    }

    fn sample(&mut self) -> anyhow::Result<InputData> {
        Ok(InputData::Interaction(self.fold.sample()))
    }

    fn is_running(&self) -> bool {
        self.running
    }
}

impl SourceRoleBinding for FoldSource {
    type Role = InteractionSourceRole;
}

impl InteractionSource for FoldSource {
    fn set_host_key_observer(&mut self, observer: Option<Arc<dyn HostKeyObserver>>) {
        self.fold.set_key_observer(observer);
    }
}

fn tap(sink: &HostInputSink, key: &str, pressed: bool) {
    let events = [HostInputEvent::Key {
        device: None,
        identity: HostKeyIdentity {
            key: Arc::from(key),
            physical_code: Arc::from(format!("test:{key}")),
        },
        signal: HostKeySignal::Edge {
            pressed,
            repeat: HostRepeatEvidence::NotRepeat,
        },
    }];
    assert_eq!(
        sink.publish(HostInputBatch {
            events: &events,
            pointer: None,
            at_ms: 1,
            device_catalog_generation: 1,
        }),
        HostInputPublishOutcome::Published
    );
}

fn observer(recorder: &Recorder) -> Arc<dyn HostKeyObserver> {
    Arc::new(recorder.clone())
}

#[test]
fn a_source_registered_after_the_observer_reports_to_it() {
    let recorder = Recorder::default();
    let manager = InputManager::new();
    manager.set_host_key_observer(Some(observer(&recorder)));
    let (source, sink) = FoldSource::new("host");
    manager
        .add_source(ManagedSourceRole::interaction(Box::new(source)))
        .expect("host source registers");

    tap(&sink, "a", true);
    tap(&sink, "a", false);

    assert_eq!(recorder.take(), ["down host a", "up host a"]);
}

#[test]
fn a_source_registered_before_the_observer_reports_to_it() {
    let recorder = Recorder::default();
    let manager = InputManager::new();
    let (source, sink) = FoldSource::new("host");
    manager
        .add_source(ManagedSourceRole::interaction(Box::new(source)))
        .expect("host source registers");
    tap(&sink, "a", true);
    assert!(recorder.take().is_empty());

    manager.set_host_key_observer(Some(observer(&recorder)));
    tap(&sink, "b", true);

    assert_eq!(recorder.take(), ["down host b"]);
}

#[test]
fn a_source_swapped_in_reports_to_the_observer_and_the_old_one_lets_go() {
    let recorder = Recorder::default();
    let manager = InputManager::new();
    manager.set_host_key_observer(Some(observer(&recorder)));
    let (mut old, old_sink) = FoldSource::new("old");
    old.start().expect("old source starts");
    manager
        .add_source(ManagedSourceRole::interaction(Box::new(old)))
        .expect("old source registers");
    tap(&old_sink, "a", true);
    assert_eq!(recorder.take(), ["down old a"]);

    let plan = manager
        .plan_source_swap(
            ManagedSourceKey::Interaction,
            SourceSwapTarget::Present { running: true },
        )
        .expect("host source swap plans");
    let (mut replacement, new_sink) = FoldSource::new("new");
    replacement.start().expect("replacement starts");
    let mut replacement = Some(ManagedSourceRole::interaction(Box::new(replacement)));
    let mut prepared = plan.prepare(&mut replacement).expect("swap prepares");
    let retirement = manager
        .commit_source_swap(&mut prepared)
        .expect("swap commits");
    prepared.discard();

    // The replacement reports from the commit on, while the old source is
    // still stopping. Retiring the old one drops its key and no other.
    tap(&new_sink, "b", true);
    assert_eq!(recorder.take(), ["down new b"]);
    retirement.retire();
    assert_eq!(recorder.take(), ["dropped old a"]);
    tap(&new_sink, "b", false);
    assert_eq!(recorder.take(), ["up new b"]);
}

#[test]
fn replacing_the_observer_releases_the_old_one() {
    let first = Recorder::default();
    let second = Recorder::default();
    let manager = InputManager::new();
    manager.set_host_key_observer(Some(observer(&first)));
    let (source, sink) = FoldSource::new("host");
    manager
        .add_source(ManagedSourceRole::interaction(Box::new(source)))
        .expect("host source registers");
    tap(&sink, "a", true);

    manager.set_host_key_observer(Some(observer(&second)));
    tap(&sink, "b", true);

    assert_eq!(first.take(), ["down host a", "dropped host a"]);
    assert_eq!(second.take(), ["down host b"]);
    tap(&sink, "a", false);
    assert!(second.take().is_empty(), "the first observer's key");
}
