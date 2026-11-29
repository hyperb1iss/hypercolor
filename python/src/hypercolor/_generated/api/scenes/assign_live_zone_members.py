from http import HTTPStatus
from typing import Any
from urllib.parse import quote

import httpx

from ... import errors
from ...client import AuthenticatedClient, Client
from ...models.api_error_body import ApiErrorBody
from ...models.assign_live_zone_members_response_200 import (
    AssignLiveZoneMembersResponse200,
)
from ...models.assign_members_request import AssignMembersRequest
from ...types import UNSET, Response, Unset


def _get_kwargs(
    zone: str,
    *,
    body: AssignMembersRequest,
    if_match: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> dict[str, Any]:
    headers: dict[str, Any] = {}
    if not isinstance(if_match, Unset):
        headers["If-Match"] = if_match

    if not isinstance(idempotency_key, Unset):
        headers["Idempotency-Key"] = idempotency_key

    _kwargs: dict[str, Any] = {
        "method": "post",
        "url": "/api/v1/scene/zones/{zone}/members".format(
            zone=quote(str(zone), safe=""),
        ),
    }

    _kwargs["json"] = body.to_dict()

    headers["Content-Type"] = "application/json"

    _kwargs["headers"] = headers
    return _kwargs


def _parse_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> ApiErrorBody | AssignLiveZoneMembersResponse200 | None:
    if response.status_code == 200:
        response_200 = AssignLiveZoneMembersResponse200.from_dict(response.json())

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

    if response.status_code == 503:
        response_503 = ApiErrorBody.from_dict(response.json())

        return response_503

    if client.raise_on_unexpected_status:
        raise errors.UnexpectedStatus(response.status_code, response.content)
    else:
        return None


def _build_response(
    *, client: AuthenticatedClient | Client, response: httpx.Response
) -> Response[ApiErrorBody | AssignLiveZoneMembersResponse200]:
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
    body: AssignMembersRequest,
    if_match: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> Response[ApiErrorBody | AssignLiveZoneMembersResponse200]:
    """Assign members to a live zone

    Args:
        zone (str):
        if_match (str | Unset):
        idempotency_key (str | Unset):
        body (AssignMembersRequest): `POST /scene/zones/{zone}/members` — assign device segments.

            The request names a device and its segments, or the exact outputs to
            assign; the response's zone resource carries the membership ids
            (Spec 78 §1.2).

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ApiErrorBody | AssignLiveZoneMembersResponse200]
    """

    kwargs = _get_kwargs(
        zone=zone,
        body=body,
        if_match=if_match,
        idempotency_key=idempotency_key,
    )

    response = client.get_httpx_client().request(
        **kwargs,
    )

    return _build_response(client=client, response=response)


def sync(
    zone: str,
    *,
    client: AuthenticatedClient | Client,
    body: AssignMembersRequest,
    if_match: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> ApiErrorBody | AssignLiveZoneMembersResponse200 | None:
    """Assign members to a live zone

    Args:
        zone (str):
        if_match (str | Unset):
        idempotency_key (str | Unset):
        body (AssignMembersRequest): `POST /scene/zones/{zone}/members` — assign device segments.

            The request names a device and its segments, or the exact outputs to
            assign; the response's zone resource carries the membership ids
            (Spec 78 §1.2).

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ApiErrorBody | AssignLiveZoneMembersResponse200
    """

    return sync_detailed(
        zone=zone,
        client=client,
        body=body,
        if_match=if_match,
        idempotency_key=idempotency_key,
    ).parsed


async def asyncio_detailed(
    zone: str,
    *,
    client: AuthenticatedClient | Client,
    body: AssignMembersRequest,
    if_match: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> Response[ApiErrorBody | AssignLiveZoneMembersResponse200]:
    """Assign members to a live zone

    Args:
        zone (str):
        if_match (str | Unset):
        idempotency_key (str | Unset):
        body (AssignMembersRequest): `POST /scene/zones/{zone}/members` — assign device segments.

            The request names a device and its segments, or the exact outputs to
            assign; the response's zone resource carries the membership ids
            (Spec 78 §1.2).

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        Response[ApiErrorBody | AssignLiveZoneMembersResponse200]
    """

    kwargs = _get_kwargs(
        zone=zone,
        body=body,
        if_match=if_match,
        idempotency_key=idempotency_key,
    )

    response = await client.get_async_httpx_client().request(**kwargs)

    return _build_response(client=client, response=response)


async def asyncio(
    zone: str,
    *,
    client: AuthenticatedClient | Client,
    body: AssignMembersRequest,
    if_match: str | Unset = UNSET,
    idempotency_key: str | Unset = UNSET,
) -> ApiErrorBody | AssignLiveZoneMembersResponse200 | None:
    """Assign members to a live zone

    Args:
        zone (str):
        if_match (str | Unset):
        idempotency_key (str | Unset):
        body (AssignMembersRequest): `POST /scene/zones/{zone}/members` — assign device segments.

            The request names a device and its segments, or the exact outputs to
            assign; the response's zone resource carries the membership ids
            (Spec 78 §1.2).

    Raises:
        errors.UnexpectedStatus: If the server returns an undocumented status code and Client.raise_on_unexpected_status is True.
        httpx.TimeoutException: If the request takes longer than Client.timeout.

    Returns:
        ApiErrorBody | AssignLiveZoneMembersResponse200
    """

    return (
        await asyncio_detailed(
            zone=zone,
            client=client,
            body=body,
            if_match=if_match,
            idempotency_key=idempotency_key,
        )
    ).parsed
