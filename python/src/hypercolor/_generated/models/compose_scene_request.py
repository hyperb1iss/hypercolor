from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING, Any, TypeVar, cast

from attrs import define as _attrs_define
from typing_extensions import Self

from ..types import UNSET, Unset

if TYPE_CHECKING:
    from ..models.compose_scene_request_palette import ComposeSceneRequestPalette
    from ..models.compose_zone import ComposeZone


T = TypeVar("T", bound="ComposeSceneRequest")


@_attrs_define
class ComposeSceneRequest:
    """Design a scene off the live stack. A preview never adds a library entry.

    Attributes:
        name (str):
        zones (list[ComposeZone]):
        mutation_mode (None | str | Unset): Save a locked snapshot by default. Choose live to edit the new look
            in place after activation.
        palette (ComposeSceneRequestPalette | Unset): Hex colors by fixture role, for example key, fill and accent.
        preview (bool | Unset): Omit or set true to inspect the result before saving.
        revision (int | None | Unset): Bind a save to the daemon run and revision returned by the preview.
        run_epoch (None | str | Unset):
    """

    name: str
    zones: list[ComposeZone]
    mutation_mode: None | str | Unset = UNSET
    palette: ComposeSceneRequestPalette | Unset = UNSET
    preview: bool | Unset = UNSET
    revision: int | None | Unset = UNSET
    run_epoch: None | str | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        name = self.name

        zones = []
        for zones_item_data in self.zones:
            zones_item = zones_item_data.to_dict()
            zones.append(zones_item)

        mutation_mode: None | str | Unset
        if isinstance(self.mutation_mode, Unset):
            mutation_mode = UNSET
        else:
            mutation_mode = self.mutation_mode

        palette: dict[str, Any] | Unset = UNSET
        if not isinstance(self.palette, Unset):
            palette = self.palette.to_dict()

        preview = self.preview

        revision: int | None | Unset
        if isinstance(self.revision, Unset):
            revision = UNSET
        else:
            revision = self.revision

        run_epoch: None | str | Unset
        if isinstance(self.run_epoch, Unset):
            run_epoch = UNSET
        else:
            run_epoch = self.run_epoch

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "name": name,
                "zones": zones,
            }
        )
        if mutation_mode is not UNSET:
            field_dict["mutation_mode"] = mutation_mode
        if palette is not UNSET:
            field_dict["palette"] = palette
        if preview is not UNSET:
            field_dict["preview"] = preview
        if revision is not UNSET:
            field_dict["revision"] = revision
        if run_epoch is not UNSET:
            field_dict["run_epoch"] = run_epoch

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        from ..models.compose_scene_request_palette import (
            ComposeSceneRequestPalette,
        )
        from ..models.compose_zone import ComposeZone

        d = dict(src_dict)
        name = d.pop("name")

        zones = []
        _zones = d.pop("zones")
        for zones_item_data in _zones:
            zones_item = ComposeZone.from_dict(zones_item_data)

            zones.append(zones_item)

        def _parse_mutation_mode(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        mutation_mode = _parse_mutation_mode(d.pop("mutation_mode", UNSET))

        _palette = d.pop("palette", UNSET)
        palette: ComposeSceneRequestPalette | Unset
        if isinstance(_palette, Unset):
            palette = UNSET
        else:
            palette = ComposeSceneRequestPalette.from_dict(_palette)

        preview = d.pop("preview", UNSET)

        def _parse_revision(data: object) -> int | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(int | None | Unset, data)

        revision = _parse_revision(d.pop("revision", UNSET))

        def _parse_run_epoch(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        run_epoch = _parse_run_epoch(d.pop("run_epoch", UNSET))

        compose_scene_request = cls(
            name=name,
            zones=zones,
            mutation_mode=mutation_mode,
            palette=palette,
            preview=preview,
            revision=revision,
            run_epoch=run_epoch,
        )

        return compose_scene_request
