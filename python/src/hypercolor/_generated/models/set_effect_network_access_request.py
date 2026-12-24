from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar, cast

from attrs import define as _attrs_define
from typing_extensions import Self

from ..models.private_input import PrivateInput
from ..types import UNSET, Unset

T = TypeVar("T", bound="SetEffectNetworkAccessRequest")


@_attrs_define
class SetEffectNetworkAccessRequest:
    """Body of `PUT /api/v1/effects/{id}/network-access`.

    It repeats what the owner was shown. The daemon refuses an answer that
    does not match what the effect asks for now.

        Attributes:
            allowed (bool): Whether the effect may reach the sites it names.
            private_inputs (list[PrivateInput] | Unset): The private inputs the owner was shown.
            sites (list[str] | Unset): The sites the owner was shown.
    """

    allowed: bool
    private_inputs: list[PrivateInput] | Unset = UNSET
    sites: list[str] | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        allowed = self.allowed

        private_inputs: list[str] | Unset = UNSET
        if not isinstance(self.private_inputs, Unset):
            private_inputs = []
            for private_inputs_item_data in self.private_inputs:
                private_inputs_item = private_inputs_item_data.value
                private_inputs.append(private_inputs_item)

        sites: list[str] | Unset = UNSET
        if not isinstance(self.sites, Unset):
            sites = self.sites

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "allowed": allowed,
            }
        )
        if private_inputs is not UNSET:
            field_dict["private_inputs"] = private_inputs
        if sites is not UNSET:
            field_dict["sites"] = sites

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        allowed = d.pop("allowed")

        _private_inputs = d.pop("private_inputs", UNSET)
        private_inputs: list[PrivateInput] | Unset = UNSET
        if _private_inputs is not UNSET:
            private_inputs = []
            for private_inputs_item_data in _private_inputs:
                private_inputs_item = PrivateInput(private_inputs_item_data)

                private_inputs.append(private_inputs_item)

        sites = cast(list[str], d.pop("sites", UNSET))

        set_effect_network_access_request = cls(
            allowed=allowed,
            private_inputs=private_inputs,
            sites=sites,
        )

        return set_effect_network_access_request
