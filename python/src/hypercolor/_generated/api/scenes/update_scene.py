from http import HTTPStatus
from typing import Any
from urllib.parse import quote

import httpx

from ... import errors
from ...client import AuthenticatedClient, Client
from ...models.api_error_body import ApiErrorBody
from ...models.replace_scene_request import ReplaceSceneRequest
from ...models.update_scene_response_200 import UpdateSceneResponse200
from ...types import UNSET, Response, Unset


def _get_kwargs(
    id: str,
    *,
    body: ReplaceSceneRequest,
    if_match: str | Unset = UNSET,
) -> dict[str, Any]:
    headers: dict[str, Any] = {}
    if not isinstance(if_match, Unset):
        headers["If-Match"] = if_match

    _kwargs: dict[str, Any] = {
        "method": "put",
        "url": "/api/v1/scenes/{id}".format(
            id=quote(str(id), safe=""),
        ),
    }

    _kwargs["json"] = body.to_dict()

    headers["Content-Type"] = "application/json"

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ApiErrorBody | UpdateSceneResponse200 | None:
    if response.status_code == 200:
        response_200 = UpdateSceneResponse200.from_dict(response.json())

        return response_200

    if response.status_code == 400:
        response_400 = ApiErrorBody.from_dict(response.json())

        return response_400

    if response.status_code == 401:
        response_401 = ApiErrorBody.from_dict(response.json())

        return response_401

    if response.status_code == 403:
        response_403 = ApiErrorBody.from_dict(response.json())

        return response_403

    if response.status_code == 404:
        response_404 = ApiErrorBody.from_dict(response.json())

        return response_404

    if response.status_code == 409:
        response_409 = ApiErrorBody.from_dict(response.json())

        return response_409

    if response.status_code == 412:
        response_412 = ApiErrorBody.from_dict(response.json())

        return response_412

    if response.status_code == 422:
        response_422 = ApiErrorBody.from_dict(response.json())

        return response_422

    if response.status_code == 429:
        response_429 = ApiErrorBody.from_dict(response.json())

        return response_429

    if response.status_code == 500:
        response_500 = ApiErrorBody.from_dict(response.json())

        return response_500

    if client.raise_on_unexpected_status:
        raise errors.UnexpectedStatus(response.status_code, response.content)
    else:
        return None


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[ApiErrorBody | UpdateSceneResponse200]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    id: str,
    *,
    client: AuthenticatedClient | Client,
    body: ReplaceSceneRequest,
    if_match: str | Unset = UNSET,
) -> Response[ApiErrorBody | UpdateSceneResponse200]:
    """Update scene

    Args:
        id (str):
        if_match (str | Unset):
        body (ReplaceSceneRequest): Whole-document replacement body for `PUT /api/v1/scenes/{id}`.

            Accepts the [`SceneDocument`] a `GET` returned, edited in place. A zone
            left out of `zones` is one the scene stops covering. The
            server-owned fields it echoes are checked rather than written: `id`,
            `kind`, and `is_default` must match the stored scene, and `revision`
            is an optimistic-concurrency precondition with the same meaning as
            `If-Match`.

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ApiErrorBody | UpdateSceneResponse200]
    """

    kwargs = _get_kwargs(
        id=id,
        body=body,
        if_match=if_match,
    )

    response = client.get_httpx_client().request(
        **kwargs,
    )

    return _build_response(client=client, response=response)


def sync(
    id: str,
    *,
    client: AuthenticatedClient | Client,
    body: ReplaceSceneRequest,
    if_match: str | Unset = UNSET,
) -> ApiErrorBody | UpdateSceneResponse200 | None:
    """Update scene

    Args:
        id (str):
        if_match (str | Unset):
        body (ReplaceSceneRequest): Whole-document replacement body for `PUT /api/v1/scenes/{id}`.

            Accepts the [`SceneDocument`] a `GET` returned, edited in place. A zone
            left out of `zones` is one the scene stops covering. The
            server-owned fields it echoes are checked rather than written: `id`,
            `kind`, and `is_default` must match the stored scene, and `revision`
            is an optimistic-concurrency precondition with the same meaning as
            `If-Match`.

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ApiErrorBody | UpdateSceneResponse200
    """

    return sync_detailed(
        id=id,
        client=client,
        body=body,
        if_match=if_match,
    ).parsed


async def asyncio_detailed(
    id: str,
    *,
    client: AuthenticatedClient | Client,
    body: ReplaceSceneRequest,
    if_match: str | Unset = UNSET,
) -> Response[ApiErrorBody | UpdateSceneResponse200]:
    """Update scene

    Args:
        id (str):
        if_match (str | Unset):
        body (ReplaceSceneRequest): Whole-document replacement body for `PUT /api/v1/scenes/{id}`.

            Accepts the [`SceneDocument`] a `GET` returned, edited in place. A zone
            left out of `zones` is one the scene stops covering. The
            server-owned fields it echoes are checked rather than written: `id`,
            `kind`, and `is_default` must match the stored scene, and `revision`
            is an optimistic-concurrency precondition with the same meaning as
            `If-Match`.

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ApiErrorBody | UpdateSceneResponse200]
    """

    kwargs = _get_kwargs(
        id=id,
        body=body,
        if_match=if_match,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    id: str,
    *,
    client: AuthenticatedClient | Client,
    body: ReplaceSceneRequest,
    if_match: str | Unset = UNSET,
) -> ApiErrorBody | UpdateSceneResponse200 | None:
    """Update scene

    Args:
        id (str):
        if_match (str | Unset):
        body (ReplaceSceneRequest): Whole-document replacement body for `PUT /api/v1/scenes/{id}`.

            Accepts the [`SceneDocument`] a `GET` returned, edited in place. A zone
            left out of `zones` is one the scene stops covering. The
            server-owned fields it echoes are checked rather than written: `id`,
            `kind`, and `is_default` must match the stored scene, and `revision`
            is an optimistic-concurrency precondition with the same meaning as
            `If-Match`.

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ApiErrorBody | UpdateSceneResponse200
    """

    return (
        await asyncio_detailed(
            id=id,
            client=client,
            body=body,
            if_match=if_match,
        )
    ).parsed
