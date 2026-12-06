from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field
from typing_extensions import Self

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.cpu_scheduling import CpuScheduling
    from ..models.effect_health_status import EffectHealthStatus
    from ..models.input_status import InputStatus
    from ..models.latest_frame_status import LatestFrameStatus
    from ..models.macos_daemon_ownership_status import MacosDaemonOwnershipStatus
    from ..models.preview_runtime_status import PreviewRuntimeStatus
    from ..models.render_acceleration_status import RenderAccelerationStatus
    from ..models.render_loop_status import RenderLoopStatus
    from ..models.render_supervision_status import RenderSupervisionStatus
    from ..models.screen_capture_capacity_status import ScreenCaptureCapacityStatus
    from ..models.session_performance_status import SessionPerformanceStatus


T = TypeVar("T", bound="SystemStatus")


@_attrs_define
class SystemStatus:
    """
    Attributes:
        active_scene_snapshot_locked (bool):
        audio_available (bool):
        cache_dir (str):
        capabilities (list[str]):
        capture_available (bool):
        compositor_acceleration (RenderAccelerationStatus):
        config_path (str):
        data_dir (str):
        device_count (int):
        effect_count (int):
        effect_health (EffectHealthStatus):
        event_bus_subscribers (int):
        global_brightness (int):
        input_ (InputStatus): Host keyboard/mouse capture health, for consent and remediation UX.

            `enabled` is the consent config gate. `host_capturing` is true when a
            host backend is actively reading device nodes. `devices_denied` counts
            input nodes present but unreadable (udev rules missing), the signal
            that distinguishes "input is off" from "input is on but blocked".

            `degraded` carries the failures the counters cannot express. Windows has no
            per-device denial to count: either the process has a visible window station
            and sees input, or it does not, and that is a session-level fact rather than
            a per-node one.
        preview_runtime (PreviewRuntimeStatus):
        render_loop (RenderLoopStatus):
        running (bool):
        scene_count (int):
        screen_capture_capacity (ScreenCaptureCapacityStatus): Installed byte fences for transactional screen
            publication admission.
        session_performance (SessionPerformanceStatus):
        uptime_seconds (int):
        version (str):
        active_effect (None | str | Unset):
        active_scene (None | str | Unset):
        cpu_scheduling (CpuScheduling | None | Unset):
        latest_frame (LatestFrameStatus | None | Unset):
        macos_daemon_ownership (MacosDaemonOwnershipStatus | None | Unset):
        render_supervision (RenderSupervisionStatus | Unset): Health and recovery state of the supervised render thread.

            The render thread restarts its pipeline in-process after a panic or an
            error exit, within a bounded budget, and the daemon exits so its
            service manager restarts it once that budget runs out or the compositor
            GPU device is lost.
    """

    active_scene_snapshot_locked: bool
    audio_available: bool
    cache_dir: str
    capabilities: list[str]
    capture_available: bool
    compositor_acceleration: RenderAccelerationStatus
    config_path: str
    data_dir: str
    device_count: int
    effect_count: int
    effect_health: EffectHealthStatus
    event_bus_subscribers: int
    global_brightness: int
    input_: InputStatus
    preview_runtime: PreviewRuntimeStatus
    render_loop: RenderLoopStatus
    running: bool
    scene_count: int
    screen_capture_capacity: ScreenCaptureCapacityStatus
    session_performance: SessionPerformanceStatus
    uptime_seconds: int
    version: str
    active_effect: None | str | Unset = UNSET
    active_scene: None | str | Unset = UNSET
    cpu_scheduling: CpuScheduling | None | Unset = UNSET
    latest_frame: LatestFrameStatus | None | Unset = UNSET
    macos_daemon_ownership: MacosDaemonOwnershipStatus | None | Unset = UNSET
    render_supervision: RenderSupervisionStatus | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        from ..models.cpu_scheduling import CpuScheduling
        from ..models.latest_frame_status import LatestFrameStatus
        from ..models.macos_daemon_ownership_status import (
            MacosDaemonOwnershipStatus,
        )

        active_scene_snapshot_locked = self.active_scene_snapshot_locked

        audio_available = self.audio_available

        cache_dir = self.cache_dir

        capabilities = self.capabilities

        capture_available = self.capture_available

        compositor_acceleration = self.compositor_acceleration.to_dict()

        config_path = self.config_path

        data_dir = self.data_dir

        device_count = self.device_count

        effect_count = self.effect_count

        effect_health = self.effect_health.to_dict()

        event_bus_subscribers = self.event_bus_subscribers

        global_brightness = self.global_brightness

        input_ = self.input_.to_dict()

        preview_runtime = self.preview_runtime.to_dict()

        render_loop = self.render_loop.to_dict()

        running = self.running

        scene_count = self.scene_count

        screen_capture_capacity = self.screen_capture_capacity.to_dict()

        session_performance = self.session_performance.to_dict()

        uptime_seconds = self.uptime_seconds

        version = self.version

        active_effect: None | str | Unset
        if isinstance(self.active_effect, Unset):
            active_effect = UNSET
        else:
            active_effect = self.active_effect

        active_scene: None | str | Unset
        if isinstance(self.active_scene, Unset):
            active_scene = UNSET
        else:
            active_scene = self.active_scene

        cpu_scheduling: dict[str, Any] | None | Unset
        if isinstance(self.cpu_scheduling, Unset):
            cpu_scheduling = UNSET
        elif isinstance(self.cpu_scheduling, CpuScheduling):
            cpu_scheduling = self.cpu_scheduling.to_dict()
        else:
            cpu_scheduling = self.cpu_scheduling

        latest_frame: dict[str, Any] | None | Unset
        if isinstance(self.latest_frame, Unset):
            latest_frame = UNSET
        elif isinstance(self.latest_frame, LatestFrameStatus):
            latest_frame = self.latest_frame.to_dict()
        else:
            latest_frame = self.latest_frame

        macos_daemon_ownership: dict[str, Any] | None | Unset
        if isinstance(self.macos_daemon_ownership, Unset):
            macos_daemon_ownership = UNSET
        elif isinstance(self.macos_daemon_ownership, MacosDaemonOwnershipStatus):
            macos_daemon_ownership = self.macos_daemon_ownership.to_dict()
        else:
            macos_daemon_ownership = self.macos_daemon_ownership

        render_supervision: dict[str, Any] | Unset = UNSET
        if not isinstance(self.render_supervision, Unset):
            render_supervision = self.render_supervision.to_dict()

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "active_scene_snapshot_locked": active_scene_snapshot_locked,
                "audio_available": audio_available,
                "cache_dir": cache_dir,
                "capabilities": capabilities,
                "capture_available": capture_available,
                "compositor_acceleration": compositor_acceleration,
                "config_path": config_path,
                "data_dir": data_dir,
                "device_count": device_count,
                "effect_count": effect_count,
                "effect_health": effect_health,
                "event_bus_subscribers": event_bus_subscribers,
                "global_brightness": global_brightness,
                "input": input_,
                "preview_runtime": preview_runtime,
                "render_loop": render_loop,
                "running": running,
                "scene_count": scene_count,
                "screen_capture_capacity": screen_capture_capacity,
                "session_performance": session_performance,
                "uptime_seconds": uptime_seconds,
                "version": version,
            }
        )
        if active_effect is not UNSET:
            field_dict["active_effect"] = active_effect
        if active_scene is not UNSET:
            field_dict["active_scene"] = active_scene
        if cpu_scheduling is not UNSET:
            field_dict["cpu_scheduling"] = cpu_scheduling
        if latest_frame is not UNSET:
            field_dict["latest_frame"] = latest_frame
        if macos_daemon_ownership is not UNSET:
            field_dict["macos_daemon_ownership"] = macos_daemon_ownership
        if render_supervision is not UNSET:
            field_dict["render_supervision"] = render_supervision

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.cpu_scheduling import CpuScheduling
        from ..models.effect_health_status import EffectHealthStatus
        from ..models.input_status import InputStatus
        from ..models.latest_frame_status import LatestFrameStatus
        from ..models.macos_daemon_ownership_status import (
            MacosDaemonOwnershipStatus,
        )
        from ..models.preview_runtime_status import (
            PreviewRuntimeStatus,
        )
        from ..models.render_acceleration_status import (
            RenderAccelerationStatus,
        )
        from ..models.render_loop_status import RenderLoopStatus
        from ..models.render_supervision_status import (
            RenderSupervisionStatus,
        )
        from ..models.screen_capture_capacity_status import (
            ScreenCaptureCapacityStatus,
        )
        from ..models.session_performance_status import (
            SessionPerformanceStatus,
        )

        d = dict(src_dict)
        active_scene_snapshot_locked = d.pop("active_scene_snapshot_locked")

        audio_available = d.pop("audio_available")

        cache_dir = d.pop("cache_dir")

        capabilities = cast(list[str], d.pop("capabilities"))

        capture_available = d.pop("capture_available")

        compositor_acceleration = RenderAccelerationStatus.from_dict(
            d.pop("compositor_acceleration")
        )

        config_path = d.pop("config_path")

        data_dir = d.pop("data_dir")

        device_count = d.pop("device_count")

        effect_count = d.pop("effect_count")

        effect_health = EffectHealthStatus.from_dict(d.pop("effect_health"))

        event_bus_subscribers = d.pop("event_bus_subscribers")

        global_brightness = d.pop("global_brightness")

        input_ = InputStatus.from_dict(d.pop("input"))

        preview_runtime = PreviewRuntimeStatus.from_dict(d.pop("preview_runtime"))

        render_loop = RenderLoopStatus.from_dict(d.pop("render_loop"))

        running = d.pop("running")

        scene_count = d.pop("scene_count")

        screen_capture_capacity = ScreenCaptureCapacityStatus.from_dict(
            d.pop("screen_capture_capacity")
        )

        session_performance = SessionPerformanceStatus.from_dict(
            d.pop("session_performance")
        )

        uptime_seconds = d.pop("uptime_seconds")

        version = d.pop("version")

        def _parse_active_effect(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        active_effect = _parse_active_effect(d.pop("active_effect", UNSET))

        def _parse_active_scene(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        active_scene = _parse_active_scene(d.pop("active_scene", UNSET))

        def _parse_cpu_scheduling(data: object) -> CpuScheduling | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                cpu_scheduling_type_0 = CpuScheduling.from_dict(data)

                return cpu_scheduling_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(CpuScheduling | None | Unset, data)

        cpu_scheduling = _parse_cpu_scheduling(d.pop("cpu_scheduling", UNSET))

        def _parse_latest_frame(data: object) -> LatestFrameStatus | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                latest_frame_type_0 = LatestFrameStatus.from_dict(data)

                return latest_frame_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(LatestFrameStatus | None | Unset, data)

        latest_frame = _parse_latest_frame(d.pop("latest_frame", UNSET))

        def _parse_macos_daemon_ownership(
            data: object,
        ) -> MacosDaemonOwnershipStatus | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                macos_daemon_ownership_type_0 = MacosDaemonOwnershipStatus.from_dict(
                    data
                )

                return macos_daemon_ownership_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(MacosDaemonOwnershipStatus | None | Unset, data)

        macos_daemon_ownership = _parse_macos_daemon_ownership(
            d.pop("macos_daemon_ownership", UNSET)
        )

        _render_supervision = d.pop("render_supervision", UNSET)
        render_supervision: RenderSupervisionStatus | Unset
        if isinstance(_render_supervision, Unset):
            render_supervision = UNSET
        else:
            render_supervision = RenderSupervisionStatus.from_dict(_render_supervision)

        system_status = cls(
            active_scene_snapshot_locked=active_scene_snapshot_locked,
            audio_available=audio_available,
            cache_dir=cache_dir,
            capabilities=capabilities,
            capture_available=capture_available,
            compositor_acceleration=compositor_acceleration,
            config_path=config_path,
            data_dir=data_dir,
            device_count=device_count,
            effect_count=effect_count,
            effect_health=effect_health,
            event_bus_subscribers=event_bus_subscribers,
            global_brightness=global_brightness,
            input_=input_,
            preview_runtime=preview_runtime,
            render_loop=render_loop,
            running=running,
            scene_count=scene_count,
            screen_capture_capacity=screen_capture_capacity,
            session_performance=session_performance,
            uptime_seconds=uptime_seconds,
            version=version,
            active_effect=active_effect,
            active_scene=active_scene,
            cpu_scheduling=cpu_scheduling,
            latest_frame=latest_frame,
            macos_daemon_ownership=macos_daemon_ownership,
            render_supervision=render_supervision,
        )

        system_status.additional_properties = d
        return system_status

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
