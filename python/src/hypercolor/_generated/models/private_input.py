from ..tolerant_enum import TolerantStrEnum


class PrivateInput(TolerantStrEnum):
    AUDIO = "audio"
    KEYBOARD = "keyboard"
    MEDIA = "media"
    SCREEN = "screen"

    def __str__(self) -> str:
        return str(self.value)
