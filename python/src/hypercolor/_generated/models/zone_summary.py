from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field
from typing_extensions import Self

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.zone_effect_summary import ZoneEffectSummary
    from ..models.zone_scene_ref import ZoneSceneRef


T = TypeVar("T", bound="ZoneSummary")


@_attrs_define
class ZoneSummary:
    """One zone of the live scene as `GET /scene/zones` lists it: what a
    remote control needs to show and drive the zone, without its layer
    stack or layout. The list holds the zones `GET /scene` carries, in the
    same order, display zones included.

        Attributes:
            brightness (float):
            enabled (bool):
            id (str):
            member_count (int): How many device segments the zone holds.
            name (str):
            color (None | str | Unset):
            effect (None | Unset | ZoneEffectSummary):
            role (str | Unset):
            scene (None | Unset | ZoneSceneRef):
    """

    brightness: float
    enabled: bool
    id: str
    member_count: int
    name: str
    color: None | str | Unset = UNSET
    effect: None | Unset | ZoneEffectSummary = UNSET
    role: str | Unset = UNSET
    scene: None | Unset | ZoneSceneRef = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        from ..models.zone_effect_summary import ZoneEffectSummary
        from ..models.zone_scene_ref import ZoneSceneRef

        brightness = self.brightness

        enabled = self.enabled

        id = self.id

        member_count = self.member_count

        name = self.name

        color: None | str | Unset
        if isinstance(self.color, Unset):
            color = UNSET
        else:
            color = self.color

        effect: dict[str, Any] | None | Unset
        if isinstance(self.effect, Unset):
            effect = UNSET
        elif isinstance(self.effect, ZoneEffectSummary):
            effect = self.effect.to_dict()
        else:
            effect = self.effect

        role = self.role

        scene: dict[str, Any] | None | Unset
        if isinstance(self.scene, Unset):
            scene = UNSET
        elif isinstance(self.scene, ZoneSceneRef):
            scene = self.scene.to_dict()
        else:
            scene = self.scene

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "brightness": brightness,
                "enabled": enabled,
                "id": id,
                "member_count": member_count,
                "name": name,
            }
        )
        if color is not UNSET:
            field_dict["color"] = color
        if effect is not UNSET:
            field_dict["effect"] = effect
        if role is not UNSET:
            field_dict["role"] = role
        if scene is not UNSET:
            field_dict["scene"] = scene

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.zone_effect_summary import ZoneEffectSummary
        from ..models.zone_scene_ref import ZoneSceneRef

        d = dict(src_dict)
        brightness = d.pop("brightness")

        enabled = d.pop("enabled")

        id = d.pop("id")

        member_count = d.pop("member_count")

        name = d.pop("name")

        def _parse_color(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        color = _parse_color(d.pop("color", UNSET))

        def _parse_effect(data: object) -> None | Unset | ZoneEffectSummary:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                effect_type_0 = ZoneEffectSummary.from_dict(data)

                return effect_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | Unset | ZoneEffectSummary, data)

        effect = _parse_effect(d.pop("effect", UNSET))

        role = d.pop("role", UNSET)

        def _parse_scene(data: object) -> None | Unset | ZoneSceneRef:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                scene_type_0 = ZoneSceneRef.from_dict(data)

                return scene_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | Unset | ZoneSceneRef, data)

        scene = _parse_scene(d.pop("scene", UNSET))

        zone_summary = cls(
            brightness=brightness,
            enabled=enabled,
            id=id,
            member_count=member_count,
            name=name,
            color=color,
            effect=effect,
            role=role,
            scene=scene,
        )

        zone_summary.additional_properties = d
        return zone_summary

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
