from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, TypeVar

from attrs import define as _attrs_define
from attrs import field as _attrs_field
from typing_extensions import Self

if TYPE_CHECKING:
    from ..models.response_meta import ResponseMeta
    from ..models.web_viewport_home_addresses import WebViewportHomeAddresses


T = TypeVar("T", bound="GetWebViewportHomeAddressesResponse200")


@_attrs_define
class GetWebViewportHomeAddressesResponse200:
    """
    Attributes:
        data (WebViewportHomeAddresses): Addresses at home that web viewports may show.

            Pages cannot reach the home network. A web viewport can show an address
            there once the owner allows that exact host and port.
        meta (ResponseMeta): Response metadata included in every envelope.
    """

    data: WebViewportHomeAddresses
    meta: ResponseMeta
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        data = self.data.to_dict()

        meta = self.meta.to_dict()

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "data": data,
                "meta": meta,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.response_meta import ResponseMeta
        from ..models.web_viewport_home_addresses import (
            WebViewportHomeAddresses,
        )

        d = dict(src_dict)
        data = WebViewportHomeAddresses.from_dict(d.pop("data"))

        meta = ResponseMeta.from_dict(d.pop("meta"))

        get_web_viewport_home_addresses_response_200 = cls(
            data=data,
            meta=meta,
        )

        get_web_viewport_home_addresses_response_200.additional_properties = d
        return get_web_viewport_home_addresses_response_200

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
