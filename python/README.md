# Hypercolor Python

Async Python client and WebSocket helpers for the Hypercolor daemon.

This package lives inside the main Hypercolor repository at `python/`. It is a
standalone uv project, so Python contributors can work here without touching the
Rust workspace.

Generation details live in `../docs/development/CLIENT_GENERATION.md`.

## Install

The client is published to PyPI as [`hypercolor`](https://pypi.org/project/hypercolor/)
(alpha):

```bash
uv add hypercolor
```

For development inside this repository:

```bash
uv sync
```

## Quick Start

```python
import asyncio

from hypercolor import HypercolorClient


async def main() -> None:
    async with HypercolorClient() as client:
        status = await client.get_status()
        devices = await client.get_devices()

    print(status.running)
    print([device.name for device in devices])


asyncio.run(main())
```

The async client is the primary API. Use `SyncHypercolorClient` for scripts or
small tools that are not already running an event loop.

```python
from hypercolor import SyncHypercolorClient

with SyncHypercolorClient() as client:
    print(client.get_status().global_brightness)
```

Both clients connect to `127.0.0.1:9420`. For a daemon on another machine, pass
its address and a key: `HypercolorClient("192.0.2.10", api_key="...")`.

## Drivers

`get_drivers()` lists the drivers the daemon was built with, what each one can do,
and, for USB drivers, the device protocols it speaks.

```python
import asyncio

from hypercolor import HypercolorClient


async def main() -> None:
    async with HypercolorClient() as client:
        for driver in await client.get_drivers():
            if driver.descriptor.capabilities.protocol_catalog:
                print(driver.descriptor.display_name)
                print([protocol.display_name for protocol in driver.protocols or []])


asyncio.run(main())
```

## Effects

```python
import asyncio

from hypercolor import HypercolorClient


async def main() -> None:
    async with HypercolorClient() as client:
        effects = await client.get_effects()
        borealis = next(effect for effect in effects if effect.name == "Borealis")

        await client.apply_effect(
            borealis.id,
            controls={"speed": 5, "palette": "SilkCircuit"},
            transition="cut",
        )


asyncio.run(main())
```

Without `zone`, the effect goes to the main zone. To change one part of the rig,
name the zone:

```python
import asyncio

from hypercolor import HypercolorClient, scene_fence


async def main() -> None:
    async with HypercolorClient() as client:
        scene = await client.get_live_scene()
        print([zone.name for zone in scene.zones])

        await client.update_zone("Desk", brightness=0.5, if_match=scene_fence(scene))


asyncio.run(main())
```

`if_match` is optional. With it, the daemon refuses the change and the client
raises `HypercolorPreconditionError` if something else changed the lights since
you read the scene.

## Control Surfaces

A control surface is the set of settings and actions a device or driver offers.
Pass ordinary Python values. Use a `timedelta` for a duration, because a bare
number is sent as an integer and refused.

```python
import asyncio
from datetime import timedelta

from hypercolor import HypercolorClient


async def main() -> None:
    async with HypercolorClient() as client:
        surface = await client.get_device_controls("Desk Keyboard")

        await client.set_control_values(
            surface.surface_id,
            {
                "enabled": True,
                "brightness": 0.88,
            },
        )

        await client.invoke_control_action(
            surface.surface_id,
            "identify",
            {"duration_ms": timedelta(milliseconds=750)},
        )


asyncio.run(main())
```

For a type Python has no value for, such as a color, spell out the kind. Inside
the same function:

```python
await client.invoke_control_action(
    surface.surface_id,
    "identify",
    {"color": {"kind": "color_rgb", "value": [128, 255, 234]}},
)
```

## WebSocket Events

```python
import asyncio

from hypercolor import HypercolorClient
from hypercolor.websocket import EventMessage, MetricsMessage


async def main() -> None:
    async with HypercolorClient() as client:
        async with client.events() as stream:
            await stream.subscribe("events", "metrics")

            async for message in stream:
                if isinstance(message, EventMessage):
                    print(message.event, message.data)
                elif isinstance(message, MetricsMessage):
                    print(message.data)


asyncio.run(main())
```

LED frames, the audio spectrum, and previews arrive as dataclasses, so you never
parse the wire format. Events are not replayed after a reconnect, so read again
whatever you keep a copy of.

Event and metrics messages carry `mono_us`, the publication time in
microseconds on the daemon's monotonic clock, beside the wall-clock
`timestamp`. Order and time messages with `mono_us`: it never moves backwards
when the host clock steps. `stream.hello.clock_epoch` names the clock, and a
reconnect that reports a different epoch means the daemon restarted and old
stamps no longer line up. Command responses carry `mono_us` too, read
after the command finished, so it falls inside each request's round trip.

## Development

Use the local recipes from `python/`:

```bash
just verify
just fix
just generate
just generate-check
```

From the root of the repository, `just python-verify` runs the same checks as
`just verify` here.

Manual equivalents:

```bash
uv run ruff check .
uv run ruff format --check .
uv run ty check
uv run python scripts/generate_ws_protocol.py --check
uv run pytest
uv run python scripts/generate_openapi_client.py --check
```
