from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar, cast

from attrs import define as _attrs_define
from typing_extensions import Self

from ..types import UNSET, Unset

T = TypeVar("T", bound="AssignMembersRequest")


@_attrs_define
class AssignMembersRequest:
    """`POST /scene/zones/{zone}/members` — assign device segments.

    The request names a device and its segments, or the exact outputs to
    assign; the response's zone resource carries the membership ids
    (Spec 78 §1.2).

        Attributes:
            device_id (str):
            outputs (list[str] | Unset): Exact outputs to assign by member id, such as one attachment
                component of a segment that carries several. Mutually exclusive
                with a non-empty `segments`.
            segments (list[str] | Unset): Segment names to assign; empty assigns the whole device on
                single-segment hardware. A segment carrying bound attachment
                components assigns every one of them.
    """

    device_id: str
    outputs: list[str] | Unset = UNSET
    segments: list[str] | Unset = UNSET

    def to_dict(self) -> dict[str, Any]:
        device_id = self.device_id

        outputs: list[str] | Unset = UNSET
        if not isinstance(self.outputs, Unset):
            outputs = self.outputs

        segments: list[str] | Unset = UNSET
        if not isinstance(self.segments, Unset):
            segments = self.segments

        field_dict: dict[str, Any] = {}

        field_dict.update(
            {
                "device_id": device_id,
            }
        )
        if outputs is not UNSET:
            field_dict["outputs"] = outputs
        if segments is not UNSET:
            field_dict["segments"] = segments

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        device_id = d.pop("device_id")

        outputs = cast(list[str], d.pop("outputs", UNSET))

        segments = cast(list[str], d.pop("segments", UNSET))

        assign_members_request = cls(
            device_id=device_id,
            outputs=outputs,
            segments=segments,
        )

        return assign_members_request
