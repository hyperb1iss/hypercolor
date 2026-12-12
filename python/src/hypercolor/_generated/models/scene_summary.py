from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field
from typing_extensions import Self

from ..types import UNSET, Unset

T = TypeVar("T", bound="SceneSummary")


@_attrs_define
class SceneSummary:
    """One saved scene as listed by `GET /api/v1/scenes`.

    Attributes:
        id (str):
        name (str):
        activation_brightness (float | None | Unset): Brightness applied on activation, when the scene sets one.
        active_zones (list[str] | Unset): The lighting zones that show this scene now. Empty when it is not
            active, or when scenes above it own every zone it covers.
        covers (list[str] | Unset): The lighting zones the scene has a look for. Activating it changes
            these and leaves every other zone alone.
        description (None | str | Unset):
        enabled (bool | Unset): Whether the scene participates in activation. Defaults true for
            daemons that predate the field.
        layout_id (None | str | Unset):
        mutation_mode (str | Unset): Live vs snapshot-locked. Lets scene pickers mark locked scenes
            without inferring lock state from the live scene kind.
        priority (int | Unset):
    """

    id: str
    name: str
    activation_brightness: float | None | Unset = UNSET
    active_zones: list[str] | Unset = UNSET
    covers: list[str] | Unset = UNSET
    description: None | str | Unset = UNSET
    enabled: bool | Unset = UNSET
    layout_id: None | str | Unset = UNSET
    mutation_mode: str | Unset = UNSET
    priority: int | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        id = self.id

        name = self.name

        activation_brightness: float | None | Unset
        if isinstance(self.activation_brightness, Unset):
            activation_brightness = UNSET
        else:
            activation_brightness = self.activation_brightness

        active_zones: list[str] | Unset = UNSET
        if not isinstance(self.active_zones, Unset):
            active_zones = self.active_zones

        covers: list[str] | Unset = UNSET
        if not isinstance(self.covers, Unset):
            covers = self.covers

        description: None | str | Unset
        if isinstance(self.description, Unset):
            description = UNSET
        else:
            description = self.description

        enabled = self.enabled

        layout_id: None | str | Unset
        if isinstance(self.layout_id, Unset):
            layout_id = UNSET
        else:
            layout_id = self.layout_id

        mutation_mode = self.mutation_mode

        priority = self.priority

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "id": id,
                "name": name,
            }
        )
        if activation_brightness is not UNSET:
            field_dict["activation_brightness"] = activation_brightness
        if active_zones is not UNSET:
            field_dict["active_zones"] = active_zones
        if covers is not UNSET:
            field_dict["covers"] = covers
        if description is not UNSET:
            field_dict["description"] = description
        if enabled is not UNSET:
            field_dict["enabled"] = enabled
        if layout_id is not UNSET:
            field_dict["layout_id"] = layout_id
        if mutation_mode is not UNSET:
            field_dict["mutation_mode"] = mutation_mode
        if priority is not UNSET:
            field_dict["priority"] = priority

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        id = d.pop("id")

        name = d.pop("name")

        def _parse_activation_brightness(data: object) -> float | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(float | None | Unset, data)

        activation_brightness = _parse_activation_brightness(
            d.pop("activation_brightness", UNSET)
        )

        active_zones = cast(list[str], d.pop("active_zones", UNSET))

        covers = cast(list[str], d.pop("covers", UNSET))

        def _parse_description(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        description = _parse_description(d.pop("description", UNSET))

        enabled = d.pop("enabled", UNSET)

        def _parse_layout_id(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        layout_id = _parse_layout_id(d.pop("layout_id", UNSET))

        mutation_mode = d.pop("mutation_mode", UNSET)

        priority = d.pop("priority", UNSET)

        scene_summary = cls(
            id=id,
            name=name,
            activation_brightness=activation_brightness,
            active_zones=active_zones,
            covers=covers,
            description=description,
            enabled=enabled,
            layout_id=layout_id,
            mutation_mode=mutation_mode,
            priority=priority,
        )

        scene_summary.additional_properties = d
        return scene_summary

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
