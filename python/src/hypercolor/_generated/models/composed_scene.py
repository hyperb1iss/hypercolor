from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, TypeVar, cast

from attrs import define as _attrs_define
from attrs import field as _attrs_field
from typing_extensions import Self

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.composed_zone import ComposedZone


T = TypeVar("T", bound="ComposedScene")


@_attrs_define
class ComposedScene:
    """Resolved targets. Only a save returns a scene id for activation.

    Attributes:
        name (str):
        preview (bool):
        revision (int):
        run_epoch (str):
        zones (list[ComposedZone]):
        scene_id (None | str | Unset):
    """

    name: str
    preview: bool
    revision: int
    run_epoch: str
    zones: list[ComposedZone]
    scene_id: None | str | Unset = UNSET
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        name = self.name

        preview = self.preview

        revision = self.revision

        run_epoch = self.run_epoch

        zones = []
        for zones_item_data in self.zones:
            zones_item = zones_item_data.to_dict()
            zones.append(zones_item)

        scene_id: None | str | Unset
        if isinstance(self.scene_id, Unset):
            scene_id = UNSET
        else:
            scene_id = self.scene_id

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "name": name,
                "preview": preview,
                "revision": revision,
                "run_epoch": run_epoch,
                "zones": zones,
            }
        )
        if scene_id is not UNSET:
            field_dict["scene_id"] = scene_id

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.composed_zone import ComposedZone

        d = dict(src_dict)
        name = d.pop("name")

        preview = d.pop("preview")

        revision = d.pop("revision")

        run_epoch = d.pop("run_epoch")

        zones = []
        _zones = d.pop("zones")
        for zones_item_data in _zones:
            zones_item = ComposedZone.from_dict(zones_item_data)

            zones.append(zones_item)

        def _parse_scene_id(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        scene_id = _parse_scene_id(d.pop("scene_id", UNSET))

        composed_scene = cls(
            name=name,
            preview=preview,
            revision=revision,
            run_epoch=run_epoch,
            zones=zones,
            scene_id=scene_id,
        )

        composed_scene.additional_properties = d
        return composed_scene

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
