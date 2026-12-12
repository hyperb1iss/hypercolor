from __future__ import annotations

from collections.abc import Mapping
from typing import Any, TypeVar

from attrs import define as _attrs_define
from attrs import field as _attrs_field
from typing_extensions import Self

from ..models.cpu_scheduling_class import CpuSchedulingClass

T = TypeVar("T", bound="CpuScheduling")


@_attrs_define
class CpuScheduling:
    """A thread's CPU scheduling class and nice value.

    Attributes:
        class_ (CpuSchedulingClass): The CPU scheduling class a thread runs in.
        nice (int): Nice value, from -20 (most CPU) to 19 (least). The idle class
            ignores it.
    """

    class_: CpuSchedulingClass
    nice: int
    additional_properties: dict[str, Any] = _attrs_field(init=False, factory=dict)

    def to_dict(self) -> dict[str, Any]:
        class_ = self.class_.value

        nice = self.nice

        field_dict: dict[str, Any] = {}
        field_dict.update(self.additional_properties)
        field_dict.update(
            {
                "class": class_,
                "nice": nice,
            }
        )

        return field_dict

    @classmethod
    def from_dict(cls, src_dict: Mapping[str, Any]) -> Self:
        d = dict(src_dict)
        class_ = CpuSchedulingClass(d.pop("class"))

        nice = d.pop("nice")

        cpu_scheduling = cls(
            class_=class_,
            nice=nice,
        )

        cpu_scheduling.additional_properties = d
        return cpu_scheduling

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
