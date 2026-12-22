use std::collections::HashMap;

use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::ControlDefinition;
use leptos::prelude::*;

use crate::control_value_json::json_to_control_value;

pub type ControlValueMap = HashMap<String, ControlValue>;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ControlMutationBatch {
    pub(crate) target: String,
    pub(crate) values: ControlValueMap,
}

#[derive(Clone, Copy)]
pub(crate) struct OptimisticControlSession {
    queue: StoredValue<ControlMutationQueue>,
}

#[derive(Default)]
struct ControlMutationQueue {
    pending: Option<ControlMutationBatch>,
    in_flight: Option<ControlMutationBatch>,
    /// The batch in flight was meant for a scene the zone has left. It is
    /// still on the wire, so nothing goes out until it settles, and what it
    /// carries is no longer shown.
    let_go: bool,
}

impl ControlMutationQueue {
    fn insert(&mut self, target: String, name: String, value: ControlValue) {
        self.merge(target, ControlValueMap::from([(name, value)]));
    }

    fn merge(&mut self, target: String, values: ControlValueMap) {
        if values.is_empty() {
            return;
        }
        match self.pending.as_mut() {
            Some(batch) if batch.target == target => {
                merge_control_values(&mut batch.values, &values);
            }
            _ => {
                self.pending = Some(ControlMutationBatch { target, values });
            }
        }
    }

    fn start_flush_for(&mut self, active_target: &str) -> Result<Option<ControlMutationBatch>, ()> {
        if self.in_flight.is_some() {
            return Ok(None);
        }
        let Some(batch) = self.pending.take() else {
            return Ok(None);
        };
        if batch.target != active_target {
            return Err(());
        }
        self.in_flight = Some(batch.clone());
        Ok(Some(batch))
    }

    fn complete_flush(&mut self) -> Option<ControlMutationBatch> {
        if self.pending.is_none() {
            self.in_flight = None;
            None
        } else {
            let next = self.pending.take();
            self.in_flight = next.clone();
            next
        }
    }

    fn retire_flush_for(
        &mut self,
        active_target: &str,
    ) -> Result<Option<ControlMutationBatch>, ()> {
        self.in_flight = None;
        self.let_go = false;
        self.start_flush_for(active_target)
    }

    /// Give up everything unconfirmed, for a scene that took the zone over.
    fn let_go(&mut self) {
        self.pending = None;
        self.let_go = self.in_flight.is_some();
    }

    fn take_pending_for_retry(&mut self, target: &str) -> ControlValueMap {
        match self.pending.take() {
            Some(batch) if batch.target == target => batch.values,
            Some(batch) => {
                self.pending = Some(batch);
                ControlValueMap::new()
            }
            None => ControlValueMap::new(),
        }
    }

    fn reconcile_values(&self, target: &str, mut values: ControlValueMap) -> ControlValueMap {
        let in_flight = self.in_flight.as_ref().filter(|_| !self.let_go);
        for batch in [in_flight, self.pending.as_ref()].into_iter().flatten() {
            if batch.target == target {
                merge_control_values(&mut values, &batch.values);
            }
        }
        values
    }

    /// The edits still waiting when the session closes, if they are meant
    /// for `active_target`, and whether a write is out ahead of them.
    fn part(&mut self, active_target: &str) -> Option<(ControlMutationBatch, bool)> {
        let batch = self.pending.take()?;
        (batch.target == active_target).then_some((batch, self.in_flight.is_some()))
    }

    fn fail_flush(&mut self) {
        self.pending = None;
        self.in_flight = None;
        self.let_go = false;
    }

    fn clear_pending(&mut self) {
        self.pending = None;
    }
}

impl OptimisticControlSession {
    pub(crate) fn new() -> Self {
        Self {
            queue: StoredValue::new(ControlMutationQueue::default()),
        }
    }

    pub(crate) fn admit_raw_update_to(
        self,
        target: String,
        set_values: WriteSignal<ControlValueMap>,
        controls: &[ControlDefinition],
        name: &str,
        value: &serde_json::Value,
    ) {
        let Some(value) = json_to_control_value(name, controls, value) else {
            return;
        };
        set_values.update(|values| {
            values.insert(name.to_owned(), value.clone());
        });
        self.queue.update_value(|queue| {
            queue.insert(target, name.to_owned(), value);
        });
    }

    pub(crate) fn admit_raw_updates_to(
        self,
        target: String,
        set_values: WriteSignal<ControlValueMap>,
        controls: &[ControlDefinition],
        updates: &[(String, serde_json::Value)],
    ) {
        let admitted = normalize_raw_control_updates(controls, updates);
        set_values.update(|values| merge_control_values(values, &admitted));
        self.queue.update_value(|queue| {
            queue.merge(target, admitted);
        });
    }

    pub(crate) fn start_flush_for(
        self,
        active_target: &str,
    ) -> Result<Option<ControlMutationBatch>, ()> {
        self.queue
            .try_update_value(|queue| queue.start_flush_for(active_target))
            .unwrap_or(Ok(None))
    }

    pub(crate) fn complete_flush(self) -> Option<ControlMutationBatch> {
        self.queue
            .try_update_value(ControlMutationQueue::complete_flush)
            .flatten()
    }

    pub(crate) fn retire_flush_for(
        self,
        active_target: &str,
    ) -> Result<Option<ControlMutationBatch>, ()> {
        self.queue
            .try_update_value(|queue| queue.retire_flush_for(active_target))
            .unwrap_or(Ok(None))
    }

    pub(crate) fn take_pending_for_retry(self, target: &str) -> ControlValueMap {
        self.queue
            .try_update_value(|queue| queue.take_pending_for_retry(target))
            .unwrap_or_default()
    }

    pub(crate) fn reconcile_values(self, target: &str, values: ControlValueMap) -> ControlValueMap {
        self.queue
            .with_value(|queue| queue.reconcile_values(target, values))
    }

    pub(crate) fn track_in_flight(self, batch: &ControlMutationBatch) {
        self.queue
            .update_value(|queue| queue.in_flight = Some(batch.clone()));
    }

    pub(crate) fn part(self, active_target: &str) -> Option<(ControlMutationBatch, bool)> {
        self.queue
            .try_update_value(|queue| queue.part(active_target))
            .flatten()
    }

    pub(crate) fn fail_flush(self) {
        let _ = self
            .queue
            .try_update_value(ControlMutationQueue::fail_flush);
    }

    pub(crate) fn let_go(self) {
        let _ = self.queue.try_update_value(ControlMutationQueue::let_go);
    }

    pub(crate) fn is_let_go(self) -> bool {
        self.queue
            .try_with_value(|queue| queue.let_go)
            .unwrap_or(false)
    }

    pub(crate) fn clear_pending(self) {
        let _ = self
            .queue
            .try_update_value(ControlMutationQueue::clear_pending);
    }
}

impl Default for OptimisticControlSession {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn apply_raw_control_update(
    values: &mut ControlValueMap,
    controls: &[ControlDefinition],
    name: &str,
    value: &serde_json::Value,
) {
    if let Some(control_value) = json_to_control_value(name, controls, value) {
        values.insert(name.to_owned(), control_value);
    }
}

pub fn apply_raw_control_updates(
    values: &mut ControlValueMap,
    controls: &[ControlDefinition],
    updates: &[(String, serde_json::Value)],
) {
    for (name, value) in updates {
        apply_raw_control_update(values, controls, name, value);
    }
}

/// Normalize raw edits once at the schema boundary for optimistic state and
/// daemon delivery. Rejected values never enter either destination.
#[must_use]
pub fn normalize_raw_control_updates(
    controls: &[ControlDefinition],
    updates: &[(String, serde_json::Value)],
) -> ControlValueMap {
    updates
        .iter()
        .filter_map(|(name, value)| {
            json_to_control_value(name, controls, value).map(|value| (name.clone(), value))
        })
        .collect()
}

pub fn merge_control_values(values: &mut ControlValueMap, next_values: &ControlValueMap) {
    for (name, value) in next_values {
        values.insert(name.clone(), value.clone());
    }
}

#[cfg(test)]
mod tests {
    use hypercolor_types::control::ControlValue;

    use super::{ControlMutationQueue, ControlValueMap};

    #[test]
    fn a_closing_session_hands_over_only_what_still_waits() {
        let mut queue = ControlMutationQueue::default();
        assert!(queue.part("layer-a").is_none());

        queue.insert("layer-a".into(), "speed".into(), ControlValue::Float(0.5));
        let (batch, behind_another) = queue.part("layer-a").expect("an edit waits");
        assert_eq!(batch.values["speed"], ControlValue::Float(0.5));
        assert!(!behind_another);
        assert!(queue.part("layer-a").is_none());

        queue.insert("layer-a".into(), "speed".into(), ControlValue::Float(0.5));
        queue.start_flush_for("layer-a").expect("valid target");
        queue.insert("layer-a".into(), "speed".into(), ControlValue::Float(0.8));
        let (batch, behind_another) = queue.part("layer-a").expect("a newer edit waits");
        assert_eq!(batch.values["speed"], ControlValue::Float(0.8));
        assert!(behind_another);

        queue.insert("layer-b".into(), "speed".into(), ControlValue::Float(0.1));
        assert!(queue.part("layer-a").is_none());
    }

    #[test]
    fn server_snapshot_preserves_pending_and_in_flight_values_for_its_target() {
        let mut queue = ControlMutationQueue::default();
        queue.insert("layer-a".into(), "speed".into(), ControlValue::Float(0.5));
        queue.start_flush_for("layer-a").expect("valid target");
        queue.insert("layer-a".into(), "speed".into(), ControlValue::Float(0.8));
        let server = ControlValueMap::from([
            ("speed".into(), ControlValue::Float(0.2)),
            ("hue".into(), ControlValue::Int(120)),
        ]);
        let merged = queue.reconcile_values("layer-a", server.clone());
        assert_eq!(merged["speed"], ControlValue::Float(0.8));
        assert_eq!(merged["hue"], ControlValue::Int(120));
        assert_eq!(queue.reconcile_values("layer-b", server.clone()), server);
        queue.complete_flush();
        assert_eq!(
            queue.reconcile_values("layer-a", server.clone())["speed"],
            ControlValue::Float(0.8)
        );
        queue.complete_flush();
        assert_eq!(queue.reconcile_values("layer-a", server.clone()), server);
    }

    #[test]
    fn failed_patch_recovery_accepts_authoritative_values() {
        let mut queue = ControlMutationQueue::default();
        queue.insert("layer-a".into(), "speed".into(), ControlValue::Float(0.5));
        queue.start_flush_for("layer-a").expect("valid target");
        queue.fail_flush();
        assert!(
            queue
                .reconcile_values("layer-a", ControlValueMap::new())
                .is_empty()
        );
    }

    #[test]
    fn in_flight_flush_drains_distinct_newer_keys_in_a_second_batch() {
        let mut queue = ControlMutationQueue::default();
        queue.insert(
            "effect-a".to_owned(),
            "speed".to_owned(),
            ControlValue::Float(0.5),
        );

        let first = queue
            .start_flush_for("effect-a")
            .expect("target should match")
            .expect("first batch should start");
        queue.insert(
            "effect-a".to_owned(),
            "hue".to_owned(),
            ControlValue::Int(120),
        );
        assert_eq!(
            queue.start_flush_for("effect-a"),
            Ok(None),
            "only one batch may run"
        );

        let second = queue
            .complete_flush()
            .expect("edits queued in flight must drain next");
        assert_eq!(first.target, "effect-a");
        assert_eq!(first.values.get("speed"), Some(&ControlValue::Float(0.5)));
        assert_eq!(second.target, "effect-a");
        assert_eq!(second.values.get("hue"), Some(&ControlValue::Int(120)));
        assert!(queue.complete_flush().is_none());
    }

    #[test]
    fn in_flight_edits_still_coalesce_last_write_per_key() {
        let mut queue = ControlMutationQueue::default();
        queue.insert(
            "effect-a".to_owned(),
            "speed".to_owned(),
            ControlValue::Float(0.25),
        );
        let _ = queue
            .start_flush_for("effect-a")
            .expect("target should match")
            .expect("first batch should start");

        queue.insert(
            "effect-a".to_owned(),
            "speed".to_owned(),
            ControlValue::Float(0.5),
        );
        queue.insert(
            "effect-a".to_owned(),
            "speed".to_owned(),
            ControlValue::Float(0.75),
        );

        let second = queue.complete_flush().expect("newest edit should drain");
        assert_eq!(second.values.len(), 1);
        assert_eq!(second.values.get("speed"), Some(&ControlValue::Float(0.75)));
    }

    #[test]
    fn retiring_suspended_a_preserves_and_drains_queued_b_exactly_once() {
        let mut queue = ControlMutationQueue::default();
        queue.insert(
            "zone:layer-a".to_owned(),
            "speed".to_owned(),
            ControlValue::Float(0.25),
        );
        let first = queue
            .start_flush_for("zone:layer-a")
            .expect("A owns the queue")
            .expect("A should start");
        queue.insert(
            "zone:layer-b".to_owned(),
            "speed".to_owned(),
            ControlValue::Float(0.75),
        );

        let second = queue
            .retire_flush_for("zone:layer-b")
            .expect("B owns the queued replacement")
            .expect("B must survive A retirement");

        assert_eq!(first.target, "zone:layer-a");
        assert_eq!(second.target, "zone:layer-b");
        assert_eq!(second.values.get("speed"), Some(&ControlValue::Float(0.75)));
        assert!(queue.complete_flush().is_none());
        assert_eq!(queue.start_flush_for("zone:layer-b"), Ok(None));
    }

    #[test]
    fn failed_flush_discards_every_unconfirmed_optimistic_batch() {
        let mut queue = ControlMutationQueue::default();
        queue.insert(
            "effect-a".to_owned(),
            "speed".to_owned(),
            ControlValue::Float(0.25),
        );
        let _ = queue
            .start_flush_for("effect-a")
            .expect("target should match")
            .expect("first batch should start");
        queue.insert(
            "effect-a".to_owned(),
            "hue".to_owned(),
            ControlValue::Int(120),
        );

        queue.fail_flush();

        assert_eq!(queue.start_flush_for("effect-a"), Ok(None));
        assert!(queue.pending.is_none());
    }

    #[test]
    fn a_flush_let_go_for_another_scene_leaves_the_next_one_alone() {
        // A copied scene has its layers under the same ids, so the target
        // reads the same on both sides of the switch.
        let edit = |queue: &mut ControlMutationQueue, speed| {
            queue.insert(
                "zone:layer".into(),
                "speed".into(),
                ControlValue::Float(speed),
            );
        };
        let mut queue = ControlMutationQueue::default();
        edit(&mut queue, 0.1);
        queue
            .start_flush_for("zone:layer")
            .expect("the target")
            .expect("goes out");

        // The zone goes to another scene while that write is out.
        queue.let_go();
        let shown = ControlValueMap::from([("speed".into(), ControlValue::Float(0.9))]);
        assert_eq!(queue.reconcile_values("zone:layer", shown.clone()), shown);

        // An edit there waits for it: two writes at once could land in
        // either order.
        edit(&mut queue, 0.5);
        assert_eq!(queue.start_flush_for("zone:layer"), Ok(None));
        let next = queue
            .retire_flush_for("zone:layer")
            .expect("the target")
            .expect("the edit made in the scene that is on");
        assert_eq!(next.values["speed"], ControlValue::Float(0.5));
        // It is the one out now, and what is shown keeps it.
        assert_eq!(queue.start_flush_for("zone:layer"), Ok(None));
        let kept = queue.reconcile_values("zone:layer", shown);
        assert_eq!(kept["speed"], ControlValue::Float(0.5));
    }

    #[test]
    fn queued_effect_batch_cannot_flush_under_a_different_effect() {
        let mut queue = ControlMutationQueue::default();
        queue.merge(
            "effect-a".to_owned(),
            ControlValueMap::from([("speed".to_owned(), ControlValue::Float(0.25))]),
        );

        assert!(
            queue.start_flush_for("effect-b").is_err(),
            "switching effects must invalidate the queued owner"
        );
        assert!(
            queue
                .start_flush_for("effect-b")
                .expect("discarded queue should no longer conflict")
                .is_none(),
            "effect A values must never become an effect B request"
        );
    }

    #[test]
    fn owned_effect_batch_preserves_distinct_key_single_flight_ordering() {
        let mut queue = ControlMutationQueue::default();
        queue.merge(
            "effect-a".to_owned(),
            ControlValueMap::from([("speed".to_owned(), ControlValue::Float(0.25))]),
        );
        let first = queue
            .start_flush_for("effect-a")
            .expect("owner should match")
            .expect("first batch should start");
        queue.merge(
            "effect-a".to_owned(),
            ControlValueMap::from([("hue".to_owned(), ControlValue::Int(120))]),
        );

        let second = queue
            .complete_flush()
            .expect("newer distinct key should drain next");
        assert_eq!(first.target, "effect-a");
        assert_eq!(first.values.get("speed"), Some(&ControlValue::Float(0.25)));
        assert_eq!(second.target, "effect-a");
        assert_eq!(second.values.get("hue"), Some(&ControlValue::Int(120)));
        assert!(queue.complete_flush().is_none());
    }
}
