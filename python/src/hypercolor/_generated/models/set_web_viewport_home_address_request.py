from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar

from attrs import define as _attrs_define
from typing_extensions import Self

T = TypeVar("T", bound="SetWebViewportHomeAddressRequest")


@_attrs_define
class SetWebViewportHomeAddressRequest:
    """Body of `PUT /api/v1/web-viewport/home-addresses`.

    Attributes:
        address (str): The host and port the owner was shown. Example: homeassistant.lan:8123.
        allowed (bool): Whether web viewports opened for this host may show it.
    """

    address: str
    allowed: bool

    def to_dict(self) -> dict[str, Any]:
        address = self.address

        allowed = self.allowed

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "address": address,
                "allowed": allowed,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        address = d.pop("address")

        allowed = d.pop("allowed")

        set_web_viewport_home_address_request = cls(
            address=address,
            allowed=allowed,
        )

        return set_web_viewport_home_address_request
