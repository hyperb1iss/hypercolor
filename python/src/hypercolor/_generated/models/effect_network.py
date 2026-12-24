from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field
from typing_extensions import Self

from ..types import UNSET, Unset

T = TypeVar("T", bound="EffectNetwork")


@_attrs_define
class EffectNetwork:
    """The sites an effect asks to reach, and whether the owner allowed them.

    Attributes:
        allowed (bool | Unset): Whether the owner allowed these sites. The effect registry decides
            this from the owner's saved answers and overwrites any other value.
        sites (list[str] | Unset): Sites the effect names, sorted. Empty for an effect that never asks.
    """

    allowed: bool | Unset = UNSET
    sites: list[str] | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        allowed = self.allowed

        sites: list[str] | Unset = UNSET
        if not isinstance(self.sites, Unset):
            sites = self.sites

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update({})
        if allowed is not UNSET:
            field_dict["allowed"] = allowed
        if sites is not UNSET:
            field_dict["sites"] = sites

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        allowed = d.pop("allowed", UNSET)

        sites = cast(list[str], d.pop("sites", UNSET))

        effect_network = cls(
            allowed=allowed,
            sites=sites,
        )

        effect_network.additional_properties = d
        return effect_network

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
