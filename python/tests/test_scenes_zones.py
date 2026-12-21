"""Tests for the canonical live scene-tree client surface."""

from __future__ import annotations

import json
from typing import Any

import httpx
import msgspec
import pytest
import respx

from hypercolor._generated.api.scenes import create_live_zone_layer, replace_live_zone_layer
from hypercolor._generated.models import CreateLayerRequest, ReplaceLayerRequest
from hypercolor._generated.types import Unset
from hypercolor.client import HypercolorClient, scene_fence
from hypercolor.exceptions import HypercolorPreconditionError
from hypercolor.models import (
    ComposeSceneRequest,
    ComposeSceneRequestPalette,
    ComposeZone,
    LayerScope,
    SceneDocument,
)

SCENE_ID = "0193d2c0-0000-7000-8000-00000000aaaa"
ZONE_ID = "0193d2c0-0000-7000-8000-000000000001"
LAYER_ID = "0193d2c0-0000-7000-8000-000000000002"

ZONE: dict[str, Any] = {
    "id": ZONE_ID,
    "name": "Desk",
    "description": "Main desk lighting",
    "role": "primary",
    "enabled": True,
    "brightness": 0.8,
    "color": "#e135ff",
    "display_target": None,
    "members": [
        {
            "id": "out-strimer",
            "device_id": "usb:controller-1",
            "segment": "atx",
            "name": "ATX Strimer",
        }
    ],
    "layout": {
        "placements": [
            {
                "member": "out-strimer",
                "position": {"x": 0.5, "y": 0.5},
                "size": {"x": 0.4, "y": 0.2},
                "rotation": 0.0,
                "scale": 1.0,
                "orientation": "horizontal",
                "topology": {"type": "strip", "count": 24, "direction": "left_to_right"},
            }
        ]
    },
    "layers": [
        {
            "id": LAYER_ID,
            "name": "Aurora",
            "source": {
                "type": "effect",
                "effect_id": "aurora",
                "controls": {"speed": {"kind": "int", "value": 50}},
                "control_bindings": {},
                "preset_id": None,
            },
            "blend": "replace",
            "opacity": 1.0,
            "transform": {
                "anchor": {"x": 0.5, "y": 0.5},
                "scale": [1.0, 1.0],
                "rotation": 0.0,
                "fit": "cover",
            },
            "adjust": {
                "brightness": 1.0,
                "saturation": 1.0,
                "hue_shift": 0.0,
                "tint": [1.0, 1.0, 1.0, 1.0],
                "tint_strength": 0.0,
                "contrast": 0.0,
            },
            "bindings": [],
            "enabled": True,
        }
    ],
}

LIVE_SCENE = {
    "id": SCENE_ID,
    "name": "Battlestation",
    "description": "Daily desk scene",
    "kind": "named",
    "is_default": False,
    "unassigned_behavior": "off",
    "layout_id": None,
    "activation_brightness": 0.75,
    "transition": {
        "duration_ms": 1000,
        "easing": "Linear",
        "color_interpolation": "Oklab",
    },
    "priority": 50,
    "enabled": True,
    "metadata": {"room": "office"},
    "mutation_mode": "live",
    "revision": 12,
    "zones": [ZONE],
}


def _envelope(data: object) -> bytes:
    return msgspec.json.encode(
        {
            "data": data,
            "meta": {
                "api_version": "1.0",
                "request_id": "req_scene",
                "timestamp": "2026-08-19T00:00:00Z",
            },
        }
    )


@respx.mock
@pytest.mark.asyncio
async def test_get_scenes_decodes_mutation_mode(client: HypercolorClient) -> None:
    respx.get("http://hyperia.test:9420/api/v1/scenes").mock(
        return_value=httpx.Response(
            200,
            content=_envelope(
                {
                    "items": [
                        {
                            "id": SCENE_ID,
                            "name": "Battlestation",
                            "description": "Desk rig",
                            "enabled": True,
                            "priority": 50,
                            "mutation_mode": "snapshot",
                        }
                    ],
                    "total": 1,
                }
            ),
        )
    )

    scenes = await client.get_scenes()

    assert scenes[0].mutation_mode == "snapshot"


@respx.mock
@pytest.mark.asyncio
async def test_get_live_scene_uses_canonical_singleton(client: HypercolorClient) -> None:
    respx.get("http://hyperia.test:9420/api/v1/scene").mock(
        return_value=httpx.Response(200, content=_envelope(LIVE_SCENE))
    )

    scene = await client.get_live_scene()

    assert scene.revision == 12
    assert str(scene.zones[0].layers[0].id) == LAYER_ID


@respx.mock
@pytest.mark.asyncio
async def test_stored_scene_get_returns_complete_document(client: HypercolorClient) -> None:
    respx.get(f"http://hyperia.test:9420/api/v1/scenes/{SCENE_ID}").mock(
        return_value=httpx.Response(200, content=_envelope(LIVE_SCENE))
    )

    scene = await client.get_scene(SCENE_ID)

    assert scene.description == "Daily desk scene"
    assert scene.activation_brightness == 0.75
    assert not isinstance(scene.transition, Unset)
    assert scene.transition.to_dict()["color_interpolation"] == "Oklab"
    assert not isinstance(scene.metadata, Unset)
    assert scene.metadata.to_dict() == {"room": "office"}
    assert scene.zones[0].description == "Main desk lighting"


@respx.mock
@pytest.mark.asyncio
async def test_stored_scene_put_replaces_the_complete_document(
    client: HypercolorClient,
) -> None:
    route = respx.put(f"http://hyperia.test:9420/api/v1/scenes/{SCENE_ID}").mock(
        return_value=httpx.Response(200, content=_envelope(LIVE_SCENE))
    )
    scene = SceneDocument.from_dict(LIVE_SCENE)

    updated = await client.update_scene(SCENE_ID, scene, if_match=scene.revision)

    request = route.calls[0].request
    replacement = json.loads(request.content)
    assert request.headers["if-match"] == '"12"'
    # The read-back document travels whole; the daemon checks the
    # server-owned `is_default` and `revision` it echoes.
    assert replacement == LIVE_SCENE
    assert str(updated.zones[0].layers[0].id) == LAYER_ID


def _scoped_scene() -> dict[str, Any]:
    """The live scene with its one layer limited to the zone's one output."""
    layer = {**ZONE["layers"][0], "scope": {"outputs": ["out-strimer"]}}
    return {**LIVE_SCENE, "zones": [{**ZONE, "layers": [layer]}]}


@respx.mock
@pytest.mark.asyncio
async def test_a_scoped_layer_survives_a_scene_read_and_replace(
    client: HypercolorClient,
) -> None:
    scoped = _scoped_scene()
    respx.get(f"http://hyperia.test:9420/api/v1/scenes/{SCENE_ID}").mock(
        return_value=httpx.Response(200, content=_envelope(scoped))
    )
    route = respx.put(f"http://hyperia.test:9420/api/v1/scenes/{SCENE_ID}").mock(
        return_value=httpx.Response(200, content=_envelope(scoped))
    )

    scene = await client.get_scene(SCENE_ID)
    scope = scene.zones[0].layers[0].scope
    assert isinstance(scope, LayerScope)
    assert scope.outputs == ["out-strimer"]

    updated = await client.update_scene(SCENE_ID, scene)

    # The replacement echoes the scope it read, so the daemon keeps it. A
    # replacement that left the key out would keep it too; only an explicit
    # null clears a scope.
    replacement = json.loads(route.calls[0].request.content)
    assert replacement == scoped
    assert replacement["zones"][0]["layers"][0]["scope"] == {"outputs": ["out-strimer"]}
    kept = updated.zones[0].layers[0].scope
    assert isinstance(kept, LayerScope)
    assert kept.outputs == ["out-strimer"]


@respx.mock
@pytest.mark.asyncio
async def test_a_whole_zone_layer_reads_back_without_a_scope(client: HypercolorClient) -> None:
    respx.get(f"http://hyperia.test:9420/api/v1/scenes/{SCENE_ID}").mock(
        return_value=httpx.Response(200, content=_envelope(LIVE_SCENE))
    )
    route = respx.put(f"http://hyperia.test:9420/api/v1/scenes/{SCENE_ID}").mock(
        return_value=httpx.Response(200, content=_envelope(LIVE_SCENE))
    )

    scene = await client.get_scene(SCENE_ID)
    assert isinstance(scene.zones[0].layers[0].scope, Unset)

    await client.update_scene(SCENE_ID, scene)

    replacement = json.loads(route.calls[0].request.content)
    assert "scope" not in replacement["zones"][0]["layers"][0]


def test_layer_requests_round_trip_scope() -> None:
    source = ZONE["layers"][0]["source"]
    scope = {"outputs": ["out-strimer"]}

    created = create_live_zone_layer._get_kwargs(
        ZONE_ID,
        body=CreateLayerRequest.from_dict({"source": source, "scope": scope}),
    )
    assert created["method"] == "post"
    assert created["url"] == f"/api/v1/scene/zones/{ZONE_ID}/layers"
    assert created["json"]["scope"] == scope

    # A replace says one of three things about scope: nothing (the daemon
    # keeps the replaced layer's), null (whole zone), or a value.
    def replace_body(body: dict[str, Any]) -> dict[str, Any]:
        kwargs = replace_live_zone_layer._get_kwargs(
            ZONE_ID,
            LAYER_ID,
            body=ReplaceLayerRequest.from_dict(body),
        )
        assert kwargs["method"] == "put"
        assert kwargs["url"] == f"/api/v1/scene/zones/{ZONE_ID}/layers/{LAYER_ID}"
        return kwargs["json"]

    assert "scope" not in replace_body({"source": source})
    cleared = replace_body({"source": source, "scope": None})
    assert "scope" in cleared
    assert cleared["scope"] is None
    assert replace_body({"source": source, "scope": scope})["scope"] == scope

    kept = ReplaceLayerRequest.from_dict({"source": source})
    assert isinstance(kept.scope, Unset)
    kept.scope = LayerScope(outputs=["out-strimer"])
    assert kept.to_dict()["scope"] == scope


@respx.mock
@pytest.mark.asyncio
async def test_patch_live_scene_uses_one_revision_token(client: HypercolorClient) -> None:
    route = respx.patch("http://hyperia.test:9420/api/v1/scene").mock(
        return_value=httpx.Response(200, content=_envelope(LIVE_SCENE))
    )

    await client.patch_live_scene(
        unassigned_behavior={"fallback": ZONE_ID},
        if_match=11,
    )

    request = route.calls[0].request
    assert request.headers["if-match"] == '"11"'
    assert json.loads(request.content) == {"unassigned_behavior": {"fallback": ZONE_ID}}


@respx.mock
@pytest.mark.asyncio
async def test_deactivate_scene_uses_live_tree_route(client: HypercolorClient) -> None:
    route = respx.post("http://hyperia.test:9420/api/v1/scene/deactivate").mock(
        return_value=httpx.Response(200, content=_envelope(LIVE_SCENE))
    )

    scene = await client.deactivate_scene()

    assert route.called
    assert route.calls[0].request.content == b""
    assert scene.id == SCENE_ID

    await client.deactivate_scene(zones=["Theater"])
    assert json.loads(route.calls[1].request.content) == {"zones": ["Theater"]}

    await client.deactivate_scene(scene="Movie Night")
    assert json.loads(route.calls[2].request.content) == {"scene": "Movie Night"}

    await client.deactivate_scene(scene=SCENE_ID, zones=["Theater"], if_match="run-1:21")
    assert route.calls[3].request.headers["if-match"] == '"run-1:21"'
    assert json.loads(route.calls[3].request.content) == {
        "scene": SCENE_ID,
        "zones": ["Theater"],
    }


@respx.mock
@pytest.mark.asyncio
async def test_scenes_are_saved_and_activated_for_named_zones(client: HypercolorClient) -> None:
    summary = {
        "id": SCENE_ID,
        "name": "Movie Night",
        "mutation_mode": "snapshot",
        "covers": [ZONE_ID],
        "active_zones": [],
    }
    snapshot = respx.post("http://hyperia.test:9420/api/v1/scenes/snapshot").mock(
        return_value=httpx.Response(201, content=_envelope(summary))
    )
    activate = respx.post(f"http://hyperia.test:9420/api/v1/scenes/{SCENE_ID}/activate").mock(
        return_value=httpx.Response(
            200,
            content=_envelope(
                {
                    "scene": {"id": SCENE_ID, "name": "Movie Night"},
                    "activated": True,
                    "layout": {"applied": False},
                    "brightness": {"applied": False},
                }
            ),
        )
    )

    saved = await client.snapshot_scene("Movie Night", zones=("Theater",))
    await client.activate_scene(saved.id, zones=[ZONE_ID], if_match=18)
    assert activate.calls[0].request.headers["if-match"] == '"18"'

    delete = respx.delete(f"http://hyperia.test:9420/api/v1/scenes/{saved.id}").mock(
        return_value=httpx.Response(200, content=_envelope({"id": saved.id, "deleted": True}))
    )
    await client.delete_scene(saved.id, if_match="run-1:20")
    assert delete.calls[0].request.headers["if-match"] == '"run-1:20"'

    assert saved.covers == [ZONE_ID]
    assert json.loads(snapshot.calls[0].request.content) == {
        "name": "Movie Night",
        "zones": ["Theater"],
    }
    assert json.loads(activate.calls[0].request.content) == {"zones": [ZONE_ID]}


@respx.mock
@pytest.mark.asyncio
async def test_clear_scene_can_target_one_zone(client: HypercolorClient) -> None:
    route = respx.post("http://hyperia.test:9420/api/v1/scene/clear").mock(
        return_value=httpx.Response(200, content=_envelope(LIVE_SCENE))
    )

    scene = await client.clear_scene(zone=ZONE_ID, if_match=12)

    request = route.calls[0].request
    assert request.headers["if-match"] == '"12"'
    assert json.loads(request.content) == {"zone": ZONE_ID}
    assert scene.revision == 12


@respx.mock
@pytest.mark.asyncio
async def test_clear_scene_omits_body_when_clearing_every_zone(
    client: HypercolorClient,
) -> None:
    route = respx.post("http://hyperia.test:9420/api/v1/scene/clear").mock(
        return_value=httpx.Response(200, content=_envelope(LIVE_SCENE))
    )

    await client.clear_scene()

    request = route.calls[0].request
    assert request.content == b""
    assert "content-type" not in request.headers


@respx.mock
@pytest.mark.asyncio
async def test_get_zone_uses_live_tree_identity(client: HypercolorClient) -> None:
    route = respx.get(f"http://hyperia.test:9420/api/v1/scene/zones/{ZONE_ID}").mock(
        return_value=httpx.Response(200, content=_envelope(ZONE))
    )

    zone = await client.get_zone(ZONE_ID)

    assert route.called
    assert zone.members[0].id == "out-strimer"


@respx.mock
@pytest.mark.asyncio
async def test_create_zone_uses_live_tree_route(client: HypercolorClient) -> None:
    route = respx.post("http://hyperia.test:9420/api/v1/scene/zones").mock(
        return_value=httpx.Response(201, content=_envelope(ZONE))
    )

    zone = await client.create_zone(
        "Desk",
        role="custom",
        color="#e135ff",
        if_match=12,
    )

    request = route.calls[0].request
    assert request.headers["if-match"] == '"12"'
    assert json.loads(request.content) == {
        "name": "Desk",
        "role": "custom",
        "color": "#e135ff",
    }
    assert zone.id == ZONE_ID


@respx.mock
@pytest.mark.asyncio
async def test_stale_revision_raises_precondition_error(client: HypercolorClient) -> None:
    respx.post("http://hyperia.test:9420/api/v1/scene/zones").mock(
        return_value=httpx.Response(
            412,
            headers={"ETag": '"14"'},
            content=msgspec.json.encode(
                {
                    "error": {
                        "code": "precondition_failed",
                        "message": "version mismatch: expected 12, current 14",
                        "details": {"expected": 12, "current": 14},
                    },
                    "meta": {
                        "api_version": "1.0",
                        "request_id": "req_stale",
                        "timestamp": "2026-08-19T00:00:00Z",
                    },
                }
            ),
        )
    )

    with pytest.raises(HypercolorPreconditionError) as excinfo:
        await client.create_zone("Desk", if_match=12)

    assert excinfo.value.current_revision == 14


@respx.mock
@pytest.mark.asyncio
async def test_stale_revision_reads_an_epoch_qualified_etag(client: HypercolorClient) -> None:
    respx.post("http://hyperia.test:9420/api/v1/scene/zones").mock(
        return_value=httpx.Response(
            412,
            headers={"ETag": '"0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10:14"'},
            content=msgspec.json.encode(
                {
                    "error": {
                        "code": "precondition_failed",
                        "message": "version mismatch: expected 12, current 0b6f2b57:14",
                        "details": {
                            "expected": 12,
                            "current": 14,
                            "current_epoch": "0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10",
                        },
                    },
                    "meta": {
                        "api_version": "1.0",
                        "request_id": "req_stale_epoch",
                        "timestamp": "2026-08-19T00:00:00Z",
                    },
                }
            ),
        )
    )

    with pytest.raises(HypercolorPreconditionError) as excinfo:
        await client.create_zone("Desk", if_match=12)

    assert excinfo.value.current_revision == 14
    assert excinfo.value.current_fence == '"0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10:14"'


@respx.mock
@pytest.mark.asyncio
async def test_update_zone_distinguishes_clear_from_unset(client: HypercolorClient) -> None:
    route = respx.patch(f"http://hyperia.test:9420/api/v1/scene/zones/{ZONE_ID}").mock(
        return_value=httpx.Response(200, content=_envelope(ZONE))
    )

    await client.update_zone(ZONE_ID, brightness=0.5, color=None, if_match=12)

    assert json.loads(route.calls[0].request.content) == {
        "brightness": 0.5,
        "color": None,
    }


@respx.mock
@pytest.mark.asyncio
async def test_delete_zone_uses_live_tree_route(client: HypercolorClient) -> None:
    route = respx.delete(f"http://hyperia.test:9420/api/v1/scene/zones/{ZONE_ID}").mock(
        return_value=httpx.Response(200, content=_envelope(LIVE_SCENE))
    )

    scene = await client.delete_zone(ZONE_ID, if_match=13)

    assert route.calls[0].request.headers["if-match"] == '"13"'
    assert scene.revision == 12


@respx.mock
@pytest.mark.asyncio
async def test_assign_members_uses_device_and_segments(client: HypercolorClient) -> None:
    route = respx.post(f"http://hyperia.test:9420/api/v1/scene/zones/{ZONE_ID}/members").mock(
        return_value=httpx.Response(200, content=_envelope(ZONE))
    )

    zone = await client.assign_members(
        ZONE_ID,
        "usb:controller-1",
        segments=["atx"],
        if_match=14,
    )

    assert json.loads(route.calls[0].request.content) == {
        "device_id": "usb:controller-1",
        "segments": ["atx"],
    }
    assert zone.members[0].segment == "atx"


@respx.mock
@pytest.mark.asyncio
async def test_unassign_member_addresses_membership_id(client: HypercolorClient) -> None:
    route = respx.delete(
        f"http://hyperia.test:9420/api/v1/scene/zones/{ZONE_ID}/members/out-strimer"
    ).mock(return_value=httpx.Response(200, content=_envelope(ZONE)))

    await client.unassign_member(ZONE_ID, "out-strimer", if_match=15)

    assert route.calls[0].request.headers["if-match"] == '"15"'


@respx.mock
@pytest.mark.asyncio
async def test_set_zone_layout_uses_compact_placements(client: HypercolorClient) -> None:
    route = respx.put(f"http://hyperia.test:9420/api/v1/scene/zones/{ZONE_ID}/layout").mock(
        return_value=httpx.Response(200, content=_envelope(ZONE))
    )
    layout = ZONE["layout"]
    assert isinstance(layout, dict)

    zone = await client.set_zone_layout(ZONE_ID, layout, if_match=16)

    assert json.loads(route.calls[0].request.content) == layout
    assert zone.layout is not None
    assert not isinstance(zone.layout, Unset)
    assert zone.layout.to_dict() == layout


@respx.mock
@pytest.mark.asyncio
async def test_set_unassigned_behavior_patches_live_scene(client: HypercolorClient) -> None:
    route = respx.patch("http://hyperia.test:9420/api/v1/scene").mock(
        return_value=httpx.Response(200, content=_envelope(LIVE_SCENE))
    )

    await client.set_unassigned_behavior({"fallback": ZONE_ID}, if_match=17)

    assert json.loads(route.calls[0].request.content) == {
        "unassigned_behavior": {"fallback": ZONE_ID}
    }


EPOCH = "0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10"


def test_scene_fence_names_the_run_and_the_revision() -> None:
    assert scene_fence(SceneDocument.from_dict({**LIVE_SCENE, "run_epoch": EPOCH})) == (
        f'"{EPOCH}:12"'
    )
    assert scene_fence(SceneDocument.from_dict(LIVE_SCENE)) == '"12"'


@respx.mock
@pytest.mark.asyncio
@pytest.mark.parametrize(
    ("fence", "sent"),
    [
        (f'"{EPOCH}:12"', f'"{EPOCH}:12"'),
        (f"{EPOCH}:12", f'"{EPOCH}:12"'),
        (f' "{EPOCH}:12" ', f'"{EPOCH}:12"'),
        (12, '"12"'),
    ],
)
async def test_an_epoch_qualified_fence_is_sent_as_if_match(
    client: HypercolorClient, fence: int | str, sent: str
) -> None:
    route = respx.post("http://hyperia.test:9420/api/v1/scene/zones").mock(
        return_value=httpx.Response(201, content=_envelope(ZONE))
    )

    await client.create_zone("Desk", if_match=fence)

    assert route.calls[0].request.headers["if-match"] == sent


@respx.mock
@pytest.mark.asyncio
async def test_a_refusal_without_an_etag_still_reports_the_current_revision(
    client: HypercolorClient,
) -> None:
    respx.post("http://hyperia.test:9420/api/v1/scene/zones").mock(
        return_value=httpx.Response(
            412,
            content=msgspec.json.encode(
                {
                    "error": {
                        "code": "precondition_failed",
                        "message": "version mismatch",
                        "details": {"expected": 12, "current": 14, "current_epoch": EPOCH},
                    },
                    "meta": {
                        "api_version": "1.0",
                        "request_id": "req_no_etag",
                        "timestamp": "2026-08-19T00:00:00Z",
                    },
                }
            ),
        )
    )

    with pytest.raises(HypercolorPreconditionError) as excinfo:
        await client.create_zone("Desk", if_match=f"{EPOCH}:12")

    assert excinfo.value.current_revision == 14
    assert excinfo.value.current_fence is None


@respx.mock
@pytest.mark.asyncio
async def test_compose_scene_keeps_palette_and_revision(client: HypercolorClient) -> None:

    recipe = ComposeSceneRequest(
        name="Dusk",
        zones=[ComposeZone(zone="Desk", role="accent", enabled=False)],
        palette=ComposeSceneRequestPalette.from_dict({"accent": "#7700ff"}),
        preview=False,
        run_epoch="run-1",
        revision=17,
    )
    route = respx.post("http://hyperia.test:9420/api/v1/scenes/compose").mock(
        return_value=httpx.Response(
            200,
            content=_envelope(
                {
                    "name": "Dusk",
                    "preview": False,
                    "revision": 18,
                    "run_epoch": "run-1",
                    "zones": [],
                    "scene_id": SCENE_ID,
                }
            ),
        )
    )
    saved = await client.compose_scene(recipe)
    assert saved.scene_id == SCENE_ID
    assert json.loads(route.calls[0].request.content) == {
        "name": "Dusk",
        "preview": False,
        "run_epoch": "run-1",
        "revision": 17,
        "palette": {"accent": "#7700ff"},
        "zones": [{"zone": "Desk", "role": "accent", "enabled": False}],
    }
