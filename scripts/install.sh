#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
PROFILE="release"
SKIP_BUILD=0
SKIP_SYSTEM_HOOKS=0
ENABLE_SERVICE=1
START_SERVICE=1

PREFIX="${HOME:?HOME must not be empty}/.local"
BIN_DIR="${PREFIX}/bin"
DATA_DIR="${PREFIX}/share/hypercolor"
UI_DIR="${DATA_DIR}/ui"
EFFECTS_DIR="${DATA_DIR}/effects/bundled"
APP_DIR="${PREFIX}/share/applications"
BASH_COMPLETION_DIR="${PREFIX}/share/bash-completion/completions"
ZSH_COMPLETION_DIR="${PREFIX}/share/zsh/site-functions"
FISH_COMPLETION_DIR="${HOME}/.config/fish/completions"
SYSTEMD_USER_DIR="${HOME}/.config/systemd/user"

usage() {
  cat <<'EOF'
Usage: ./scripts/install.sh [options]

Options:
  --profile <release|preview>  Build profile to install (default: release)
  --skip-build                 Reuse existing build artifacts
  --skip-system-hooks          Skip sudo-managed udev/modules-load setup
  --no-enable-service          Install the user unit but do not enable it
  --no-start-service           Enable the user unit but do not start it now
  -h, --help                   Show this help
EOF
}

info() {
  printf '[install] %s\n' "$*"
}

warn() {
  printf '[install] warning: %s\n' "$*" >&2
}

die() {
  printf '[install] error: %s\n' "$*" >&2
  exit 1
}

require_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "missing required command: $1"
}

require_file() {
  [[ -e "$1" ]] || die "missing required file: $1"
}

profile_dir() {
  if [[ "$PROFILE" == "preview" ]]; then
    printf 'preview'
    return
  fi
  printf 'release'
}

account_home_dir() {
  local account_home=""

  if command -v getent >/dev/null 2>&1; then
    account_home="$(getent passwd "$(id -un)" | cut -d: -f6)"
  fi

  if [[ -z "${account_home}" ]]; then
    account_home="$(eval printf '%s' "~$(id -un)")"
  fi

  printf '%s' "${account_home}"
}

target_dir_candidates() {
  local account_home=""
  local -a candidates=()

  if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
    candidates+=("${CARGO_TARGET_DIR}")
  fi

  if [[ -n "${HYPERCOLOR_CACHE_DIR:-}" ]]; then
    candidates+=("${HYPERCOLOR_CACHE_DIR}/target")
  fi

  candidates+=("${HOME}/.cache/hypercolor/target")

  account_home="$(account_home_dir)"
  if [[ -n "${account_home}" && "${account_home}" != "${HOME}" ]]; then
    candidates+=("${account_home}/.cache/hypercolor/target")
  fi

  candidates+=("${ROOT_DIR}/target")

  printf '%s\n' "${candidates[@]}" | awk '!seen[$0]++'
}

resolve_artifact_dir() {
  local target_dir
  target_dir="$(profile_dir)"

  while IFS= read -r candidate; do
    [[ -n "${candidate}" ]] || continue
    if [[ -e "${candidate}/${target_dir}/hypercolor-daemon" \
      && -e "${candidate}/${target_dir}/hypercolor" \
      && -e "${candidate}/${target_dir}/hypercolor-app" ]]; then
      printf '%s/%s' "${candidate}" "${target_dir}"
      return
    fi
  done < <(target_dir_candidates)

  die "missing build artifacts for profile '${target_dir}' in any of: $(target_dir_candidates | paste -sd ', ' -)"
}

render_desktop_entry() {
  local target="$1"
  sed "s|@BIN_DIR@|${BIN_DIR}|g" \
    "${ROOT_DIR}/packaging/desktop/hypercolor.desktop.in" > "${target}"
}

install_completions() {
  install -d "${BASH_COMPLETION_DIR}" "${ZSH_COMPLETION_DIR}" "${FISH_COMPLETION_DIR}"
  "${BIN_DIR}/hypercolor" completions bash > "${BASH_COMPLETION_DIR}/hypercolor"
  "${BIN_DIR}/hypercolor" completions zsh > "${ZSH_COMPLETION_DIR}/_hypercolor"
  "${BIN_DIR}/hypercolor" completions fish > "${FISH_COMPLETION_DIR}/hypercolor.fish"
}

build_ui() {
  require_cmd bun
  require_cmd trunk

  info "installing UI dependencies"
  (
    cd "${ROOT_DIR}/crates/hypercolor-ui"
    bun install --frozen-lockfile
  )

  if command -v rustup >/dev/null 2>&1; then
    info "ensuring wasm target is installed"
    rustup target add wasm32-unknown-unknown >/dev/null
  else
    warn "rustup not found; assuming wasm32-unknown-unknown target already exists"
  fi

  info "building web UI"
  (
    cd "${ROOT_DIR}/crates/hypercolor-ui"
    HYPERCOLOR_FORCE_SCCACHE=1 env -u NO_COLOR \
      "${ROOT_DIR}/scripts/cargo-cache-build.sh" trunk build --release --locked
  )
}

build_effects() {
  info "installing SDK dependencies"
  (cd "${ROOT_DIR}/sdk" && bun install --frozen-lockfile)

  info "building SDK effects"
  (cd "${ROOT_DIR}/sdk" && bun run build:effects)
}

build_binaries() {
  local cargo_profile_flag=()

  require_cmd cargo
  if [[ "$PROFILE" == "preview" ]]; then
    cargo_profile_flag=(--profile preview)
  elif [[ "$PROFILE" != "release" ]]; then
    die "unsupported profile: ${PROFILE}"
  else
    cargo_profile_flag=(--release)
  fi

  info "building hypercolor daemon"
  "${ROOT_DIR}/scripts/cargo-cache-build.sh" \
    cargo build -p hypercolor-daemon --bin hypercolor-daemon "${cargo_profile_flag[@]}"

  info "building hypercolor CLI"
  "${ROOT_DIR}/scripts/cargo-cache-build.sh" \
    cargo build -p hypercolor --bin hypercolor "${cargo_profile_flag[@]}"

  info "building hypercolor app"
  "${ROOT_DIR}/scripts/cargo-cache-build.sh" \
    cargo build -p hypercolor-app --bin hypercolor-app "${cargo_profile_flag[@]}"

  build_ui
  build_effects
}

install_icons() {
  local svg_src="${ROOT_DIR}/packaging/icons/hypercolor.svg"
  local icon_base="${PREFIX}/share/icons/hicolor"
  local png_src size

  # The brand mark ships as pre-rendered PNGs; the traced SVG is still TBD
  # (e1bd5c14) and is installed only once it exists.
  for size in 48 128 256; do
    png_src="${ROOT_DIR}/packaging/icons/hypercolor-${size}.png"
    if [[ -f "${png_src}" ]]; then
      install -d "${icon_base}/${size}x${size}/apps"
      install -m644 "${png_src}" "${icon_base}/${size}x${size}/apps/hypercolor.png"
    fi
  done

  if [[ -f "${svg_src}" ]]; then
    install -d "${icon_base}/scalable/apps"
    install -Dm644 "${svg_src}" "${icon_base}/scalable/apps/hypercolor.svg"
  fi

  if command -v gtk-update-icon-cache &>/dev/null; then
    gtk-update-icon-cache -f -t "${icon_base}" 2>/dev/null || true
  fi
}

# A single-effect build writes to the same folder, and an interrupted one stops
# partway, so look for every effect in the source tree and not just for any page.
require_built_effects() {
  local entry name
  for entry in "${ROOT_DIR}"/sdk/src/{effects,faces}/*/main.ts; do
    name="$(basename "$(dirname "${entry}")")"
    [[ -s "${ROOT_DIR}/effects/hypercolor/${name}.html" ]] ||
      die "effects/hypercolor/${name}.html is missing or empty; run 'just effects-build' first"
  done
}

# The complete copy lands beside the target before the old directory moves, so
# a failed copy leaves the installed files as they were.
replace_dir() {
  local source="$1" target="$2"
  local previous="${target}.old" staged

  install -d "$(dirname "${target}")"

  # A run that stopped between the two moves below left the only installed copy here.
  if [[ ! -e "${target}" && ! -L "${target}" && -e "${previous}" ]]; then
    mv "${previous}" "${target}"
  fi

  staged="$(mktemp -d "${target}.new.XXXXXX")"
  chmod 755 "${staged}"
  if ! cp -R "${source}/." "${staged}/"; then
    rm -rf "${staged}"
    die "could not copy ${source}; ${target} is unchanged"
  fi

  rm -rf "${previous}"
  if [[ -e "${target}" || -L "${target}" ]]; then
    mv "${target}" "${previous}"
  fi
  mv "${staged}" "${target}"
  rm -rf "${previous}"
}

install_user_files() {
  local artifact_dir
  artifact_dir="$(resolve_artifact_dir)"

  require_file "${artifact_dir}/hypercolor-daemon"
  require_file "${artifact_dir}/hypercolor"
  require_file "${artifact_dir}/hypercolor-app"
  require_file "${ROOT_DIR}/crates/hypercolor-ui/dist/index.html"
  require_built_effects

  info "using build artifacts from ${artifact_dir}"

  install -d "${BIN_DIR}" "${DATA_DIR}" "${APP_DIR}" "${SYSTEMD_USER_DIR}"

  install -Dm755 \
    "${artifact_dir}/hypercolor-daemon" \
    "${BIN_DIR}/hypercolor-daemon"
  install -Dm755 \
    "${artifact_dir}/hypercolor" \
    "${BIN_DIR}/hypercolor"
  install -Dm755 \
    "${artifact_dir}/hypercolor-app" \
    "${BIN_DIR}/hypercolor-app"
  install -Dm755 \
    "${ROOT_DIR}/packaging/bin/hypercolor-tui" \
    "${BIN_DIR}/hypercolor-tui"
  install -Dm755 \
    "${ROOT_DIR}/packaging/bin/hypercolor-open" \
    "${BIN_DIR}/hypercolor-open"
  install -Dm644 \
    "${ROOT_DIR}/packaging/systemd/user/hypercolor.service" \
    "${SYSTEMD_USER_DIR}/hypercolor.service"

  replace_dir "${ROOT_DIR}/crates/hypercolor-ui/dist" "${UI_DIR}"

  # The daemon looks for bundled effects in share/hypercolor/effects/bundled
  # beside its own bin directory. Effects you installed yourself live elsewhere.
  replace_dir "${ROOT_DIR}/effects/hypercolor" "${EFFECTS_DIR}"

  render_desktop_entry "${APP_DIR}/hypercolor.desktop"
  install_icons
  install_completions
}

install_system_hooks() {
  require_cmd sudo
  require_cmd modprobe
  require_cmd udevadm

  info "installing udev rules"
  sudo install -Dm644 \
    "${ROOT_DIR}/udev/70-hypercolor.rules" \
    /etc/udev/rules.d/70-hypercolor.rules
  # Releases up to 0.11.0 installed these rules under a name that sorts too
  # late to grant uaccess. It goes only once its replacement is in place.
  sudo rm -f /etc/udev/rules.d/99-hypercolor.rules

  info "persisting i2c-dev kernel module"
  sudo install -Dm644 \
    "${ROOT_DIR}/packaging/modules-load/i2c-dev.conf" \
    /etc/modules-load.d/i2c-dev.conf

  info "loading i2c-dev now"
  if ! sudo modprobe i2c-dev; then
    warn "modprobe i2c-dev failed; SMBus RGB may stay unavailable until the module exists on this kernel"
  fi

  info "reloading udev rules"
  sudo udevadm control --reload-rules
  sudo udevadm trigger --action=add --subsystem-match=hidraw
  sudo udevadm trigger --action=add --subsystem-match=usb
  sudo udevadm trigger --action=add --subsystem-match=tty
  sudo udevadm trigger --action=add --subsystem-match=i2c-dev || true
}

configure_service() {
  if ! command -v systemctl >/dev/null 2>&1; then
    warn "systemctl not found; installed unit file but did not reload or enable it"
    return
  fi

  if ! systemctl --user daemon-reload >/dev/null 2>&1; then
    warn "systemd user manager unavailable; unit was installed to ${SYSTEMD_USER_DIR}"
    return
  fi

  if [[ "${ENABLE_SERVICE}" -eq 1 ]]; then
    info "enabling hypercolor user service"
    systemctl --user enable hypercolor.service >/dev/null
  fi

  if [[ "${START_SERVICE}" -eq 1 ]]; then
    info "starting hypercolor user service"
    systemctl --user restart hypercolor.service
  fi
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --profile)
      [[ $# -ge 2 ]] || die "--profile requires a value"
      PROFILE="$2"
      shift 2
      ;;
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    --skip-system-hooks)
      SKIP_SYSTEM_HOOKS=1
      shift
      ;;
    --no-enable-service)
      ENABLE_SERVICE=0
      START_SERVICE=0
      shift
      ;;
    --no-start-service)
      START_SERVICE=0
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      die "unknown option: $1"
      ;;
  esac
done

if [[ "${SKIP_BUILD}" -eq 0 ]]; then
  build_binaries
fi

install_user_files

if [[ "${SKIP_SYSTEM_HOOKS}" -eq 0 ]]; then
  install_system_hooks
else
  warn "skipping udev/modules-load installation"
fi

configure_service

info "installed user binaries into ${BIN_DIR}"
info "installed web UI into ${UI_DIR}"
info "installed bundled effects into ${EFFECTS_DIR}"
info "desktop launcher: ${APP_DIR}/hypercolor.desktop"
info "systemd user unit: ${SYSTEMD_USER_DIR}/hypercolor.service"

if [[ "${SKIP_SYSTEM_HOOKS}" -eq 0 ]]; then
  info "udev rules and i2c-dev persistence are installed"
else
  warn "udev rules and i2c-dev persistence were not installed"
fi
