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
"${apt[@]}" update
"${apt[@]}" install -y --no-install-recommends "$@"
