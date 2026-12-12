from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar

from attrs import define as _attrs_define
from attrs import field as _attrs_field
from typing_extensions import Self

from ..types import UNSET, Unset

T = TypeVar("T", bound="ZoneSceneRef")


@_attrs_define
class ZoneSceneRef:
    """The scene a zone shows, with what a client needs to know whether the
    zone is locked.

    Under `snapshot`, edits of the zone's layers and controls are refused,
    and its power and brightness still turn without rewriting the scene. An
    effect or color always lands: the scene lets go of the zone.

        Attributes:
            id (str):
            name (str):
            mutation_mode (str | Unset):
    """

    id: str
    name: str
    mutation_mode: str | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        id = self.id

        name = self.name

        mutation_mode = self.mutation_mode

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "id": id,
                "name": name,
            }
        )
        if mutation_mode is not UNSET:
            field_dict["mutation_mode"] = mutation_mode

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        id = d.pop("id")

        name = d.pop("name")

        mutation_mode = d.pop("mutation_mode", UNSET)

        zone_scene_ref = cls(
            id=id,
            name=name,
            mutation_mode=mutation_mode,
        )

        zone_scene_ref.additional_properties = d
        return zone_scene_ref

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
