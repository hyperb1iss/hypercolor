from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar, cast

from attrs import define as _attrs_define
from typing_extensions import Self

from ..types import UNSET, Unset

T = TypeVar("T", bound="DeactivateSceneRequest")


@_attrs_define
class DeactivateSceneRequest:
    """`POST /scene/deactivate`: hand zones back to the scenes beneath.

    Attributes:
        zones (list[str] | None | Unset): The zones to take from the scenes that own them, each an id or an
            exact name. Omitted deactivates the active scene for every zone it
            covers.
    """

    zones: list[str] | None | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        zones: list[str] | None | Unset
        if isinstance(self.zones, Unset):
            zones = UNSET
        elif isinstance(self.zones, list):
            zones = self.zones

        else:
            zones = self.zones

        field_dict: dict[str, Any] = {}

        field_dict.update({})
        if zones is not UNSET:
            field_dict["zones"] = zones

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)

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
            zones=zones,
        )

        return deactivate_scene_request
