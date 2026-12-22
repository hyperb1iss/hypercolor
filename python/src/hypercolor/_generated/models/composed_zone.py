from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field
from typing_extensions import Self

from ..types import UNSET, Unset

T = TypeVar("T", bound="ComposedZone")


@_attrs_define
class ComposedZone:
    """The resolved state and number of outputs a scene would address.

    Attributes:
        brightness (int):
        enabled (bool):
        id (str):
        member_count (int):
        name (str):
        color (None | str | Unset):
        effect (None | str | Unset):
    """

    brightness: int
    enabled: bool
    id: str
    member_count: int
    name: str
    color: None | str | Unset = UNSET
    effect: None | str | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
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

        effect: None | str | Unset
        if isinstance(self.effect, Unset):
            effect = UNSET
        else:
            effect = self.effect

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

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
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

        def _parse_effect(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        effect = _parse_effect(d.pop("effect", UNSET))

        composed_zone = cls(
            brightness=brightness,
            enabled=enabled,
            id=id,
            member_count=member_count,
            name=name,
            color=color,
            effect=effect,
        )

        composed_zone.additional_properties = d
        return composed_zone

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
