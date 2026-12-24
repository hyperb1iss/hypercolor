from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field
from typing_extensions import Self

from ..models.private_input import PrivateInput
from ..types import UNSET, Unset

T = TypeVar("T", bound="EffectNetworkAccess")


@_attrs_define
class EffectNetworkAccess:
    """What an effect asks to reach, and what it could send there.

    Attributes:
        allowed (bool): Whether the owner allowed all of this. Until then the effect runs
            with no network access.
        sites (list[str]): Sites the effect names, sorted.
        private_inputs (list[PrivateInput] | Unset): Private things the effect reads, which it could send to those
            sites.
    """

    allowed: bool
    sites: list[str]
    private_inputs: list[PrivateInput] | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        allowed = self.allowed

        sites = self.sites

        private_inputs: list[str] | Unset = UNSET
        if not isinstance(self.private_inputs, Unset):
            private_inputs = []
            for private_inputs_item_data in self.private_inputs:
                private_inputs_item = private_inputs_item_data.value
                private_inputs.append(private_inputs_item)

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "allowed": allowed,
                "sites": sites,
            }
        )
        if private_inputs is not UNSET:
            field_dict["private_inputs"] = private_inputs

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        allowed = d.pop("allowed")

        sites = cast(list[str], d.pop("sites"))

        _private_inputs = d.pop("private_inputs", UNSET)
        private_inputs: list[PrivateInput] | Unset = UNSET
        if _private_inputs is not UNSET:
            private_inputs = []
            for private_inputs_item_data in _private_inputs:
                private_inputs_item = PrivateInput(private_inputs_item_data)

                private_inputs.append(private_inputs_item)

        effect_network_access = cls(
            allowed=allowed,
            sites=sites,
            private_inputs=private_inputs,
        )

        effect_network_access.additional_properties = d
        return effect_network_access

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
