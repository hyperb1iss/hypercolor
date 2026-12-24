#!/usr/bin/env bash
set -euo pipefail

# Playwright runs its own apt-get under sudo later in the job. Keep both
# installs on the runner's signed Ubuntu mirrors, including its arm64 mirror.
if [[ ${RUNNER_ENVIRONMENT:-} != github-hosted || ! -s /etc/apt/sources.list.d/ubuntu.sources ]]; then
  echo "Expected a GitHub-hosted runner with ubuntu.sources" >&2
  exit 1
fi

sudo tee /etc/apt/apt.conf.d/99hypercolor-ubuntu >/dev/null <<'APT'
Dir::Etc::sourcelist "/etc/apt/sources.list.d/ubuntu.sources";
Dir::Etc::sourceparts "-";
APT

apt=(
  sudo env DEBIAN_FRONTEND=noninteractive timeout --kill-after=30s "$APT_STEP_TIMEOUT" apt-get
  -o Dpkg::Use-Pty=0
  -o Acquire::Retries="$APT_RETRIES"
  -o Acquire::http::Timeout="$APT_HTTP_TIMEOUT"
  -o Acquire::https::Timeout="$APT_HTTP_TIMEOUT"
)

# The runner lists its mirrors in order of preference.
mirrors=/etc/apt/apt-mirrors.txt
drop_first_mirror() {
  [[ -s $mirrors && $(grep -c . "$mirrors") -gt 1 ]] || return 0
  echo "::warning::Leaving Ubuntu mirror $(head -n1 "$mirrors")"
  sudo sed -i 1d "$mirrors"
}

# A mirror can slow to a trickle without ever tripping apt's own timeout,
# which only counts silence. Each try gets a limit, and the next one carries
# on from the files already downloaded.
download() {
  local try
  for try in 1 2 3; do
    if "${apt[@]}" "$@"; then
      return 0
    fi
    echo "apt-get $1 did not finish on try $try" >&2
    drop_first_mirror
  done
  return 1
}

download update
download install -y --no-install-recommends --download-only "$@"
"${apt[@]}" install -y --no-install-recommends "$@"
