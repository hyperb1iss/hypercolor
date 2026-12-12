from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar, cast

from attrs import define as _attrs_define
from typing_extensions import Self

from ..models.zone_audio import ZoneAudio
from ..types import UNSET, Unset

T = TypeVar("T", bound="PatchZoneRequest")


@_attrs_define
class PatchZoneRequest:
    """`PATCH /scene/zones/{zone}` — name and structural fields.

    Attributes:
        audio (None | Unset | ZoneAudio):
        brightness (float | None | Unset):
        color (None | str | Unset): Tri-state: missing leaves the color, `null` clears it, a value
            sets it.
        enabled (bool | None | Unset):
        index (int | None | Unset): Move the zone to this position in the scene's zone order, clamped
            to the last slot. Zone order is Studio's tab order and the paint
            order of the scene preview projection.
        name (None | str | Unset):
    """

    audio: None | Unset | ZoneAudio = UNSET
    brightness: float | None | Unset = UNSET
    color: None | str | Unset = UNSET
    enabled: bool | None | Unset = UNSET
    index: int | None | Unset = UNSET
    name: None | str | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        audio: None | str | Unset
        if isinstance(self.audio, Unset):
            audio = UNSET
        elif isinstance(self.audio, ZoneAudio):
            audio = self.audio.value
        else:
            audio = self.audio

        brightness: float | None | Unset
        if isinstance(self.brightness, Unset):
            brightness = UNSET
        else:
            brightness = self.brightness

        color: None | str | Unset
        if isinstance(self.color, Unset):
            color = UNSET
        else:
            color = self.color

        enabled: bool | None | Unset
        if isinstance(self.enabled, Unset):
            enabled = UNSET
        else:
            enabled = self.enabled

        index: int | None | Unset
        if isinstance(self.index, Unset):
            index = UNSET
        else:
            index = self.index

        name: None | str | Unset
        if isinstance(self.name, Unset):
            name = UNSET
        else:
            name = self.name

        field_dict: dict[str, Any] = {}

        field_dict.update({})
        if audio is not UNSET:
            field_dict["audio"] = audio
        if brightness is not UNSET:
            field_dict["brightness"] = brightness
        if color is not UNSET:
            field_dict["color"] = color
        if enabled is not UNSET:
            field_dict["enabled"] = enabled
        if index is not UNSET:
            field_dict["index"] = index
        if name is not UNSET:
            field_dict["name"] = name

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)

        def _parse_audio(data: object) -> None | Unset | ZoneAudio:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            try:
                if not isinstance(data, str):
                    raise TypeError()
                audio_type_0 = ZoneAudio(data)

                return audio_type_0
            except (TypeError, ValueError, AttributeError, KeyError):
                pass
            return cast(None | Unset | ZoneAudio, data)

        audio = _parse_audio(d.pop("audio", UNSET))

        def _parse_brightness(data: object) -> float | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(float | None | Unset, data)

        brightness = _parse_brightness(d.pop("brightness", UNSET))

        def _parse_color(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        color = _parse_color(d.pop("color", UNSET))

        def _parse_enabled(data: object) -> bool | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(bool | None | Unset, data)

        enabled = _parse_enabled(d.pop("enabled", UNSET))

        def _parse_index(data: object) -> int | None | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(int | None | Unset, data)

        index = _parse_index(d.pop("index", UNSET))

        def _parse_name(data: object) -> None | str | Unset:
            if data is None:
                return data
            if isinstance(data, Unset):
                return data
            return cast(None | str | Unset, data)

        name = _parse_name(d.pop("name", UNSET))

        patch_zone_request = cls(
            audio=audio,
            brightness=brightness,
            color=color,
            enabled=enabled,
            index=index,
            name=name,
        )

        return patch_zone_request
