from http import HTTPStatus
from io import BytesIO
from typing import Any, cast
from urllib.parse import quote

import httpx

from ... import errors
from ...client import AuthenticatedClient, Client
from ...models.api_error_body import ApiErrorBody
from ...models.canvas_image_format import CanvasImageFormat
from ...types import UNSET, File, Response, Unset


def _get_kwargs(
    zone: str,
    *,
    format_: CanvasImageFormat | Unset = UNSET,
    width: int | Unset = UNSET,
    height: int | Unset = UNSET,
    if_none_match: str | Unset = UNSET,
) -> dict[str, Any]:
    headers: dict[str, Any] = {}
    if not isinstance(if_none_match, Unset):
        headers["If-None-Match"] = if_none_match

    params: dict[str, Any] = {}

    json_format_: str | Unset = UNSET
    if not isinstance(format_, Unset):
        json_format_ = format_.value

    params["format"] = json_format_

    params["width"] = width

    params["height"] = height

    params = {k: v for k, v in params.items() if v is not UNSET and v is not None}

    _kwargs: dict[str, Any] = {
        "method": "get",
        "url": "/api/v1/scene/zones/{zone}/frame".format(
            zone=quote(str(zone), safe=""),
        ),
        "params": params,
    }

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Any | ApiErrorBody | File | None:
    if response.status_code == 200:
        response_200 = File(payload=BytesIO(response.content))

        return response_200

    if response.status_code == 304:
        response_304 = cast(Any, None)
        return response_304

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

    if response.status_code == 503:
        response_503 = ApiErrorBody.from_dict(response.json())

        return response_503

    if client.raise_on_unexpected_status:
        raise errors.UnexpectedStatus(response.status_code, response.content)
    else:
        return None


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[Any | ApiErrorBody | File]:
    return Response(
        status_code=HTTPStatus(response.status_code),
        content=response.content,
        headers=response.headers,
        parsed=_parse_response(client=client, response=response),
    )


def sync_detailed(
    zone: str,
    *,
    client: AuthenticatedClient | Client,
    format_: CanvasImageFormat | Unset = UNSET,
    width: int | Unset = UNSET,
    height: int | Unset = UNSET,
    if_none_match: str | Unset = UNSET,
) -> Response[Any | ApiErrorBody | File]:
    """Capture a still image of a live zone

    Args:
        zone (str):
        format_ (CanvasImageFormat | Unset): Image encoding for a canvas capture.
        width (int | Unset):
        height (int | Unset):
        if_none_match (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[Any | ApiErrorBody | File]
    """

    kwargs = _get_kwargs(
        zone=zone,
        format_=format_,
        width=width,
        height=height,
        if_none_match=if_none_match,
    )

    response = client.get_httpx_client().request(
        **kwargs,
    )

    return _build_response(client=client, response=response)


def sync(
    zone: str,
    *,
    client: AuthenticatedClient | Client,
    format_: CanvasImageFormat | Unset = UNSET,
    width: int | Unset = UNSET,
    height: int | Unset = UNSET,
    if_none_match: str | Unset = UNSET,
) -> Any | ApiErrorBody | File | None:
    """Capture a still image of a live zone

    Args:
        zone (str):
        format_ (CanvasImageFormat | Unset): Image encoding for a canvas capture.
        width (int | Unset):
        height (int | Unset):
        if_none_match (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Any | ApiErrorBody | File
    """

    return sync_detailed(
        zone=zone,
        client=client,
        format_=format_,
        width=width,
        height=height,
        if_none_match=if_none_match,
    ).parsed


async def asyncio_detailed(
    zone: str,
    *,
    client: AuthenticatedClient | Client,
    format_: CanvasImageFormat | Unset = UNSET,
    width: int | Unset = UNSET,
    height: int | Unset = UNSET,
    if_none_match: str | Unset = UNSET,
) -> Response[Any | ApiErrorBody | File]:
    """Capture a still image of a live zone

    Args:
        zone (str):
        format_ (CanvasImageFormat | Unset): Image encoding for a canvas capture.
        width (int | Unset):
        height (int | Unset):
        if_none_match (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[Any | ApiErrorBody | File]
    """

    kwargs = _get_kwargs(
        zone=zone,
        format_=format_,
        width=width,
        height=height,
        if_none_match=if_none_match,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    zone: str,
    *,
    client: AuthenticatedClient | Client,
    format_: CanvasImageFormat | Unset = UNSET,
    width: int | Unset = UNSET,
    height: int | Unset = UNSET,
    if_none_match: str | Unset = UNSET,
) -> Any | ApiErrorBody | File | None:
    """Capture a still image of a live zone

    Args:
        zone (str):
        format_ (CanvasImageFormat | Unset): Image encoding for a canvas capture.
        width (int | Unset):
        height (int | Unset):
        if_none_match (str | Unset):

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Any | ApiErrorBody | File
    """

    return (
        await asyncio_detailed(
            zone=zone,
            client=client,
            format_=format_,
            width=width,
            height=height,
            if_none_match=if_none_match,
        )
    ).parsed
