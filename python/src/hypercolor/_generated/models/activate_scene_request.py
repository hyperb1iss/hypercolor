from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field
from typing_extensions import Self

from ..types import UNSET, Unset

T = TypeVar("T", bound="ActivateSceneRequest")


@_attrs_define
class ActivateSceneRequest:
    """Request for `POST /api/v1/scenes/{id}/activate`.

    Attributes:
        transition_ms (int | None | Unset): Override the scene's authored transition duration.
        zones (list[str] | None | Unset): Activate the scene for these of the zones it covers, each an id or
            an exact name. Every other zone stays as it is, the ones this scene is
            already on in included. Omitted claims every zone it covers.
    """

    transition_ms: int | None | Unset = UNSET
    zones: list[str] | None | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        transition_ms: int | None | Unset
        if isinstance(self.transition_ms, Unset):
            transition_ms = UNSET
        else:
            transition_ms = self.transition_ms

        zones: list[str] | None | Unset
        if isinstance(self.zones, Unset):
            zones = UNSET
        elif isinstance(self.zones, list):
            zones = self.zones

        else:
            zones = self.zones

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update({})
        if transition_ms is not UNSET:
            field_dict["transition_ms"] = transition_ms
        if zones is not UNSET:
            field_dict["zones"] = zones

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)

        def _parse_transition_ms(data: object) -> int | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(int | None | Unset, data)

        transition_ms = _parse_transition_ms(d.pop("transition_ms", UNSET))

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

        activate_scene_request = cls(
            transition_ms=transition_ms,
            zones=zones,
        )

        activate_scene_request.additional_properties = d
        return activate_scene_request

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
