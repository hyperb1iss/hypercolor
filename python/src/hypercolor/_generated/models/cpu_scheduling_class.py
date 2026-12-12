from ..tolerant_enum import TolerantStrEnum


class CpuSchedulingClass(TolerantStrEnum):
    BATCH = "batch"
    IDLE = "idle"
    NORMAL = "normal"
    REALTIME = "realtime"
    UNKNOWN = "unknown"

    def __str__(self) -> str:
        return str(self.value)
