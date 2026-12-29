#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
mode="${1:-baseline}"

if [[ "$mode" != "baseline" && "$mode" != "--strict" && "$mode" != "strict" ]]; then
  echo "usage: scripts/check-oss-boundary.sh [--strict]" >&2
  exit 2
fi

strict=false
if [[ "$mode" == "--strict" || "$mode" == "strict" ]]; then
  strict=true
fi

rg_args=(
  --hidden
  --line-number
  --glob '!.git/**'
  --glob '!target/**'
  --glob '!effects/hypercolor/**'
  --glob '!crates/hypercolor-driver-govee/**'
  --glob '!docs/specs/49-govee-driver.md'
  --glob '!scripts/check-oss-boundary.sh'
)

fail=0

check_absent() {
  local label="$1"
  local pattern="$2"

  # Search the repo from inside its root with a relative path (`.`) so the
  # relative `--glob '!...'` exclusions below anchor correctly. ripgrep only
  # anchors leading-path globs against the search root when that root is
  # relative; passing an absolute `$repo_root` leaves `scripts/...`, `.git/**`,
  # and the doc excludes unanchored, which produced false positives against the
  # script's own pattern table and `.git/COMMIT_EDITMSG`.
  local status=0
  (cd "$repo_root" && rg "${rg_args[@]}" --regexp "$pattern" .) || status=$?
  # rg exits 1 when nothing matched. Anything else means it did not search.
  case "$status" in
    0)
      echo "forbidden OSS boundary marker found: $label" >&2
      fail=1
      ;;
    1) ;;
    *)
      echo "OSS boundary check could not search for: $label (rg exit $status)" >&2
      exit 2
      ;;
  esac
}

if [[ "$strict" == false ]]; then
  echo "OSS boundary baseline mode is advisory."
  echo "Run scripts/check-oss-boundary.sh --strict or just verify for enforcement."
  exit 0
fi

check_absent "Hypercolor Cloud prose" 'Hypercolor Cloud'
check_absent "cloud sync roadmap" 'Cloud Sync'
check_absent "cloud API path" '/api/v1/cloud'
check_absent "cloud crate names" 'hypercolor-(cloud-api|cloud-client|cloud-ui|daemon-link)'
check_absent "unprefixed cloud crate names" '\b(cloud-api|cloud-client|cloud-ui|daemon-link)\b'
check_absent "official cloud feature" 'official-cloud'
check_absent "cloud CLI command docs" 'hypercolor cloud|`cloud`[[:space:]]*\|[[:space:]]*Cloud login'
check_absent "cloud runtime state" 'cloud_(login_sessions|connection|socket)'
check_absent "cloud endpoints" 'api\.hypercolor\.lighting/v1/daemon|hypercolor\.lighting/(activate|api/auth/device)|app\.hypercolor\.lighting'
check_absent "cloud entitlement feature key" 'hc\.cloud_sync'
check_absent "commercial updater crate" 'hypercolor-updater'
check_absent "commercial update endpoints" '/v1/updates|updates\.hypercolor\.lighting'
check_absent "commercial update docs" 'entitlement-gated|proprietary cloud server|docs/design/(50-update-pipeline|52-updater-client)'
check_absent "private product name" 'Hypercolor\+'
check_absent "company registration details" 'Hyperbliss Technologies,? (LLC|Inc)|D-U-N-S|\bDUNS\b'
check_absent "where credentials are kept" '1Password|\bop://'

if [[ "$fail" -ne 0 ]]; then
  echo "This repository is public. See docs/design/69-oss-internal-boundary.md." >&2
fi
exit "$fail"
