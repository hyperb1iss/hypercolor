from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field
from typing_extensions import Self

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.gpu_pass_timings_status import GpuPassTimingsStatus
    from ..models.gpu_transfer_status import GpuTransferStatus


T = TypeVar("T", bound="EffectHealthStatus")


@_attrs_define
class EffectHealthStatus:
    """
    Attributes:
        errors_total (int):
        fallbacks_applied_total (int):
        producer_cpu_frames_total (int):
        producer_gpu_cpu_materialization_blocked_total (int):
        producer_gpu_frames_total (int):
        producer_gpu_readback_failures_total (int):
        servo_breaker_opens_total (int):
        servo_detached_destroy_failures_total (int):
        servo_detached_destroys_total (int):
        servo_gpu_import_adapter_mismatch_total (int):
        servo_gpu_import_available_slots (int):
        servo_gpu_import_available_slots_min (int):
        servo_gpu_import_blit_max_ms (float):
        servo_gpu_import_blit_total_ms (float):
        servo_gpu_import_completed_slots (int):
        servo_gpu_import_failures_total (int):
        servo_gpu_import_fallbacks_total (int):
        servo_gpu_import_max_ms (float):
        servo_gpu_import_oldest_pending_age_max_ms (float):
        servo_gpu_import_pending_slots (int):
        servo_gpu_import_pending_slots_max (int):
        servo_gpu_import_slot_count (int):
        servo_gpu_import_stale_frame_total (int):
        servo_gpu_import_sync_max_ms (float):
        servo_gpu_import_sync_total_ms (float):
        servo_gpu_import_total_ms (float):
        servo_page_load_failures_total (int):
        servo_page_load_wait_max_ms (float):
        servo_page_load_wait_total_ms (float):
        servo_page_loads_total (int):
        servo_render_cached_frames_total (int):
        servo_render_cpu_frames_total (int):
        servo_render_display_queue_wait_max_ms (float):
        servo_render_display_queue_wait_total_ms (float):
        servo_render_display_requests_total (int):
        servo_render_evaluate_scripts_max_ms (float):
        servo_render_evaluate_scripts_total_ms (float):
        servo_render_event_loop_max_ms (float):
        servo_render_event_loop_total_ms (float):
        servo_render_frame_max_ms (float):
        servo_render_frame_total_ms (float):
        servo_render_gpu_frames_total (int):
        servo_render_paint_max_ms (float):
        servo_render_paint_total_ms (float):
        servo_render_queue_wait_max_ms (float):
        servo_render_queue_wait_total_ms (float):
        servo_render_readback_max_ms (float):
        servo_render_readback_total_ms (float):
        servo_render_requests_total (int):
        servo_render_scene_queue_wait_max_ms (float):
        servo_render_scene_queue_wait_total_ms (float):
        servo_render_scene_requests_total (int):
        servo_session_create_failures_total (int):
        servo_session_create_wait_max_ms (float):
        servo_session_create_wait_total_ms (float):
        servo_session_creates_total (int):
        servo_soft_stalls_total (int):
        sparkleflinger_display_finalize_blocking_wait_max_ms (float):
        sparkleflinger_display_finalize_blocking_wait_total_ms (float):
        sparkleflinger_display_finalize_latches_total (int):
        sparkleflinger_display_finalize_misses_total (int):
        sparkleflinger_display_finalize_rgba_attempts_total (int):
        sparkleflinger_display_finalize_successes_total (int):
        sparkleflinger_display_finalize_surface_reallocs_total (int):
        sparkleflinger_display_finalize_yuv_attempts_total (int):
        sparkleflinger_gpu_source_upload_skipped_total (int):
        sparkleflinger_media_texture_allocations_total (int):
        sparkleflinger_media_texture_upload_bytes_total (int):
        gpu_pass_timings (GpuPassTimingsStatus | Unset): GPU timestamp coverage for SparkleFlinger's compute passes.

            Durations exclude Servo's separate GPU context, uploads, transfer commands,
            and queue latency. Compositors on the render device share one timing session.
        gpu_transfers (GpuTransferStatus | Unset): SparkleFlinger queue submissions, CPU uploads and consumed GPU
            mappings.
            Readback bytes count the mapped payload consumed, excluding RGBA row padding.
            Counters are process totals and reset when the daemon restarts.
        servo_gpu_import_fallback_reason (None | str | Unset):
        servo_gpu_import_windows_sync_mode (None | str | Unset):
    """

    errors_total: int
    fallbacks_applied_total: int
    producer_cpu_frames_total: int
    producer_gpu_cpu_materialization_blocked_total: int
    producer_gpu_frames_total: int
    producer_gpu_readback_failures_total: int
    servo_breaker_opens_total: int
    servo_detached_destroy_failures_total: int
    servo_detached_destroys_total: int
    servo_gpu_import_adapter_mismatch_total: int
    servo_gpu_import_available_slots: int
    servo_gpu_import_available_slots_min: int
    servo_gpu_import_blit_max_ms: float
    servo_gpu_import_blit_total_ms: float
    servo_gpu_import_completed_slots: int
    servo_gpu_import_failures_total: int
    servo_gpu_import_fallbacks_total: int
    servo_gpu_import_max_ms: float
    servo_gpu_import_oldest_pending_age_max_ms: float
    servo_gpu_import_pending_slots: int
    servo_gpu_import_pending_slots_max: int
    servo_gpu_import_slot_count: int
    servo_gpu_import_stale_frame_total: int
    servo_gpu_import_sync_max_ms: float
    servo_gpu_import_sync_total_ms: float
    servo_gpu_import_total_ms: float
    servo_page_load_failures_total: int
    servo_page_load_wait_max_ms: float
    servo_page_load_wait_total_ms: float
    servo_page_loads_total: int
    servo_render_cached_frames_total: int
    servo_render_cpu_frames_total: int
    servo_render_display_queue_wait_max_ms: float
    servo_render_display_queue_wait_total_ms: float
    servo_render_display_requests_total: int
    servo_render_evaluate_scripts_max_ms: float
    servo_render_evaluate_scripts_total_ms: float
    servo_render_event_loop_max_ms: float
    servo_render_event_loop_total_ms: float
    servo_render_frame_max_ms: float
    servo_render_frame_total_ms: float
    servo_render_gpu_frames_total: int
    servo_render_paint_max_ms: float
    servo_render_paint_total_ms: float
    servo_render_queue_wait_max_ms: float
    servo_render_queue_wait_total_ms: float
    servo_render_readback_max_ms: float
    servo_render_readback_total_ms: float
    servo_render_requests_total: int
    servo_render_scene_queue_wait_max_ms: float
    servo_render_scene_queue_wait_total_ms: float
    servo_render_scene_requests_total: int
    servo_session_create_failures_total: int
    servo_session_create_wait_max_ms: float
    servo_session_create_wait_total_ms: float
    servo_session_creates_total: int
    servo_soft_stalls_total: int
    sparkleflinger_display_finalize_blocking_wait_max_ms: float
    sparkleflinger_display_finalize_blocking_wait_total_ms: float
    sparkleflinger_display_finalize_latches_total: int
    sparkleflinger_display_finalize_misses_total: int
    sparkleflinger_display_finalize_rgba_attempts_total: int
    sparkleflinger_display_finalize_successes_total: int
    sparkleflinger_display_finalize_surface_reallocs_total: int
    sparkleflinger_display_finalize_yuv_attempts_total: int
    sparkleflinger_gpu_source_upload_skipped_total: int
    sparkleflinger_media_texture_allocations_total: int
    sparkleflinger_media_texture_upload_bytes_total: int
    gpu_pass_timings: GpuPassTimingsStatus | Unset = UNSET
    gpu_transfers: GpuTransferStatus | Unset = UNSET
    servo_gpu_import_fallback_reason: None | str | Unset = UNSET
    servo_gpu_import_windows_sync_mode: None | str | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        errors_total = self.errors_total

        fallbacks_applied_total = self.fallbacks_applied_total

        producer_cpu_frames_total = self.producer_cpu_frames_total

        producer_gpu_cpu_materialization_blocked_total = (
            self.producer_gpu_cpu_materialization_blocked_total
        )

        producer_gpu_frames_total = self.producer_gpu_frames_total

        producer_gpu_readback_failures_total = self.producer_gpu_readback_failures_total

        servo_breaker_opens_total = self.servo_breaker_opens_total

        servo_detached_destroy_failures_total = (
            self.servo_detached_destroy_failures_total
        )

        servo_detached_destroys_total = self.servo_detached_destroys_total

        servo_gpu_import_adapter_mismatch_total = (
            self.servo_gpu_import_adapter_mismatch_total
        )

        servo_gpu_import_available_slots = self.servo_gpu_import_available_slots

        servo_gpu_import_available_slots_min = self.servo_gpu_import_available_slots_min

        servo_gpu_import_blit_max_ms = self.servo_gpu_import_blit_max_ms

        servo_gpu_import_blit_total_ms = self.servo_gpu_import_blit_total_ms

        servo_gpu_import_completed_slots = self.servo_gpu_import_completed_slots

        servo_gpu_import_failures_total = self.servo_gpu_import_failures_total

        servo_gpu_import_fallbacks_total = self.servo_gpu_import_fallbacks_total

        servo_gpu_import_max_ms = self.servo_gpu_import_max_ms

        servo_gpu_import_oldest_pending_age_max_ms = (
            self.servo_gpu_import_oldest_pending_age_max_ms
        )

        servo_gpu_import_pending_slots = self.servo_gpu_import_pending_slots

        servo_gpu_import_pending_slots_max = self.servo_gpu_import_pending_slots_max

        servo_gpu_import_slot_count = self.servo_gpu_import_slot_count

        servo_gpu_import_stale_frame_total = self.servo_gpu_import_stale_frame_total

        servo_gpu_import_sync_max_ms = self.servo_gpu_import_sync_max_ms

        servo_gpu_import_sync_total_ms = self.servo_gpu_import_sync_total_ms

        servo_gpu_import_total_ms = self.servo_gpu_import_total_ms

        servo_page_load_failures_total = self.servo_page_load_failures_total

        servo_page_load_wait_max_ms = self.servo_page_load_wait_max_ms

        servo_page_load_wait_total_ms = self.servo_page_load_wait_total_ms

        servo_page_loads_total = self.servo_page_loads_total

        servo_render_cached_frames_total = self.servo_render_cached_frames_total

        servo_render_cpu_frames_total = self.servo_render_cpu_frames_total

        servo_render_display_queue_wait_max_ms = (
            self.servo_render_display_queue_wait_max_ms
        )

        servo_render_display_queue_wait_total_ms = (
            self.servo_render_display_queue_wait_total_ms
        )

        servo_render_display_requests_total = self.servo_render_display_requests_total

        servo_render_evaluate_scripts_max_ms = self.servo_render_evaluate_scripts_max_ms

        servo_render_evaluate_scripts_total_ms = (
            self.servo_render_evaluate_scripts_total_ms
        )

        servo_render_event_loop_max_ms = self.servo_render_event_loop_max_ms

        servo_render_event_loop_total_ms = self.servo_render_event_loop_total_ms

        servo_render_frame_max_ms = self.servo_render_frame_max_ms

        servo_render_frame_total_ms = self.servo_render_frame_total_ms

        servo_render_gpu_frames_total = self.servo_render_gpu_frames_total

        servo_render_paint_max_ms = self.servo_render_paint_max_ms

        servo_render_paint_total_ms = self.servo_render_paint_total_ms

        servo_render_queue_wait_max_ms = self.servo_render_queue_wait_max_ms

        servo_render_queue_wait_total_ms = self.servo_render_queue_wait_total_ms

        servo_render_readback_max_ms = self.servo_render_readback_max_ms

        servo_render_readback_total_ms = self.servo_render_readback_total_ms

        servo_render_requests_total = self.servo_render_requests_total

        servo_render_scene_queue_wait_max_ms = self.servo_render_scene_queue_wait_max_ms

        servo_render_scene_queue_wait_total_ms = (
            self.servo_render_scene_queue_wait_total_ms
        )

        servo_render_scene_requests_total = self.servo_render_scene_requests_total

        servo_session_create_failures_total = self.servo_session_create_failures_total

        servo_session_create_wait_max_ms = self.servo_session_create_wait_max_ms

        servo_session_create_wait_total_ms = self.servo_session_create_wait_total_ms

        servo_session_creates_total = self.servo_session_creates_total

        servo_soft_stalls_total = self.servo_soft_stalls_total

        sparkleflinger_display_finalize_blocking_wait_max_ms = (
            self.sparkleflinger_display_finalize_blocking_wait_max_ms
        )

        sparkleflinger_display_finalize_blocking_wait_total_ms = (
            self.sparkleflinger_display_finalize_blocking_wait_total_ms
        )

        sparkleflinger_display_finalize_latches_total = (
            self.sparkleflinger_display_finalize_latches_total
        )

        sparkleflinger_display_finalize_misses_total = (
            self.sparkleflinger_display_finalize_misses_total
        )

        sparkleflinger_display_finalize_rgba_attempts_total = (
            self.sparkleflinger_display_finalize_rgba_attempts_total
        )

        sparkleflinger_display_finalize_successes_total = (
            self.sparkleflinger_display_finalize_successes_total
        )

        sparkleflinger_display_finalize_surface_reallocs_total = (
            self.sparkleflinger_display_finalize_surface_reallocs_total
        )

        sparkleflinger_display_finalize_yuv_attempts_total = (
            self.sparkleflinger_display_finalize_yuv_attempts_total
        )

        sparkleflinger_gpu_source_upload_skipped_total = (
            self.sparkleflinger_gpu_source_upload_skipped_total
        )

        sparkleflinger_media_texture_allocations_total = (
            self.sparkleflinger_media_texture_allocations_total
        )

        sparkleflinger_media_texture_upload_bytes_total = (
            self.sparkleflinger_media_texture_upload_bytes_total
        )

        gpu_pass_timings: dict[str, Any] | Unset = UNSET
        if not isinstance(self.gpu_pass_timings, Unset):
            gpu_pass_timings = self.gpu_pass_timings.to_dict()

        gpu_transfers: dict[str, Any] | Unset = UNSET
        if not isinstance(self.gpu_transfers, Unset):
            gpu_transfers = self.gpu_transfers.to_dict()

        servo_gpu_import_fallback_reason: None | str | Unset
        if isinstance(self.servo_gpu_import_fallback_reason, Unset):
            servo_gpu_import_fallback_reason = UNSET
        else:
            servo_gpu_import_fallback_reason = self.servo_gpu_import_fallback_reason

        servo_gpu_import_windows_sync_mode: None | str | Unset
        if isinstance(self.servo_gpu_import_windows_sync_mode, Unset):
            servo_gpu_import_windows_sync_mode = UNSET
        else:
            servo_gpu_import_windows_sync_mode = self.servo_gpu_import_windows_sync_mode

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "errors_total": errors_total,
                "fallbacks_applied_total": fallbacks_applied_total,
                "producer_cpu_frames_total": producer_cpu_frames_total,
                "producer_gpu_cpu_materialization_blocked_total": producer_gpu_cpu_materialization_blocked_total,
                "producer_gpu_frames_total": producer_gpu_frames_total,
                "producer_gpu_readback_failures_total": producer_gpu_readback_failures_total,
                "servo_breaker_opens_total": servo_breaker_opens_total,
                "servo_detached_destroy_failures_total": servo_detached_destroy_failures_total,
                "servo_detached_destroys_total": servo_detached_destroys_total,
                "servo_gpu_import_adapter_mismatch_total": servo_gpu_import_adapter_mismatch_total,
                "servo_gpu_import_available_slots": servo_gpu_import_available_slots,
                "servo_gpu_import_available_slots_min": servo_gpu_import_available_slots_min,
                "servo_gpu_import_blit_max_ms": servo_gpu_import_blit_max_ms,
                "servo_gpu_import_blit_total_ms": servo_gpu_import_blit_total_ms,
                "servo_gpu_import_completed_slots": servo_gpu_import_completed_slots,
                "servo_gpu_import_failures_total": servo_gpu_import_failures_total,
                "servo_gpu_import_fallbacks_total": servo_gpu_import_fallbacks_total,
                "servo_gpu_import_max_ms": servo_gpu_import_max_ms,
                "servo_gpu_import_oldest_pending_age_max_ms": servo_gpu_import_oldest_pending_age_max_ms,
                "servo_gpu_import_pending_slots": servo_gpu_import_pending_slots,
                "servo_gpu_import_pending_slots_max": servo_gpu_import_pending_slots_max,
                "servo_gpu_import_slot_count": servo_gpu_import_slot_count,
                "servo_gpu_import_stale_frame_total": servo_gpu_import_stale_frame_total,
                "servo_gpu_import_sync_max_ms": servo_gpu_import_sync_max_ms,
                "servo_gpu_import_sync_total_ms": servo_gpu_import_sync_total_ms,
                "servo_gpu_import_total_ms": servo_gpu_import_total_ms,
                "servo_page_load_failures_total": servo_page_load_failures_total,
                "servo_page_load_wait_max_ms": servo_page_load_wait_max_ms,
                "servo_page_load_wait_total_ms": servo_page_load_wait_total_ms,
                "servo_page_loads_total": servo_page_loads_total,
                "servo_render_cached_frames_total": servo_render_cached_frames_total,
                "servo_render_cpu_frames_total": servo_render_cpu_frames_total,
                "servo_render_display_queue_wait_max_ms": servo_render_display_queue_wait_max_ms,
                "servo_render_display_queue_wait_total_ms": servo_render_display_queue_wait_total_ms,
                "servo_render_display_requests_total": servo_render_display_requests_total,
                "servo_render_evaluate_scripts_max_ms": servo_render_evaluate_scripts_max_ms,
                "servo_render_evaluate_scripts_total_ms": servo_render_evaluate_scripts_total_ms,
                "servo_render_event_loop_max_ms": servo_render_event_loop_max_ms,
                "servo_render_event_loop_total_ms": servo_render_event_loop_total_ms,
                "servo_render_frame_max_ms": servo_render_frame_max_ms,
                "servo_render_frame_total_ms": servo_render_frame_total_ms,
                "servo_render_gpu_frames_total": servo_render_gpu_frames_total,
                "servo_render_paint_max_ms": servo_render_paint_max_ms,
                "servo_render_paint_total_ms": servo_render_paint_total_ms,
                "servo_render_queue_wait_max_ms": servo_render_queue_wait_max_ms,
                "servo_render_queue_wait_total_ms": servo_render_queue_wait_total_ms,
                "servo_render_readback_max_ms": servo_render_readback_max_ms,
                "servo_render_readback_total_ms": servo_render_readback_total_ms,
                "servo_render_requests_total": servo_render_requests_total,
                "servo_render_scene_queue_wait_max_ms": servo_render_scene_queue_wait_max_ms,
                "servo_render_scene_queue_wait_total_ms": servo_render_scene_queue_wait_total_ms,
                "servo_render_scene_requests_total": servo_render_scene_requests_total,
                "servo_session_create_failures_total": servo_session_create_failures_total,
                "servo_session_create_wait_max_ms": servo_session_create_wait_max_ms,
                "servo_session_create_wait_total_ms": servo_session_create_wait_total_ms,
                "servo_session_creates_total": servo_session_creates_total,
                "servo_soft_stalls_total": servo_soft_stalls_total,
                "sparkleflinger_display_finalize_blocking_wait_max_ms": sparkleflinger_display_finalize_blocking_wait_max_ms,
                "sparkleflinger_display_finalize_blocking_wait_total_ms": sparkleflinger_display_finalize_blocking_wait_total_ms,
                "sparkleflinger_display_finalize_latches_total": sparkleflinger_display_finalize_latches_total,
                "sparkleflinger_display_finalize_misses_total": sparkleflinger_display_finalize_misses_total,
                "sparkleflinger_display_finalize_rgba_attempts_total": sparkleflinger_display_finalize_rgba_attempts_total,
                "sparkleflinger_display_finalize_successes_total": sparkleflinger_display_finalize_successes_total,
                "sparkleflinger_display_finalize_surface_reallocs_total": sparkleflinger_display_finalize_surface_reallocs_total,
                "sparkleflinger_display_finalize_yuv_attempts_total": sparkleflinger_display_finalize_yuv_attempts_total,
                "sparkleflinger_gpu_source_upload_skipped_total": sparkleflinger_gpu_source_upload_skipped_total,
                "sparkleflinger_media_texture_allocations_total": sparkleflinger_media_texture_allocations_total,
                "sparkleflinger_media_texture_upload_bytes_total": sparkleflinger_media_texture_upload_bytes_total,
            }
        )
        if gpu_pass_timings is not UNSET:
            field_dict["gpu_pass_timings"] = gpu_pass_timings
        if gpu_transfers is not UNSET:
            field_dict["gpu_transfers"] = gpu_transfers
        if servo_gpu_import_fallback_reason is not UNSET:
            field_dict["servo_gpu_import_fallback_reason"] = (
                servo_gpu_import_fallback_reason
            )
        if servo_gpu_import_windows_sync_mode is not UNSET:
            field_dict["servo_gpu_import_windows_sync_mode"] = (
                servo_gpu_import_windows_sync_mode
            )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.gpu_pass_timings_status import (
            GpuPassTimingsStatus,
        )
        from ..models.gpu_transfer_status import GpuTransferStatus

        d = dict(src_dict)
        errors_total = d.pop("errors_total")

        fallbacks_applied_total = d.pop("fallbacks_applied_total")

        producer_cpu_frames_total = d.pop("producer_cpu_frames_total")

        producer_gpu_cpu_materialization_blocked_total = d.pop(
            "producer_gpu_cpu_materialization_blocked_total"
        )

        producer_gpu_frames_total = d.pop("producer_gpu_frames_total")

        producer_gpu_readback_failures_total = d.pop(
            "producer_gpu_readback_failures_total"
        )

        servo_breaker_opens_total = d.pop("servo_breaker_opens_total")

        servo_detached_destroy_failures_total = d.pop(
            "servo_detached_destroy_failures_total"
        )

        servo_detached_destroys_total = d.pop("servo_detached_destroys_total")

        servo_gpu_import_adapter_mismatch_total = d.pop(
            "servo_gpu_import_adapter_mismatch_total"
        )

        servo_gpu_import_available_slots = d.pop("servo_gpu_import_available_slots")

        servo_gpu_import_available_slots_min = d.pop(
            "servo_gpu_import_available_slots_min"
        )

        servo_gpu_import_blit_max_ms = d.pop("servo_gpu_import_blit_max_ms")

        servo_gpu_import_blit_total_ms = d.pop("servo_gpu_import_blit_total_ms")

        servo_gpu_import_completed_slots = d.pop("servo_gpu_import_completed_slots")

        servo_gpu_import_failures_total = d.pop("servo_gpu_import_failures_total")

        servo_gpu_import_fallbacks_total = d.pop("servo_gpu_import_fallbacks_total")

        servo_gpu_import_max_ms = d.pop("servo_gpu_import_max_ms")

        servo_gpu_import_oldest_pending_age_max_ms = d.pop(
            "servo_gpu_import_oldest_pending_age_max_ms"
        )

        servo_gpu_import_pending_slots = d.pop("servo_gpu_import_pending_slots")

        servo_gpu_import_pending_slots_max = d.pop("servo_gpu_import_pending_slots_max")

        servo_gpu_import_slot_count = d.pop("servo_gpu_import_slot_count")

        servo_gpu_import_stale_frame_total = d.pop("servo_gpu_import_stale_frame_total")

        servo_gpu_import_sync_max_ms = d.pop("servo_gpu_import_sync_max_ms")

        servo_gpu_import_sync_total_ms = d.pop("servo_gpu_import_sync_total_ms")

        servo_gpu_import_total_ms = d.pop("servo_gpu_import_total_ms")

        servo_page_load_failures_total = d.pop("servo_page_load_failures_total")

        servo_page_load_wait_max_ms = d.pop("servo_page_load_wait_max_ms")

        servo_page_load_wait_total_ms = d.pop("servo_page_load_wait_total_ms")

        servo_page_loads_total = d.pop("servo_page_loads_total")

        servo_render_cached_frames_total = d.pop("servo_render_cached_frames_total")

        servo_render_cpu_frames_total = d.pop("servo_render_cpu_frames_total")

        servo_render_display_queue_wait_max_ms = d.pop(
            "servo_render_display_queue_wait_max_ms"
        )

        servo_render_display_queue_wait_total_ms = d.pop(
            "servo_render_display_queue_wait_total_ms"
        )

        servo_render_display_requests_total = d.pop(
            "servo_render_display_requests_total"
        )

        servo_render_evaluate_scripts_max_ms = d.pop(
            "servo_render_evaluate_scripts_max_ms"
        )

        servo_render_evaluate_scripts_total_ms = d.pop(
            "servo_render_evaluate_scripts_total_ms"
        )

        servo_render_event_loop_max_ms = d.pop("servo_render_event_loop_max_ms")

        servo_render_event_loop_total_ms = d.pop("servo_render_event_loop_total_ms")

        servo_render_frame_max_ms = d.pop("servo_render_frame_max_ms")

        servo_render_frame_total_ms = d.pop("servo_render_frame_total_ms")

        servo_render_gpu_frames_total = d.pop("servo_render_gpu_frames_total")

        servo_render_paint_max_ms = d.pop("servo_render_paint_max_ms")

        servo_render_paint_total_ms = d.pop("servo_render_paint_total_ms")

        servo_render_queue_wait_max_ms = d.pop("servo_render_queue_wait_max_ms")

        servo_render_queue_wait_total_ms = d.pop("servo_render_queue_wait_total_ms")

        servo_render_readback_max_ms = d.pop("servo_render_readback_max_ms")

        servo_render_readback_total_ms = d.pop("servo_render_readback_total_ms")

        servo_render_requests_total = d.pop("servo_render_requests_total")

        servo_render_scene_queue_wait_max_ms = d.pop(
            "servo_render_scene_queue_wait_max_ms"
        )

        servo_render_scene_queue_wait_total_ms = d.pop(
            "servo_render_scene_queue_wait_total_ms"
        )

        servo_render_scene_requests_total = d.pop("servo_render_scene_requests_total")

        servo_session_create_failures_total = d.pop(
            "servo_session_create_failures_total"
        )

        servo_session_create_wait_max_ms = d.pop("servo_session_create_wait_max_ms")

        servo_session_create_wait_total_ms = d.pop("servo_session_create_wait_total_ms")

        servo_session_creates_total = d.pop("servo_session_creates_total")

        servo_soft_stalls_total = d.pop("servo_soft_stalls_total")

        sparkleflinger_display_finalize_blocking_wait_max_ms = d.pop(
            "sparkleflinger_display_finalize_blocking_wait_max_ms"
        )

        sparkleflinger_display_finalize_blocking_wait_total_ms = d.pop(
            "sparkleflinger_display_finalize_blocking_wait_total_ms"
        )

        sparkleflinger_display_finalize_latches_total = d.pop(
            "sparkleflinger_display_finalize_latches_total"
        )

        sparkleflinger_display_finalize_misses_total = d.pop(
            "sparkleflinger_display_finalize_misses_total"
        )

        sparkleflinger_display_finalize_rgba_attempts_total = d.pop(
            "sparkleflinger_display_finalize_rgba_attempts_total"
        )

        sparkleflinger_display_finalize_successes_total = d.pop(
            "sparkleflinger_display_finalize_successes_total"
        )

        sparkleflinger_display_finalize_surface_reallocs_total = d.pop(
            "sparkleflinger_display_finalize_surface_reallocs_total"
        )

        sparkleflinger_display_finalize_yuv_attempts_total = d.pop(
            "sparkleflinger_display_finalize_yuv_attempts_total"
        )

        sparkleflinger_gpu_source_upload_skipped_total = d.pop(
            "sparkleflinger_gpu_source_upload_skipped_total"
        )

        sparkleflinger_media_texture_allocations_total = d.pop(
            "sparkleflinger_media_texture_allocations_total"
        )

        sparkleflinger_media_texture_upload_bytes_total = d.pop(
            "sparkleflinger_media_texture_upload_bytes_total"
        )

        _gpu_pass_timings = d.pop("gpu_pass_timings", UNSET)
        gpu_pass_timings: GpuPassTimingsStatus | Unset
        if isinstance(_gpu_pass_timings, Unset):
            gpu_pass_timings = UNSET
        else:
            gpu_pass_timings = GpuPassTimingsStatus.from_dict(_gpu_pass_timings)

        _gpu_transfers = d.pop("gpu_transfers", UNSET)
        gpu_transfers: GpuTransferStatus | Unset
        if isinstance(_gpu_transfers, Unset):
            gpu_transfers = UNSET
        else:
            gpu_transfers = GpuTransferStatus.from_dict(_gpu_transfers)

        def _parse_servo_gpu_import_fallback_reason(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        servo_gpu_import_fallback_reason = _parse_servo_gpu_import_fallback_reason(
            d.pop("servo_gpu_import_fallback_reason", UNSET)
        )

        def _parse_servo_gpu_import_windows_sync_mode(
            data: object,
        ) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        servo_gpu_import_windows_sync_mode = _parse_servo_gpu_import_windows_sync_mode(
            d.pop("servo_gpu_import_windows_sync_mode", UNSET)
        )

        effect_health_status = cls(
            errors_total=errors_total,
            fallbacks_applied_total=fallbacks_applied_total,
            producer_cpu_frames_total=producer_cpu_frames_total,
            producer_gpu_cpu_materialization_blocked_total=producer_gpu_cpu_materialization_blocked_total,
            producer_gpu_frames_total=producer_gpu_frames_total,
            producer_gpu_readback_failures_total=producer_gpu_readback_failures_total,
            servo_breaker_opens_total=servo_breaker_opens_total,
            servo_detached_destroy_failures_total=servo_detached_destroy_failures_total,
            servo_detached_destroys_total=servo_detached_destroys_total,
            servo_gpu_import_adapter_mismatch_total=servo_gpu_import_adapter_mismatch_total,
            servo_gpu_import_available_slots=servo_gpu_import_available_slots,
            servo_gpu_import_available_slots_min=servo_gpu_import_available_slots_min,
            servo_gpu_import_blit_max_ms=servo_gpu_import_blit_max_ms,
            servo_gpu_import_blit_total_ms=servo_gpu_import_blit_total_ms,
            servo_gpu_import_completed_slots=servo_gpu_import_completed_slots,
            servo_gpu_import_failures_total=servo_gpu_import_failures_total,
            servo_gpu_import_fallbacks_total=servo_gpu_import_fallbacks_total,
            servo_gpu_import_max_ms=servo_gpu_import_max_ms,
            servo_gpu_import_oldest_pending_age_max_ms=servo_gpu_import_oldest_pending_age_max_ms,
            servo_gpu_import_pending_slots=servo_gpu_import_pending_slots,
            servo_gpu_import_pending_slots_max=servo_gpu_import_pending_slots_max,
            servo_gpu_import_slot_count=servo_gpu_import_slot_count,
            servo_gpu_import_stale_frame_total=servo_gpu_import_stale_frame_total,
            servo_gpu_import_sync_max_ms=servo_gpu_import_sync_max_ms,
            servo_gpu_import_sync_total_ms=servo_gpu_import_sync_total_ms,
            servo_gpu_import_total_ms=servo_gpu_import_total_ms,
            servo_page_load_failures_total=servo_page_load_failures_total,
            servo_page_load_wait_max_ms=servo_page_load_wait_max_ms,
            servo_page_load_wait_total_ms=servo_page_load_wait_total_ms,
            servo_page_loads_total=servo_page_loads_total,
            servo_render_cached_frames_total=servo_render_cached_frames_total,
            servo_render_cpu_frames_total=servo_render_cpu_frames_total,
            servo_render_display_queue_wait_max_ms=servo_render_display_queue_wait_max_ms,
            servo_render_display_queue_wait_total_ms=servo_render_display_queue_wait_total_ms,
            servo_render_display_requests_total=servo_render_display_requests_total,
            servo_render_evaluate_scripts_max_ms=servo_render_evaluate_scripts_max_ms,
            servo_render_evaluate_scripts_total_ms=servo_render_evaluate_scripts_total_ms,
            servo_render_event_loop_max_ms=servo_render_event_loop_max_ms,
            servo_render_event_loop_total_ms=servo_render_event_loop_total_ms,
            servo_render_frame_max_ms=servo_render_frame_max_ms,
            servo_render_frame_total_ms=servo_render_frame_total_ms,
            servo_render_gpu_frames_total=servo_render_gpu_frames_total,
            servo_render_paint_max_ms=servo_render_paint_max_ms,
            servo_render_paint_total_ms=servo_render_paint_total_ms,
            servo_render_queue_wait_max_ms=servo_render_queue_wait_max_ms,
            servo_render_queue_wait_total_ms=servo_render_queue_wait_total_ms,
            servo_render_readback_max_ms=servo_render_readback_max_ms,
            servo_render_readback_total_ms=servo_render_readback_total_ms,
            servo_render_requests_total=servo_render_requests_total,
            servo_render_scene_queue_wait_max_ms=servo_render_scene_queue_wait_max_ms,
            servo_render_scene_queue_wait_total_ms=servo_render_scene_queue_wait_total_ms,
            servo_render_scene_requests_total=servo_render_scene_requests_total,
            servo_session_create_failures_total=servo_session_create_failures_total,
            servo_session_create_wait_max_ms=servo_session_create_wait_max_ms,
            servo_session_create_wait_total_ms=servo_session_create_wait_total_ms,
            servo_session_creates_total=servo_session_creates_total,
            servo_soft_stalls_total=servo_soft_stalls_total,
            sparkleflinger_display_finalize_blocking_wait_max_ms=sparkleflinger_display_finalize_blocking_wait_max_ms,
            sparkleflinger_display_finalize_blocking_wait_total_ms=sparkleflinger_display_finalize_blocking_wait_total_ms,
            sparkleflinger_display_finalize_latches_total=sparkleflinger_display_finalize_latches_total,
            sparkleflinger_display_finalize_misses_total=sparkleflinger_display_finalize_misses_total,
            sparkleflinger_display_finalize_rgba_attempts_total=sparkleflinger_display_finalize_rgba_attempts_total,
            sparkleflinger_display_finalize_successes_total=sparkleflinger_display_finalize_successes_total,
            sparkleflinger_display_finalize_surface_reallocs_total=sparkleflinger_display_finalize_surface_reallocs_total,
            sparkleflinger_display_finalize_yuv_attempts_total=sparkleflinger_display_finalize_yuv_attempts_total,
            sparkleflinger_gpu_source_upload_skipped_total=sparkleflinger_gpu_source_upload_skipped_total,
            sparkleflinger_media_texture_allocations_total=sparkleflinger_media_texture_allocations_total,
            sparkleflinger_media_texture_upload_bytes_total=sparkleflinger_media_texture_upload_bytes_total,
            gpu_pass_timings=gpu_pass_timings,
            gpu_transfers=gpu_transfers,
            servo_gpu_import_fallback_reason=servo_gpu_import_fallback_reason,
            servo_gpu_import_windows_sync_mode=servo_gpu_import_windows_sync_mode,
        )

        effect_health_status.additional_properties = d
        return effect_health_status

    @property
    def additional_keys(self) -> list[str]:
        return list(self.additional_properties.keys())

    def __getitem__(self, key: str) -> Any:
        return self.additional_properties[key]

    def __setitem__(self, key: str, value: Any) -> None:
        self.additional_properties[key] = value

    def __delitem__(self, key: str) -> None:
        del self.additional_properties[key]

    def __contains__(self, key: str) -> bool:
        return key in self.additional_properties
