from ..tolerant_enum import TolerantStrEnum


class ZoneAudio(TolerantStrEnum):
    NONE = "none"
    RIG = "rig"

    def __str__(self) -> str:
        return str(self.value)
