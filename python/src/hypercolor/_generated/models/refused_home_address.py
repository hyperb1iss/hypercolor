from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar

from attrs import define as _attrs_define
from attrs import field as _attrs_field
from typing_extensions import Self

T = TypeVar("T", bound="RefusedHomeAddress")


@_attrs_define
class RefusedHomeAddress:
    """An address at home that a web viewport was kept from showing.

    Attributes:
        address (str): Its host and port. Example: homeassistant.lan:8123.
        can_allow (bool): Whether the owner can allow it. Hypercolor's own API stays out of
            reach.
    """

    address: str
    can_allow: bool
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        address = self.address

        can_allow = self.can_allow

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "address": address,
                "can_allow": can_allow,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        address = d.pop("address")

        can_allow = d.pop("can_allow")

        refused_home_address = cls(
            address=address,
            can_allow=can_allow,
        )

        refused_home_address.additional_properties = d
        return refused_home_address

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
