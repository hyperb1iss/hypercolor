"""Synchronous wrapper around :class:`HypercolorClient`."""

from __future__ import annotations

import asyncio
from collections.abc import Mapping, Sequence
from typing import Any, NoReturn, Self

import httpx

from ._generated.models.activate_scene_response import ActivateSceneResponse
from ._generated.models.apply_effect_response import ApplyEffectResponse
from ._generated.models.compose_scene_request import ComposeSceneRequest
from ._generated.models.composed_scene import ComposedScene
from ._generated.models.delete_scene_response import DeleteSceneResponse
from ._generated.models.effect_detail_response import EffectDetailResponse
from ._generated.models.effect_preset_summary import EffectPresetSummary
from ._generated.models.effect_summary import EffectSummary
from ._generated.models.health_response import HealthResponse
from ._generated.models.replace_scene_request import ReplaceSceneRequest
from ._generated.models.scene_document import SceneDocument
from ._generated.models.scene_summary import SceneSummary
from ._generated.models.system_status import SystemStatus
from ._generated.models.zone_resource import ZoneResource
from .client import _UNSET_SENTINEL, DiscoverResponse, HypercolorClient, _Unset
from .models import (
    ApplyControlChangesResponse,
    ApplyLayoutResponse,
    AudioDevicesResponse,
    ConfigMutationResponse,
    ControlActionResult,
    ControlSurfaceDocument,
    DeviceSummary,
    DriverSummary,
    EffectCoverImage,
    IdentifyDeviceResponse,
    LayoutSummary,
    OutputResource,
    SpatialLayout,
)


class SyncHypercolorClient:
    """Sync adapter around :class:`HypercolorClient` for scripts."""

    def __init__(
        self, *args: Any, transport: httpx.AsyncBaseTransport | None = None, **kwargs: Any
    ) -> None:
        self._loop: asyncio.AbstractEventLoop | None = asyncio.new_event_loop()
        self._client = HypercolorClient(*args, transport=transport, **kwargs)
        self._closed = False

    def __enter__(self) -> Self:
        return self

    def __exit__(self, *_exc_info: object) -> None:
        self.close()

    def __del__(self) -> None:
        if getattr(self, "_closed", True) or getattr(self, "_loop", None) is None:
            return
        try:
            self.close()
        except (AttributeError, RuntimeError):
            return

    def close(self) -> None:
        """Close the underlying async client and runner."""
        if self._closed or self._loop is None:
            return
        self._loop.run_until_complete(self._client.aclose())
        self._loop.close()
        self._loop = None
        self._closed = True

    def _run(self, awaitable: Any) -> Any:
        if self._loop is None or self._closed:
            msg = "SyncHypercolorClient is closed"
            raise RuntimeError(msg)
        return self._loop.run_until_complete(awaitable)

    def health(self) -> HealthResponse:
        return self._run(self._client.health())

    def get_status(self) -> SystemStatus:
        return self._run(self._client.get_status())

    def get_output(self) -> OutputResource:
        return self._run(self._client.get_output())

    def set_output(
        self,
        *,
        power: str | None = None,
        brightness: float | None = None,
    ) -> OutputResource:
        return self._run(self._client.set_output(power=power, brightness=brightness))

    def set_brightness(self, brightness: float) -> OutputResource:
        return self._run(self._client.set_brightness(brightness))

    def set_output_power(self, *, paused: bool) -> OutputResource:
        return self._run(self._client.set_output_power(paused=paused))

    def pause_rendering(self) -> OutputResource:
        return self._run(self._client.pause_rendering())

    def resume_rendering(self) -> OutputResource:
        return self._run(self._client.resume_rendering())

    def get_devices(
        self,
        *,
        offset: int | None = None,
        limit: int | None = None,
        status: str | None = None,
        backend_id: str | None = None,
        driver: str | None = None,
        q: str | None = None,
        include: str | None = None,
    ) -> list[DeviceSummary]:
        return self._run(
            self._client.get_devices(
                offset=offset,
                limit=limit,
                status=status,
                backend_id=backend_id,
                driver=driver,
                q=q,
                include=include,
            )
        )

    def get_device(self, device_id: str) -> DeviceSummary:
        return self._run(self._client.get_device(device_id))

    def update_device(self, device_id: str, **fields: Any) -> DeviceSummary:
        return self._run(self._client.update_device(device_id, **fields))

    def discover_devices(
        self,
        targets: list[str] | None = None,
        timeout_ms: int | None = None,
        *,
        wait: bool | None = None,
    ) -> DiscoverResponse:
        return self._run(
            self._client.discover_devices(targets=targets, timeout_ms=timeout_ms, wait=wait)
        )

    def identify_device(
        self,
        device_id: str,
        *,
        duration_ms: int | None = None,
        color: str | None = None,
    ) -> IdentifyDeviceResponse:
        return self._run(
            self._client.identify_device(device_id, duration_ms=duration_ms, color=color)
        )

    def get_drivers(self) -> list[DriverSummary]:
        return self._run(self._client.get_drivers())

    def get_effects(
        self,
        *,
        category: str | None = None,
        audio_reactive: bool | None = None,
        screen_reactive: bool | None = None,
        input_reactive: bool | None = None,
        source: str | None = None,
        q: str | None = None,
        include: str | None = None,
    ) -> list[EffectSummary]:
        return self._run(
            self._client.get_effects(
                category=category,
                audio_reactive=audio_reactive,
                screen_reactive=screen_reactive,
                input_reactive=input_reactive,
                source=source,
                q=q,
                include=include,
            )
        )

    def get_effect(self, effect_id: str) -> EffectDetailResponse:
        return self._run(self._client.get_effect(effect_id))

    def get_effect_presets(self, effect_id: str) -> list[EffectPresetSummary]:
        return self._run(self._client.get_effect_presets(effect_id))

    def effect_cover_image_url(self, effect_id: str) -> str:
        return self._client.effect_cover_image_url(effect_id)

    def get_effect_cover_image(self, effect_id: str) -> EffectCoverImage:
        return self._run(self._client.get_effect_cover_image(effect_id))

    def apply_effect(
        self,
        effect_id: str,
        *,
        controls: Mapping[str, Any] | None = None,
        transition: str | Mapping[str, Any] | None = None,
        preset_id: str | None = None,
        zone: str | None = None,
        brightness: float | None = None,
        enabled: bool | None = None,
        if_match: int | str | None = None,
    ) -> ApplyEffectResponse:
        return self._run(
            self._client.apply_effect(
                effect_id,
                controls=controls,
                transition=transition,
                preset_id=preset_id,
                zone=zone,
                brightness=brightness,
                enabled=enabled,
                if_match=if_match,
            )
        )

    def apply_effect_preset(
        self,
        effect_id: str,
        preset_id: str,
        *,
        controls: Mapping[str, Any] | None = None,
        transition: str | Mapping[str, Any] | None = None,
        zone: str | None = None,
        brightness: float | None = None,
        enabled: bool | None = None,
        if_match: int | str | None = None,
    ) -> ApplyEffectResponse:
        return self._run(
            self._client.apply_effect_preset(
                effect_id,
                preset_id,
                controls=controls,
                transition=transition,
                zone=zone,
                brightness=brightness,
                enabled=enabled,
                if_match=if_match,
            )
        )

    def patch_layer_controls(
        self,
        zone: str,
        layer: str,
        values: Mapping[str, Any],
        *,
        clear_bindings: list[str] | None = None,
    ) -> ZoneResource:
        return self._run(
            self._client.patch_layer_controls(
                zone,
                layer,
                values,
                clear_bindings=clear_bindings,
            )
        )

    def get_control_surfaces(
        self,
        *,
        device_id: str | None = None,
        driver_id: str | None = None,
        include_driver: bool = False,
    ) -> list[ControlSurfaceDocument]:
        return self._run(
            self._client.get_control_surfaces(
                device_id=device_id,
                driver_id=driver_id,
                include_driver=include_driver,
            )
        )

    def get_device_controls(self, device_id: str) -> ControlSurfaceDocument:
        return self._run(self._client.get_device_controls(device_id))

    def get_driver_controls(self, driver_id: str) -> ControlSurfaceDocument:
        return self._run(self._client.get_driver_controls(driver_id))

    def set_control_values(
        self,
        surface_id: str,
        values: Mapping[str, Any],
    ) -> ApplyControlChangesResponse:
        return self._run(self._client.set_control_values(surface_id, values))

    def invoke_control_action(
        self,
        surface_id: str,
        action_id: str,
        input: Mapping[str, Any] | None = None,
    ) -> ControlActionResult:
        return self._run(self._client.invoke_control_action(surface_id, action_id, input))

    def get_layouts(self) -> list[LayoutSummary]:
        return self._run(self._client.get_layouts())

    def get_active_layout(self) -> SpatialLayout | None:
        return self._run(self._client.get_active_layout())

    def apply_layout(self, layout_id: str) -> ApplyLayoutResponse:
        return self._run(self._client.apply_layout(layout_id))

    def get_scenes(self) -> list[SceneSummary]:
        return self._run(self._client.get_scenes())

    def get_scene(self, scene_id: str) -> SceneDocument:
        return self._run(self._client.get_scene(scene_id))

    def get_live_scene(self) -> SceneDocument:
        return self._run(self._client.get_live_scene())

    def patch_live_scene(
        self,
        *,
        name: str | None = None,
        unassigned_behavior: str | Mapping[str, Any] | None = None,
        if_match: int | str | None = None,
    ) -> SceneDocument:
        return self._run(
            self._client.patch_live_scene(
                name=name,
                unassigned_behavior=unassigned_behavior,
                if_match=if_match,
            )
        )

    def clear_scene(
        self,
        *,
        zone: str | None = None,
        if_match: int | str | None = None,
    ) -> SceneDocument:
        return self._run(self._client.clear_scene(zone=zone, if_match=if_match))

    def create_scene(
        self,
        name: str,
        *,
        description: str | None = None,
        enabled: bool | None = None,
        mutation_mode: str | None = None,
        zones: Sequence[str] | None = None,
    ) -> SceneSummary:
        return self._run(
            self._client.create_scene(
                name,
                description=description,
                enabled=enabled,
                mutation_mode=mutation_mode,
                zones=zones,
            )
        )

    def compose_scene(self, recipe: ComposeSceneRequest) -> ComposedScene:
        """Preview or save a multi-zone scene without activating it."""
        return self._run(self._client.compose_scene(recipe))

    def snapshot_scene(
        self,
        name: str,
        *,
        description: str | None = None,
        zones: Sequence[str] | None = None,
    ) -> SceneSummary:
        return self._run(self._client.snapshot_scene(name, description=description, zones=zones))

    def update_scene(
        self,
        scene_id: str,
        document: SceneDocument | ReplaceSceneRequest,
        *,
        if_match: int | str | None = None,
    ) -> SceneDocument:
        return self._run(
            self._client.update_scene(
                scene_id,
                document,
                if_match=if_match,
            )
        )

    def delete_scene(
        self, scene_id: str, *, if_match: int | str | None = None
    ) -> DeleteSceneResponse:
        return self._run(self._client.delete_scene(scene_id, if_match=if_match))

    def activate_scene(
        self,
        scene_id: str,
        *,
        zones: Sequence[str] | None = None,
        if_match: int | str | None = None,
    ) -> ActivateSceneResponse:
        return self._run(self._client.activate_scene(scene_id, zones=zones, if_match=if_match))

    def deactivate_scene(
        self,
        *,
        scene: str | None = None,
        zones: Sequence[str] | None = None,
        if_match: int | str | None = None,
    ) -> SceneDocument:
        return self._run(
            self._client.deactivate_scene(scene=scene, zones=zones, if_match=if_match)
        )

    def get_zone(self, zone: str) -> ZoneResource:
        return self._run(self._client.get_zone(zone))

    def create_zone(
        self,
        name: str,
        *,
        role: str | None = None,
        color: str | None = None,
        if_match: int | str | None = None,
    ) -> ZoneResource:
        return self._run(
            self._client.create_zone(
                name,
                role=role,
                color=color,
                if_match=if_match,
            )
        )

    def update_zone(
        self,
        zone: str,
        *,
        name: str | None = None,
        color: str | _Unset | None = _UNSET_SENTINEL,
        brightness: float | None = None,
        enabled: bool | None = None,
        if_match: int | str | None = None,
    ) -> ZoneResource:
        return self._run(
            self._client.update_zone(
                zone,
                name=name,
                color=color,
                brightness=brightness,
                enabled=enabled,
                if_match=if_match,
            )
        )

    def delete_zone(
        self,
        zone: str,
        *,
        if_match: int | str | None = None,
    ) -> SceneDocument:
        return self._run(self._client.delete_zone(zone, if_match=if_match))

    def assign_members(
        self,
        zone: str,
        device_id: str,
        *,
        segments: list[str] | None = None,
        if_match: int | str | None = None,
    ) -> ZoneResource:
        return self._run(
            self._client.assign_members(
                zone,
                device_id,
                segments=segments,
                if_match=if_match,
            )
        )

    def unassign_member(
        self,
        zone: str,
        member: str,
        *,
        if_match: int | str | None = None,
    ) -> ZoneResource:
        return self._run(self._client.unassign_member(zone, member, if_match=if_match))

    def set_zone_layout(
        self,
        zone: str,
        layout: Mapping[str, Any],
        *,
        if_match: int | str | None = None,
    ) -> ZoneResource:
        return self._run(self._client.set_zone_layout(zone, layout, if_match=if_match))

    def set_unassigned_behavior(
        self,
        behavior: str | Mapping[str, Any],
        *,
        if_match: int | str | None = None,
    ) -> SceneDocument:
        return self._run(self._client.set_unassigned_behavior(behavior, if_match=if_match))

    def get_brightness(self) -> float:
        return self._run(self._client.get_brightness())

    def get_audio_spectrum(self) -> NoReturn:
        return self._run(self._client.get_audio_spectrum())

    def get_audio_devices(self) -> AudioDevicesResponse:
        return self._run(self._client.get_audio_devices())

    def set_audio_device(self, device_id: str, *, live: bool = True) -> ConfigMutationResponse:
        return self._run(self._client.set_audio_device(device_id, live=live))
