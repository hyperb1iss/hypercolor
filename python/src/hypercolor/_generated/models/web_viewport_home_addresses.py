from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field
from typing_extensions import Self

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.refused_home_address import RefusedHomeAddress


T = TypeVar("T", bound="WebViewportHomeAddresses")


@_attrs_define
class WebViewportHomeAddresses:
    """Addresses at home that web viewports may show.

    Pages cannot reach the home network. A web viewport can show an address
    there once the owner allows that exact host and port.

        Attributes:
            allowed (list[str]): Addresses the owner allowed, sorted. For one viewport these are the
                ones on the host its URL names. Example: ['homeassistant.lan:8123'].
            refused (None | RefusedHomeAddress | Unset):
    """

    allowed: list[str]
    refused: None | RefusedHomeAddress | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        from ..models.refused_home_address import RefusedHomeAddress

        allowed = self.allowed

        refused: dict[str, Any] | None | Unset
        if isinstance(self.refused, Unset):
            refused = UNSET
        elif isinstance(self.refused, RefusedHomeAddress):
            refused = self.refused.to_dict()
        else:
            refused = self.refused

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "allowed": allowed,
            }
        )
        if refused is not UNSET:
            field_dict["refused"] = refused

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.refused_home_address import RefusedHomeAddress

        d = dict(src_dict)
        allowed = cast(list[str], d.pop("allowed"))

        def _parse_refused(data: object) -> None | RefusedHomeAddress | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, dict):
                    raise TypeError()
                refused_type_0 = RefusedHomeAddress.from_dict(data)

                return refused_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | RefusedHomeAddress | Unset, data)

        refused = _parse_refused(d.pop("refused", UNSET))

        web_viewport_home_addresses = cls(
            allowed=allowed,
            refused=refused,
        )

        web_viewport_home_addresses.additional_properties = d
        return web_viewport_home_addresses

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
