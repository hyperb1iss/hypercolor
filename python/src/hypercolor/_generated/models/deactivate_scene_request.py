from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar, cast

from attrs import define as _attrs_define
from typing_extensions import Self

from ..types import UNSET, Unset

T = TypeVar("T", bound="DeactivateSceneRequest")


@_attrs_define
class DeactivateSceneRequest:
    """`POST /scene/deactivate`: take a scene off, everywhere or in some zones.
    Each zone goes back to the scene beneath.

        Attributes:
            scene (None | str | Unset): The scene to take off, an id or a name, whether it is on top or
                beneath another. A zone it is not on in stays as it is. Omitted means
                the active scene, or with `zones` the scene each of them shows.
            zones (list[str] | None | Unset): The zones to take it off, each an id or an exact name. Omitted means
                everywhere it is on.
    """

    scene: None | str | Unset = UNSET
    zones: list[str] | None | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        scene: None | str | Unset
        if isinstance(self.scene, Unset):
            scene = UNSET
        else:
            scene = self.scene

        zones: list[str] | None | Unset
        if isinstance(self.zones, Unset):
            zones = UNSET
        elif isinstance(self.zones, list):
            zones = self.zones

        else:
            zones = self.zones

        field_dict: dict[str, Any] = {}

        field_dict.update({})
        if scene is not UNSET:
            field_dict["scene"] = scene
        if zones is not UNSET:
            field_dict["zones"] = zones

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)

        def _parse_scene(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        scene = _parse_scene(d.pop("scene", UNSET))

        def _parse_zones(data: object) -> list[str] | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, list):
                    raise TypeError()
                zones_type_0 = cast(list[str], data)

                return zones_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(list[str] | None | Unset, data)

        zones = _parse_zones(d.pop("zones", UNSET))

        deactivate_scene_request = cls(
            scene=scene,
            zones=zones,
        )

        return deactivate_scene_request
