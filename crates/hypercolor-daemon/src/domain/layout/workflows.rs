use std::collections::HashSet;

use hypercolor_core::device::manager::OutputRoutes;
use hypercolor_core::spatial::SpatialEngine;
use hypercolor_types::api::PageInfo;
use hypercolor_types::api::layouts::{
    ApplyLayoutResponse, CreateLayoutRequest, DeleteLayoutResponse, LayoutListResponse,
    LayoutSummary, PreviewLayoutResponse, UpdateLayoutRequest,
};
use hypercolor_types::identity::LayoutId;
use hypercolor_types::scene::Zone;
use hypercolor_types::spatial::{Output, SamplingMode, SpatialLayout};

use crate::domain::DomainError;
use crate::domain::commit::SceneCommit;
use crate::domain::scene::SceneMutation;
use crate::scene_transactions::LayoutUpdateGuard;

use super::{
    LayoutContext, LayoutMutationResult, LayoutMutationTestOperation, LayoutMutationTestPoint,
    LayoutPersistenceStatus, LayoutRuntime, MirroredZoneSave, await_layout_workflow,
    empty_default_layout, layout_store_persistence_error, layout_summary,
    layout_update_domain_error, normalize_layout_name, resolve_layout_key,
    validate_canvas_dimensions, validate_layout_sampling_radii, validate_output_sampling_radii,
};

impl LayoutContext {
    /// Capture authored layouts for portable projection without exposing stores.
    pub(crate) async fn portable_snapshot(
        &self,
    ) -> std::collections::HashMap<String, SpatialLayout> {
        self.catalog.entries().read().await.clone()
    }

    /// List stored layouts in stable display order with bounded pagination.
    pub async fn list(&self, limit: usize, offset: usize, active_only: bool) -> LayoutListResponse {
        let active_layout_id = self.current().id;
        let layouts = self.catalog.entries().read().await;
        let mut items: Vec<LayoutSummary> = layouts
            .values()
            .map(|layout| layout_summary(layout, layout.id == active_layout_id))
            .collect();
        items.sort_by_cached_key(|item| item.name.to_lowercase());
        if active_only {
            items.retain(|layout| layout.is_active);
        }

        let total = items.len();
        let items = items.into_iter().skip(offset).take(limit).collect();
        LayoutListResponse {
            items,
            total: u64::try_from(total).expect("layout count fits in u64"),
            page: Some(PageInfo {
                offset: u64::try_from(offset).expect("layout offset fits in u64"),
                limit: u64::try_from(limit).expect("layout limit fits in u64"),
                has_more: offset.saturating_add(limit) < total,
            }),
        }
    }

    /// Resolve a stored layout by canonical id or exact case-insensitive name.
    ///
    /// # Errors
    ///
    /// Returns not-found or conflict when the selector has no unique match.
    pub async fn resolve(&self, id_or_name: &str) -> Result<SpatialLayout, DomainError> {
        let layouts = self.catalog.entries().read().await;
        let key = resolve_layout_key(&layouts, id_or_name)?;
        Ok(layouts
            .get(&key)
            .expect("resolved layout key must exist")
            .clone())
    }

    pub(crate) async fn get(&self, layout_id: &LayoutId) -> Option<SpatialLayout> {
        self.catalog
            .entries()
            .read()
            .await
            .get(layout_id.as_str())
            .cloned()
    }

    /// Capture the currently published layout.
    #[must_use]
    pub fn current(&self) -> SpatialLayout {
        self.publication.current()
    }

    pub(crate) fn active_layout_id(&self) -> Result<LayoutId, DomainError> {
        LayoutId::new(self.current().id).map_err(|error| {
            DomainError::Internal(anyhow::anyhow!("active layout has an invalid id: {error}"))
        })
    }

    /// Create and durably store one layout.
    ///
    /// # Errors
    ///
    /// Returns validation, conflict, or persistence failures without leaving
    /// an in-memory catalog mutation behind.
    pub async fn create(&self, body: CreateLayoutRequest) -> Result<LayoutSummary, DomainError> {
        let context = self.clone();
        await_layout_workflow(crate::audit_log::spawn_attributed(async move {
            context.create_workflow(body).await
        }))
        .await
    }

    async fn create_workflow(
        &self,
        body: CreateLayoutRequest,
    ) -> Result<LayoutSummary, DomainError> {
        let normalized_name = normalize_layout_name(&body.name)?;
        self.wait_test_hook(
            LayoutMutationTestPoint::BeforeGuard,
            LayoutMutationTestOperation::Create,
            &normalized_name,
        )
        .await;
        let guard = self.acquire_update_guard().await;
        let (canvas_width, canvas_height) = self.render_canvas.get();

        let mut layouts = self.catalog.entries().write().await;
        if layouts
            .values()
            .any(|layout| layout.name.eq_ignore_ascii_case(&normalized_name))
        {
            return Err(DomainError::conflict(format!(
                "Layout already exists: {normalized_name}"
            )));
        }

        let mutation_reference = normalized_name.clone();
        let id = format!("layout_{}", uuid::Uuid::now_v7());
        let layout = SpatialLayout {
            id: id.clone(),
            name: normalized_name,
            description: body.description,
            canvas_width,
            canvas_height,
            zones: Vec::new(),
            default_sampling_mode: SamplingMode::Bilinear,
            default_edge_behavior: hypercolor_types::spatial::EdgeBehavior::Clamp,
            version: 1,
        };
        let summary = layout_summary(&layout, false);
        layouts.insert(id.clone(), layout);
        drop(layouts);
        self.wait_test_hook(
            LayoutMutationTestPoint::AfterMemoryMutation,
            LayoutMutationTestOperation::Create,
            &mutation_reference,
        )
        .await;

        if let Err(error) = self.catalog.persist().await {
            self.catalog.entries().write().await.remove(&id);
            let rollback = self
                .catalog
                .persist()
                .await
                .err()
                .map(|error| format!("layout store rollback failed: {error}"));
            drop(guard);
            return Err(layout_store_persistence_error("create", error, rollback));
        }
        self.publish_layout_changed(None, id);
        drop(guard);
        self.wait_test_hook(
            LayoutMutationTestPoint::AfterWorkflow,
            LayoutMutationTestOperation::Create,
            &mutation_reference,
        )
        .await;
        Ok(summary)
    }

    /// Update and durably store one selected layout.
    ///
    /// # Errors
    ///
    /// Returns selector, validation, or persistence failures. Failed writes
    /// restore the previous catalog entry before the method returns.
    pub async fn update(
        &self,
        devices: &crate::domain::context::DeviceContext,
        selector: String,
        body: UpdateLayoutRequest,
    ) -> Result<LayoutSummary, DomainError> {
        let context = self.clone();
        let runtime = devices.layout_runtime();
        await_layout_workflow(crate::audit_log::spawn_attributed(async move {
            context.update_workflow(&selector, body, &runtime).await
        }))
        .await
    }

    async fn update_workflow(
        &self,
        selector: &str,
        body: UpdateLayoutRequest,
        runtime: &LayoutRuntime,
    ) -> Result<LayoutSummary, DomainError> {
        if let Some(zones) = &body.zones {
            for output in zones {
                validate_output_sampling_radii(output)?;
            }
        }
        self.wait_test_hook(
            LayoutMutationTestPoint::BeforeGuard,
            LayoutMutationTestOperation::Update,
            selector,
        )
        .await;
        let guard = self.acquire_update_guard().await;
        let routes = if body.zones.is_some() {
            Some(self.output_routes(runtime).await)
        } else {
            None
        };
        let active_layout_id = self.current().id;
        let mut layouts = self.catalog.entries().write().await;
        let key = resolve_layout_key(&layouts, selector)?;
        let existing = layouts
            .get(&key)
            .expect("resolved layout key must exist")
            .clone();

        let UpdateLayoutRequest {
            name,
            description,
            zones,
        } = body;
        let previous_zones = zones.as_ref().map(|_| existing.zones.clone());
        let updated_zones_for_exclusions = zones.clone();
        let layout_id = existing.id.clone();
        let previous_layout = existing.clone();
        let mut updated = existing;
        if let Some(name) = name {
            updated.name = normalize_layout_name(&name)?;
        }
        updated.description = description;
        if let (Some(zones), Some(routes)) = (zones, routes) {
            super::validate_placement_changes(&routes, &updated.zones, &zones)?;
            updated.zones = zones;
        }
        SpatialEngine::try_new(updated.clone())
            .map_err(|error| DomainError::validation(error.to_string()))?;

        let summary = layout_summary(&updated, updated.id == active_layout_id);
        layouts.insert(key, updated);
        drop(layouts);
        self.wait_test_hook(
            LayoutMutationTestPoint::AfterMemoryMutation,
            LayoutMutationTestOperation::Update,
            &layout_id,
        )
        .await;

        if let Err(error) = self.catalog.persist().await {
            self.catalog
                .entries()
                .write()
                .await
                .insert(layout_id.clone(), previous_layout);
            let rollback = self
                .catalog
                .persist()
                .await
                .err()
                .map(|error| format!("layout store rollback failed: {error}"));
            drop(guard);
            return Err(layout_store_persistence_error("update", error, rollback));
        }
        if let (Some(previous_zones), Some(updated_zones)) =
            (previous_zones, updated_zones_for_exclusions)
        {
            self.exclusions
                .reconcile_layout(&layout_id, &previous_zones, &updated_zones)
                .await;
        }
        self.publish_layout_changed(None, layout_id.clone());
        drop(guard);
        self.wait_test_hook(
            LayoutMutationTestPoint::AfterWorkflow,
            LayoutMutationTestOperation::Update,
            &layout_id,
        )
        .await;
        Ok(summary)
    }

    pub(crate) async fn validate_layout_change(
        &self,
        runtime: &LayoutRuntime,
        layout: &SpatialLayout,
    ) -> Result<(), DomainError> {
        super::validate_placement_changes(
            &self.output_routes(runtime).await,
            &self.current().zones,
            &layout.zones,
        )
    }

    pub(crate) async fn apply(
        &self,
        selector: String,
        runtime: LayoutRuntime,
    ) -> Result<LayoutMutationResult<ApplyLayoutResponse>, DomainError> {
        let context = self.clone();
        await_layout_workflow(crate::audit_log::spawn_attributed(async move {
            context.apply_workflow(&selector, &runtime).await
        }))
        .await
    }

    async fn apply_workflow(
        &self,
        selector: &str,
        runtime: &LayoutRuntime,
    ) -> Result<LayoutMutationResult<ApplyLayoutResponse>, DomainError> {
        self.wait_test_hook(
            LayoutMutationTestPoint::BeforeGuard,
            LayoutMutationTestOperation::Apply,
            selector,
        )
        .await;
        let guard = self.acquire_update_guard().await;
        let previous_active_id = self.current().id;
        let mut layout = self.resolve(selector).await?;
        self.validate_layout_change(runtime, &layout).await?;
        self.render_canvas.stamp(&mut layout);
        self.admit_persisted_update_under_guard(&guard, layout.clone(), runtime)
            .await
            .map_err(layout_update_domain_error)?;
        self.publish_layout_changed(Some(previous_active_id), layout.id.clone());
        drop(guard);
        let persistence = self.converge_persisted_update(runtime).await;
        self.wait_test_hook(
            LayoutMutationTestPoint::AfterWorkflow,
            LayoutMutationTestOperation::Apply,
            &layout.id,
        )
        .await;
        Ok(LayoutMutationResult {
            data: ApplyLayoutResponse {
                layout,
                applied: true,
                persistence_pending: persistence == LayoutPersistenceStatus::Pending,
            },
            persistence,
        })
    }

    /// Carry a Studio save on a primary zone that follows the active
    /// layout into that layout.
    ///
    /// Effect applies, layout publications, and the startup restore
    /// rebuild such a zone from the active layout, so a placement saved
    /// only on the zone is lost at the next rebuild. Only what the save
    /// changed travels: for every output whose placement differs between
    /// `before` and `after`, the placement fields are copied by output id
    /// onto the stored entry and onto the published layout, wherever each
    /// already holds that output. Outputs the zone holds that neither
    /// layout knows (members assigned in Studio) are added to both, as the
    /// startup restore would. Nothing is removed, output order and every
    /// other field stay as they were, auto-layout exclusions are left
    /// alone, and a stored edit that was never applied stays stored and
    /// unapplied. An active layout with no stored entry is only published.
    ///
    /// The stored entry is persisted first, then the published layout goes
    /// out under the caller's guard; a rejected publication restores the
    /// stored entry. Answers whether a layout was published and what that
    /// publication committed to the scene. The caller runs connectivity
    /// convergence only after releasing the guard, because that pass takes
    /// the guard itself.
    ///
    /// # Errors
    ///
    /// Persistence and publication failures, after the stored entry has
    /// been rolled back, or naming the rollback failure as well when it
    /// could not be.
    pub(crate) async fn mirror_primary_zone_save_under_guard(
        &self,
        guard: &LayoutUpdateGuard,
        before: &[Output],
        after: &[Output],
        runtime: &LayoutRuntime,
    ) -> Result<MirroredZoneSave, DomainError> {
        let current = self.current();
        let layout_id = current.id.clone();
        let stored = self.catalog.entries().read().await.get(&layout_id).cloned();

        let mut published = current.clone();
        let mut stored_next = stored.clone();
        for saved in after {
            let moved = before
                .iter()
                .find(|output| output.id == saved.id)
                .is_none_or(|output| placement_differs(output, saved));
            let in_published = copy_placement_if_held(&mut published, saved, moved);
            let in_stored = stored_next
                .as_mut()
                .is_some_and(|layout| copy_placement_if_held(layout, saved, moved));
            if !in_published && !in_stored {
                published.zones.push(saved.clone());
                if let Some(layout) = stored_next.as_mut() {
                    layout.zones.push(saved.clone());
                }
            }
        }

        if published.zones.len() != current.zones.len() {
            validate_mirrors(
                &self.output_routes(runtime).await,
                &current,
                &published,
                stored.as_ref(),
                stored_next.as_ref(),
            )?;
        }
        let stored_changed = stored_next != stored;
        let published_changed = published != current;
        if stored_changed && let Some(layout) = stored_next {
            self.catalog
                .entries()
                .write()
                .await
                .insert(layout_id.clone(), layout);
            if let Err(error) = self.catalog.persist().await {
                let rollback = self
                    .restore_catalog_entry(&layout_id, stored.clone())
                    .await
                    .err()
                    .map(|error| format!("layout store rollback failed: {error}"));
                return Err(layout_store_persistence_error(
                    "zone layout save",
                    error,
                    rollback,
                ));
            }
        }
        let mut receipt = None;
        if published_changed {
            match self
                .admit_persisted_update_under_guard(guard, published, runtime)
                .await
            {
                Ok(committed) => receipt = committed,
                Err(error) => {
                    if stored_changed
                        && let Err(rollback_error) =
                            self.restore_catalog_entry(&layout_id, stored).await
                    {
                        return Err(DomainError::Internal(anyhow::anyhow!(
                            "{error}; layout store rollback failed: {rollback_error}"
                        )));
                    }
                    return Err(layout_update_domain_error(error));
                }
            }
        }

        if stored_changed || published_changed {
            self.publish_layout_changed(None, layout_id);
        }
        Ok(MirroredZoneSave {
            published: published_changed,
            scene_commit: receipt,
        })
    }

    /// Commit a membership edit on a primary zone that follows the active
    /// layout, carrying the edit into that layout in the same commit.
    ///
    /// Scene activations, layout publications, effect applies, and the
    /// startup restore rebuild such a zone from the active layout, so an
    /// output placed in the zone alone is gone at the next rebuild. Only
    /// the edit travels, on the published layout and on the stored entry
    /// alike:
    ///
    /// - Each output in `placed` arrived in the zone or moved there. Where
    ///   a layout already holds it, the placement is copied onto that copy
    ///   and nothing else, as a layout Save does. Where it does not, the
    ///   output is put at its index in the zone.
    /// - Each output in `left` leaves by id when it is a screen. A light
    ///   stays unless another placement now drives its LEDs. Taking a light out of a zone
    ///   does not take its device out of the rig, where an untargeted
    ///   device would be disconnected. Nothing yet records "in the rig,
    ///   not in this scene's zone", so the next rebuild brings such a
    ///   light back to the zone.
    ///
    /// Whatever else either layout holds stays as it was: a stored edit
    /// that was never applied stays stored and unapplied, an output the
    /// zone holds that neither layout knows is not adopted by an edit
    /// that does not name it, and auto-layout exclusions are left alone.
    /// An active layout with no stored entry is only published.
    ///
    /// The stored entry is persisted first. The published layout is then
    /// replaced inside the scene commit, so the zone and the layout it
    /// follows change at one revision and no rebuild reads one without
    /// the other. The renderer keeps its own copy of the published layout
    /// until the next layout publication, as it does after any membership
    /// edit: the zone it renders carries its own outputs.
    ///
    /// # Errors
    ///
    /// A layout the edit leaves invalid, a layout store that will not
    /// persist, or the refusal of the scene commit, each after the stored
    /// entry has been put back, or naming the rollback failure as well
    /// when it could not be.
    pub(crate) async fn commit_member_edit_under_guard(
        &self,
        guard: &LayoutUpdateGuard,
        mutation: SceneMutation,
        left: &[String],
        placed: &[(usize, Output)],
        routes: &OutputRoutes,
    ) -> Result<SceneCommit, DomainError> {
        // An unassigned light normally stays in the layout. Once its LEDs
        // have a new owner, bringing it back on realignment would duplicate
        // that owner. Only retire outputs from the published layout.
        let current = self.current();
        let held = mutation
            .scenes()
            .zone_records()
            .iter()
            .flat_map(|zone| &zone.layout.zones)
            .collect::<Vec<_>>();
        let retired: Vec<_> = current
            .zones
            .iter()
            .filter(|old| {
                !held.iter().any(|output| output.id == old.id)
                    && held.iter().any(|output| {
                        (left.contains(&old.id) || placed.iter().any(|(_, p)| p.id == output.id))
                            && routes.overlap(old, output)
                    })
            })
            .collect();
        self.commit_with_layout_under_guard(guard, mutation, routes, "membership edit", |layout| {
            layout.zones.retain(|output| {
                !retired.iter().any(|old| {
                    old.id == output.id
                        && old.shares_segment(output)
                        && old.led_run() == output.led_run()
                })
            });
            apply_member_edit(layout, left, placed);
        })
        .await
    }

    /// Commit the deletion of the rig's last custom zone, writing what the
    /// primary zone holds into the active layout in the same commit.
    ///
    /// The primary zone follows the active layout from this commit on, and
    /// the layout still describes the rig as it was before it was split. Left
    /// alone, the next rebuild would put back members and placements the user
    /// has since changed, and hand the deleted zone's outputs to the primary
    /// zone. So the layout takes the zone's outputs as they are and no other,
    /// and the devices it loses are kept out of automatic layout, or the next
    /// discovery sweep would bring them back. An edit of the stored layout
    /// that was never applied stays in it; see [`take_followed`].
    ///
    /// `mutation` has already deleted `deleted`.
    ///
    /// # Errors
    ///
    /// As [`Self::commit_member_edit_under_guard`].
    pub(crate) async fn commit_followed_zone_under_guard(
        &self,
        guard: &LayoutUpdateGuard,
        mut mutation: SceneMutation,
        deleted: &Zone,
        runtime: &LayoutRuntime,
    ) -> Result<SceneCommit, DomainError> {
        let Some(followed) = mutation
            .scenes()
            .followed_primary_zone()
            .map(|zone| zone.layout.clone())
        else {
            return self.publication.scenes().commit_mutation(mutation).await;
        };
        let current = self.current();
        let take_zone = |layout: &mut SpatialLayout| take_followed(layout, &current, &followed);
        let mut next = current.clone();
        take_zone(&mut next);
        mutation.realign_primary_layout(&next);
        let commit = self
            .commit_with_layout_under_guard(
                guard,
                mutation,
                &self.output_routes(runtime).await,
                "zone deletion",
                take_zone,
            )
            .await?;
        let held = [current.zones, deleted.layout.zones.clone()].concat();
        self.exclusions
            .reconcile_layout(&current.id, &held, &next.zones)
            .await;
        Ok(commit)
    }

    /// Commit a scene mutation and an edit of the active layout as one: the
    /// stored entry is persisted first, and the published layout is replaced
    /// inside the commit.
    async fn commit_with_layout_under_guard(
        &self,
        guard: &LayoutUpdateGuard,
        mut mutation: SceneMutation,
        routes: &OutputRoutes,
        operation: &'static str,
        edit: impl Fn(&mut SpatialLayout),
    ) -> Result<SceneCommit, DomainError> {
        let current = self.current();
        let layout_id = current.id.clone();
        let stored = self.catalog.entries().read().await.get(&layout_id).cloned();

        let mut published = current.clone();
        edit(&mut published);
        let mut stored_next = stored.clone();
        if let Some(layout) = stored_next.as_mut() {
            edit(layout);
        }
        validate_mirrors(
            routes,
            &current,
            &published,
            stored.as_ref(),
            stored_next.as_ref(),
        )?;

        let stored_changed = stored_next != stored;
        let published_changed = published != current;
        if published_changed {
            let engine = SpatialEngine::try_new(published)
                .map_err(|error| DomainError::validation(error.to_string()))?;
            mutation.replace_layout_at_commit(guard, self.publication.spatial.clone(), engine);
        }
        if stored_changed && let Some(layout) = stored_next {
            self.catalog
                .entries()
                .write()
                .await
                .insert(layout_id.clone(), layout);
            if let Err(error) = self.catalog.persist().await {
                let rollback = self
                    .restore_catalog_entry(&layout_id, stored.clone())
                    .await
                    .err()
                    .map(|error| format!("layout store rollback failed: {error}"));
                return Err(layout_store_persistence_error(operation, error, rollback));
            }
        }

        match self.publication.scenes().commit_mutation(mutation).await {
            Ok(commit) => {
                if stored_changed || published_changed {
                    self.publish_layout_changed(None, layout_id);
                }
                Ok(commit)
            }
            Err(error) => {
                if stored_changed
                    && let Err(rollback_error) =
                        self.restore_catalog_entry(&layout_id, stored).await
                {
                    return Err(DomainError::Internal(anyhow::anyhow!(
                        "{error}; layout store rollback failed: {rollback_error}"
                    )));
                }
                Err(error)
            }
        }
    }

    async fn restore_catalog_entry(
        &self,
        layout_id: &str,
        previous: Option<SpatialLayout>,
    ) -> anyhow::Result<()> {
        {
            let mut layouts = self.catalog.entries().write().await;
            match previous {
                Some(previous) => {
                    layouts.insert(layout_id.to_owned(), previous);
                }
                None => {
                    layouts.remove(layout_id);
                }
            }
        }
        self.catalog.persist().await
    }

    pub(crate) async fn preview(
        &self,
        layout: SpatialLayout,
        runtime: LayoutRuntime,
    ) -> Result<PreviewLayoutResponse, DomainError> {
        let context = self.clone();
        await_layout_workflow(crate::audit_log::spawn_attributed(async move {
            context.preview_workflow(layout, &runtime).await
        }))
        .await
    }

    async fn preview_workflow(
        &self,
        layout: SpatialLayout,
        runtime: &LayoutRuntime,
    ) -> Result<PreviewLayoutResponse, DomainError> {
        validate_layout_sampling_radii(&layout).map_err(DomainError::validation)?;
        self.wait_test_hook(
            LayoutMutationTestPoint::BeforeGuard,
            LayoutMutationTestOperation::Preview,
            &layout.id,
        )
        .await;
        let guard = self.acquire_update_guard().await;
        let reference = layout.id.clone();
        self.validate_layout_change(runtime, &layout).await?;
        self.publication
            .apply_prepared_under_guard(&guard, layout)
            .await
            .map_err(layout_update_domain_error)?;
        drop(guard);
        self.wait_test_hook(
            LayoutMutationTestPoint::AfterRendererMutation,
            LayoutMutationTestOperation::Preview,
            &reference,
        )
        .await;
        self.sync_connectivity(runtime.discovery().clone(), None)
            .await;
        self.wait_test_hook(
            LayoutMutationTestPoint::AfterWorkflow,
            LayoutMutationTestOperation::Preview,
            &reference,
        )
        .await;
        Ok(PreviewLayoutResponse { previewing: true })
    }

    pub(crate) async fn delete(
        &self,
        selector: String,
        runtime: LayoutRuntime,
    ) -> Result<LayoutMutationResult<DeleteLayoutResponse>, DomainError> {
        let context = self.clone();
        await_layout_workflow(crate::audit_log::spawn_attributed(async move {
            context.delete_workflow(&selector, &runtime).await
        }))
        .await
    }

    async fn delete_workflow(
        &self,
        selector: &str,
        runtime: &LayoutRuntime,
    ) -> Result<LayoutMutationResult<DeleteLayoutResponse>, DomainError> {
        self.wait_test_hook(
            LayoutMutationTestPoint::BeforeGuard,
            LayoutMutationTestOperation::Delete,
            selector,
        )
        .await;
        let guard = self.acquire_update_guard().await;
        let active_layout = self.current();
        let layouts = self.catalog.entries().read().await;
        let key = resolve_layout_key(&layouts, selector)?;
        let next_active_layout = if key == active_layout.id {
            Some(
                layouts
                    .values()
                    .filter(|layout| layout.id != key)
                    .min_by(|left, right| left.name.cmp(&right.name).then(left.id.cmp(&right.id)))
                    .cloned()
                    .unwrap_or_else(|| empty_default_layout(&active_layout)),
            )
        } else {
            None
        };
        drop(layouts);
        if let Some(layout) = &next_active_layout {
            self.validate_layout_change(runtime, layout).await?;
        }
        let removed_layout = self
            .catalog
            .entries()
            .write()
            .await
            .remove(&key)
            .expect("resolved layout key must exist under the update guard");
        self.wait_test_hook(
            LayoutMutationTestPoint::AfterMemoryMutation,
            LayoutMutationTestOperation::Delete,
            &key,
        )
        .await;

        let next_active_id = next_active_layout.as_ref().map(|layout| layout.id.clone());
        let active_layout_changed = next_active_layout.is_some();
        if let Some(layout) = next_active_layout
            && let Err(error) = self
                .admit_persisted_update_under_guard(&guard, layout, runtime)
                .await
        {
            self.catalog
                .entries()
                .write()
                .await
                .insert(key.clone(), removed_layout);
            drop(guard);
            return Err(layout_update_domain_error(error));
        }

        if let Err(error) = self.catalog.persist().await {
            self.catalog
                .entries()
                .write()
                .await
                .insert(key.clone(), removed_layout);
            let mut rollback_errors = Vec::new();
            if let Err(rollback_error) = self.catalog.persist().await {
                rollback_errors.push(format!("layout store rollback failed: {rollback_error}"));
            }
            if active_layout_changed
                && let Err(rollback_error) = self
                    .admit_persisted_update_under_guard(&guard, active_layout, runtime)
                    .await
            {
                rollback_errors.push(format!("active layout rollback failed: {rollback_error}"));
            }
            drop(guard);
            if active_layout_changed
                && self.converge_persisted_update(runtime).await == LayoutPersistenceStatus::Pending
            {
                rollback_errors
                    .push("active layout rollback persistence remains pending".to_owned());
            }
            return Err(layout_store_persistence_error(
                "delete",
                error,
                rollback_errors,
            ));
        }

        self.exclusions.remove_layout(&key).await;
        match next_active_id {
            Some(next_active_id) => {
                self.publish_layout_changed(Some(key.clone()), next_active_id);
            }
            None => self.publish_layout_changed(None, key.clone()),
        }
        drop(guard);
        let persistence = if active_layout_changed {
            self.converge_persisted_update(runtime).await
        } else {
            LayoutPersistenceStatus::Synchronized
        };
        self.wait_test_hook(
            LayoutMutationTestPoint::AfterWorkflow,
            LayoutMutationTestOperation::Delete,
            &key,
        )
        .await;
        Ok(LayoutMutationResult {
            data: DeleteLayoutResponse {
                id: key,
                deleted: true,
                persistence_pending: persistence == LayoutPersistenceStatus::Pending,
            },
            persistence,
        })
    }

    pub(crate) async fn resize_active_canvas(
        &self,
        width: u32,
        height: u32,
    ) -> Result<bool, DomainError> {
        let reference = format!("{width}x{height}");
        self.wait_test_hook(
            LayoutMutationTestPoint::BeforeGuard,
            LayoutMutationTestOperation::ConfigResize,
            &reference,
        )
        .await;
        validate_canvas_dimensions(width, height)?;
        let guard = self.acquire_update_guard().await;
        let current = self.current();
        let previous = self.render_canvas.get();
        if previous == (width, height)
            && current.canvas_width == width
            && current.canvas_height == height
        {
            return Ok(false);
        }
        // The render resolution moves first, so the active layout and every
        // stored one land on it together and none keeps a size of its own.
        self.render_canvas.set(width, height);
        let mut updated = current;
        updated.canvas_width = width;
        updated.canvas_height = height;
        if let Err(error) = self
            .publication
            .apply_prepared_under_guard(&guard, updated.clone())
            .await
        {
            self.render_canvas.set(previous.0, previous.1);
            return Err(layout_update_domain_error(error));
        }

        let persisted_layout_updated = {
            let mut layouts = self.catalog.entries().write().await;
            super::stamp_catalog(&mut layouts, &self.render_canvas) > 0
        };
        self.wait_test_hook(
            LayoutMutationTestPoint::AfterMemoryMutation,
            LayoutMutationTestOperation::ConfigResize,
            &reference,
        )
        .await;
        if persisted_layout_updated {
            self.persist_catalog_best_effort().await;
            self.publish_layout_changed(None, updated.id);
        }
        self.wait_test_hook(
            LayoutMutationTestPoint::AfterWorkflow,
            LayoutMutationTestOperation::ConfigResize,
            &reference,
        )
        .await;
        drop(guard);
        Ok(true)
    }

    pub(crate) async fn prune_targets(
        &self,
        target_ids: HashSet<String>,
        mutation_reference: &str,
    ) -> Result<(), DomainError> {
        self.wait_test_hook(
            LayoutMutationTestPoint::BeforeGuard,
            LayoutMutationTestOperation::SimulatorPrune,
            mutation_reference,
        )
        .await;
        let guard = self.acquire_update_guard().await;
        let previous_layouts = self.catalog.entries().read().await.clone();
        let mut pruned_layout_ids = Vec::new();
        {
            let mut layouts = self.catalog.entries().write().await;
            for layout in layouts.values_mut() {
                let zone_count = layout.zones.len();
                layout
                    .zones
                    .retain(|zone| !target_ids.contains(zone.device_id.as_str()));
                if layout.zones.len() == zone_count {
                    continue;
                }
                pruned_layout_ids.push(layout.id.clone());
            }
        }
        self.wait_test_hook(
            LayoutMutationTestPoint::AfterMemoryMutation,
            LayoutMutationTestOperation::SimulatorPrune,
            mutation_reference,
        )
        .await;
        if let Err(error) = self.catalog.persist().await {
            *self.catalog.entries().write().await = previous_layouts;
            return Err(layout_store_persistence_error("device removal", error, []));
        }
        for layout_id in &pruned_layout_ids {
            let updated = self.catalog.entries().read().await.get(layout_id).cloned();
            if let (Some(previous), Some(updated)) = (previous_layouts.get(layout_id), updated) {
                self.exclusions
                    .reconcile_layout(layout_id, &previous.zones, &updated.zones)
                    .await;
            }
        }
        let active_layout = {
            let mut active = self.current();
            let previous = active.zones.clone();
            let before = active.zones.len();
            active
                .zones
                .retain(|output| !target_ids.contains(&output.device_id));
            if before != active.zones.len() {
                self.exclusions
                    .reconcile_layout(&active.id, &previous, &active.zones)
                    .await;
            }
            (before != active.zones.len()).then_some(active)
        };
        self.exclusions
            .persist_durable()
            .await
            .map_err(DomainError::Internal)?;
        let active_layout_error = if let Some(layout) = active_layout {
            self.publication
                .apply_prepared_under_guard(&guard, layout)
                .await
                .err()
                .map(layout_update_domain_error)
        } else {
            None
        };
        for layout_id in pruned_layout_ids {
            self.publish_layout_changed(None, layout_id);
        }
        drop(guard);
        active_layout_error.map_or(Ok(()), Err)
    }
}

/// The catalog can contain unapplied edits. Check each copy against its own
/// starting point before either one is written.
fn validate_mirrors(
    routes: &OutputRoutes,
    current: &SpatialLayout,
    published: &SpatialLayout,
    stored: Option<&SpatialLayout>,
    stored_next: Option<&SpatialLayout>,
) -> Result<(), DomainError> {
    super::validate_placement_changes(routes, &current.zones, &published.zones)?;
    if let (Some(before), Some(after)) = (stored, stored_next) {
        super::validate_placement_changes(routes, &before.zones, &after.zones)?;
    }
    Ok(())
}

/// Give a copy of the active layout what the zone that follows it holds.
///
/// The published copy takes the zone's outputs as they are. The stored copy
/// may have edits that were saved and never applied, so an output whose
/// stored copy is not the published one stays as it was saved, or stays out,
/// and one that only the stored copy has stays in.
fn take_followed(layout: &mut SpatialLayout, published: &SpatialLayout, followed: &SpatialLayout) {
    // LED positions are derived, and a stored output may not carry them.
    let held = |layout: &SpatialLayout, id: &str| {
        let output = layout.zones.iter().find(|output| output.id == id);
        output.cloned().map(|output| Output {
            led_positions: Vec::new(),
            ..output
        })
    };
    let mut zones = Vec::new();
    for output in &followed.zones {
        let saved = layout.zones.iter().find(|saved| saved.id == output.id);
        if held(layout, &output.id) == held(published, &output.id) {
            zones.push(output.clone());
        } else {
            zones.extend(saved.cloned());
        }
    }
    let only_saved = |output: &&Output| {
        held(published, &output.id).is_none() && held(followed, &output.id).is_none()
    };
    zones.extend(layout.zones.iter().filter(only_saved).cloned());
    layout.zones = zones;
    if layout.default_sampling_mode == published.default_sampling_mode {
        layout
            .default_sampling_mode
            .clone_from(&followed.default_sampling_mode);
    }
    if layout.default_edge_behavior == published.default_edge_behavior {
        layout.default_edge_behavior = followed.default_edge_behavior;
    }
}

/// Apply a membership edit to one layout. A screen that left its zone
/// leaves the layout; a light that left stays in the rig. Each output that
/// arrived or moved has its placement copied onto the copy the layout
/// holds, or is put at its index in the zone, lowest first, when the
/// layout holds none.
fn apply_member_edit(layout: &mut SpatialLayout, left: &[String], placed: &[(usize, Output)]) {
    layout.zones.retain(|output| {
        !(left.contains(&output.id) && hypercolor_core::spatial::is_display_zone(output))
    });
    let mut placed = placed.iter().collect::<Vec<_>>();
    placed.sort_by_key(|(index, _)| *index);
    for (index, output) in placed {
        if !copy_placement_if_held(layout, output, true) {
            let index = (*index).min(layout.zones.len());
            layout.zones.insert(index, output.clone());
        }
    }
}

/// Whether the fields a zone layout save carries differ between two copies
/// of one output.
fn placement_differs(before: &Output, after: &Output) -> bool {
    before.position != after.position
        || before.size != after.size
        || before.rotation.to_bits() != after.rotation.to_bits()
        || before.scale.to_bits() != after.scale.to_bits()
        || before.orientation != after.orientation
}

/// Copy a saved placement onto `layout`'s copy of the output when `moved`.
/// Returns whether `layout` holds the output at all.
fn copy_placement_if_held(layout: &mut SpatialLayout, saved: &Output, moved: bool) -> bool {
    let Some(output) = layout.zones.iter_mut().find(|output| output.id == saved.id) else {
        return false;
    };
    if moved {
        output.position = saved.position;
        output.size = saved.size;
        output.rotation = saved.rotation;
        output.scale = saved.scale;
        output.orientation = saved.orientation;
    }
    true
}

#[cfg(all(test, feature = "persistence-test-hooks"))]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use hypercolor_core::bus::HypercolorBus;
    use hypercolor_core::scene::SceneManager;
    use hypercolor_core::spatial::SpatialEngine;
    use hypercolor_types::spatial::{
        EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
        StripDirection,
    };

    use crate::domain::DomainError;
    use crate::domain::layout::LayoutContext;
    use crate::domain::scene::SceneService;
    use crate::domain::spatial::SpatialService;
    use crate::scene_transactions::SceneTransactionQueue;

    fn strip(id: &str) -> Output {
        Output {
            id: id.to_owned(),
            name: id.to_owned(),
            device_id: "mock:controller".to_owned(),
            zone_name: Some(id.to_owned()),
            position: NormalizedPosition::new(0.5, 0.5),
            size: NormalizedPosition::new(0.5, 0.1),
            rotation: 0.0,
            scale: 1.0,
            display_order: 0,
            orientation: None,
            topology: LedTopology::Strip {
                count: 4,
                direction: StripDirection::LeftToRight,
            },
            led_positions: Vec::new(),
            led_mapping: None,
            sampling_mode: None,
            edge_behavior: None,
            shape: None,
            shape_preset: None,
            attachment: None,
            brightness: None,
        }
    }

    /// A scene commit refused after the layout store took a membership
    /// edit puts the stored layout back, and the published layout, which
    /// only the commit replaces, never moves.
    #[tokio::test]
    async fn a_refused_commit_takes_a_member_edit_back_out_of_the_layout_store() {
        let tmp = tempfile::tempdir().expect("tempdir should be created");
        let layouts_path = tmp.path().join("layouts.json");
        let layout = SpatialLayout {
            id: "rig".to_owned(),
            name: "Rig".to_owned(),
            description: None,
            canvas_width: 640,
            canvas_height: 480,
            zones: vec![strip("a"), strip("b")],
            default_sampling_mode: SamplingMode::Bilinear,
            default_edge_behavior: EdgeBehavior::Clamp,
            version: 1,
        };
        let scenes = SceneService::in_memory(
            SceneManager::with_default_layout(layout.clone()),
            Arc::new(HypercolorBus::new()),
        );
        let spatial = SpatialService::new(SpatialEngine::new(layout.clone()));
        let context = LayoutContext::new_test_context(
            HashMap::from([(layout.id.clone(), layout.clone())]),
            layouts_path.clone(),
            HashMap::new(),
            tmp.path().join("layout-auto-exclusions.json"),
            spatial.clone(),
            scenes.clone(),
            SceneTransactionQueue::default(),
            tmp.path().join("runtime-state.json"),
        );
        let published = spatial.layout();
        let guard = context.acquire_update_guard().await;
        let stale = scenes.begin_mutation().await;
        let bystander = scenes.begin_mutation().await;
        scenes
            .commit_mutation(bystander)
            .await
            .expect("a bystander commit lands first");

        let refused = context
            .commit_member_edit_under_guard(
                &guard,
                stale,
                &[],
                &[(2, strip("c"))],
                &hypercolor_core::device::manager::BackendManager::default().output_routes(),
            )
            .await;

        assert!(
            matches!(refused, Err(DomainError::Conflict { .. })),
            "a commit behind the live revision is refused: {refused:?}"
        );
        assert_eq!(spatial.layout(), published);
        assert_eq!(
            context.catalog.entries().read().await.get("rig"),
            Some(&layout)
        );
        let on_disk = crate::layout_store::load(&layouts_path).expect("layout store should load");
        let stored = on_disk.get("rig").expect("the layout stays stored");
        assert_eq!(
            stored
                .zones
                .iter()
                .map(|output| output.id.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"],
            "the store on disk holds the layout as it was"
        );
    }
}
