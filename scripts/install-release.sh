#!/usr/bin/env bash
# install-release.sh — Hypercolor prebuilt binary installer
#
# Usage:
#   bash scripts/install-release.sh
#   bash scripts/install-release.sh --version v0.1.0
#   bash scripts/install-release.sh --uninstall
#
# Environment:
#   HYPERCOLOR_INSTALL_PREFIX  Override the raw install prefix
#   HYPERCOLOR_INSTALL_DIR     Override the raw binary directory
#   NO_COLOR                Disable colored output
#
# Flags:
#   --version <tag>   Install a specific release (default: latest)
#   --no-service      Preserve raw-direct service state
#   --uninstall       Remove Hypercolor (prompts for confirmation)
#   --yes             Skip confirmation prompts (for CI)

set -euo pipefail

# ─── Constants ────────────────────────────────────────────────────────────────

GITHUB_REPO="hyperb1iss/hypercolor"
GITHUB_API="https://api.github.com"
GITHUB_DL="https://github.com/${GITHUB_REPO}/releases/download"
INSTALL_PREFIX="${HYPERCOLOR_INSTALL_PREFIX:-${HOME}/.local}"
INSTALL_DIR="${HYPERCOLOR_INSTALL_DIR:-${INSTALL_PREFIX}/bin}"
DATA_DIR="${INSTALL_PREFIX}/share/hypercolor"
BASH_COMPLETION_DIR="${INSTALL_PREFIX}/share/bash-completion/completions"
ZSH_COMPLETION_DIR="${INSTALL_PREFIX}/share/zsh/site-functions"
FISH_COMPLETION_DIR="${HOME}/.config/fish/completions"

SYSTEMD_DIR="${HOME}/.config/systemd/user"
DESKTOP_DIR="${INSTALL_PREFIX}/share/applications"
ICONS_DIR="${INSTALL_PREFIX}/share/icons"
LAUNCHD_DIR="${HOME}/Library/LaunchAgents"
LAUNCHD_LABEL="tech.hyperbliss.hypercolor"
LAUNCHD_PLIST="${LAUNCHD_DIR}/${LAUNCHD_LABEL}.plist"

UDEV_RULES_PATH="/etc/udev/rules.d/70-hypercolor.rules"
INPUT_UDEV_RULES_PATH="/etc/udev/rules.d/70-hypercolor-input.rules"
# Releases up to 0.11.0 shipped the lighting rules under this name, which
# sorts too late to grant uaccess.
OLD_UDEV_RULES_PATH="/etc/udev/rules.d/99-hypercolor.rules"

VERSION=""
EXPLICIT_VERSION=false
NO_SERVICE=false
UNINSTALL=false
SKIP_CONFIRM=false
RELEASE_ARCHIVE=""
RELEASE_CHECKSUM=""
RELEASE_VERIFIER=""

# ─── Colors ───────────────────────────────────────────────────────────────────

setup_colors() {
    if [[ -n "${NO_COLOR:-}" ]] || [[ ! -t 1 ]]; then
        BOLD="" DIM="" RESET=""
        MAGENTA="" CYAN="" GREEN="" RED="" YELLOW=""
    else
        BOLD="\033[1m" DIM="\033[2m" RESET="\033[0m"
        MAGENTA="\033[38;5;198m"   # SilkCircuit magenta accent
        CYAN="\033[38;5;87m"       # SilkCircuit cyan accent
        GREEN="\033[38;5;84m"
        RED="\033[38;5;196m"
        YELLOW="\033[38;5;220m"
    fi
}

# ─── Output helpers ───────────────────────────────────────────────────────────

info()    { printf "${CYAN}  ▸${RESET} %s\n" "$*"; }
success() { printf "${GREEN}  ✓${RESET} %s\n" "$*"; }
warn()    { printf "${YELLOW}  ⚠${RESET} %s\n" "$*" >&2; }
error()   { printf "${RED}  ✗${RESET} %s\n" "$*" >&2; }
fatal()   { error "$@"; exit 1; }

banner() {
    printf "\n"
    printf "${MAGENTA}${BOLD}"
    printf "  ╦ ╦┬ ┬┌─┐┌─┐┬─┐┌─┐┌─┐┬  ┌─┐┬─┐\n"
    printf "  ╠═╣└┬┘├─┘├┤ ├┬┘│  │ ││  │ │├┬┘\n"
    printf "  ╩ ╩ ┴ ┴  └─┘┴└─└─┘└─┘┴─┘└─┘┴└─\n"
    printf "${RESET}"
    printf "${DIM}  RGB Lighting Orchestration Engine${RESET}\n"
    printf "\n"
}

# ─── Argument parsing ─────────────────────────────────────────────────────────

parse_args() {
    while [[ $# -gt 0 ]]; do
        case "$1" in
            --version)
                [[ $# -lt 2 ]] && fatal "--version requires a tag argument"
                VERSION="$2"
                EXPLICIT_VERSION=true
                shift 2
                ;;
            --no-service)
                NO_SERVICE=true
                shift
                ;;
            --uninstall)
                UNINSTALL=true
                shift
                ;;
            --yes|-y)
                SKIP_CONFIRM=true
                shift
                ;;
            --help|-h)
                usage
                exit 0
                ;;
            *)
                fatal "Unknown option: $1 (try --help)"
                ;;
        esac
    done
}

usage() {
    cat <<'USAGE'
Usage: install-release.sh [OPTIONS]

Options:
  --version <tag>   Install a specific version (default: latest)
  --no-service      Preserve raw-direct service state
  --uninstall       Remove Hypercolor installation
  --yes, -y         Skip confirmation prompts
  --help, -h        Show this help message

Environment:
  HYPERCOLOR_INSTALL_PREFIX  Override the raw install prefix
  HYPERCOLOR_INSTALL_DIR     Override the raw binary directory
  NO_COLOR                   Disable colored output
USAGE
}

# ─── Platform detection ───────────────────────────────────────────────────────

detect_platform() {
    OS="$(uname -s)"
    ARCH="$(uname -m)"

    # Normalize architecture
    case "$ARCH" in
        x86_64)  ARCH="x86_64" ;;
        aarch64) ARCH="aarch64" ;;
        arm64)   ARCH="aarch64" ;;
        *)       fatal "Unsupported architecture: ${ARCH}" ;;
    esac

    # macOS releases ship for Apple silicon only. A shell running under
    # Rosetta reports x86_64 on Apple silicon, where the arm64 build runs
    # natively, so only a real Intel Mac is left without a release artifact.
    if [[ "$OS" == Darwin && "$ARCH" == x86_64 ]] \
        && [[ "$(PATH="${PATH}:/usr/sbin" sysctl -n hw.optional.arm64 2>/dev/null)" == 1 ]]; then
        ARCH="aarch64"
    fi

    # Build artifact suffix
    case "${OS}-${ARCH}" in
        Linux-x86_64)   ARTIFACT_SUFFIX="linux-amd64" ;;
        Linux-aarch64)  ARTIFACT_SUFFIX="linux-arm64" ;;
        Darwin-aarch64) ARTIFACT_SUFFIX="macos-arm64" ;;
        # Uninstall still needs the OS on an Intel Mac; install refuses it.
        Darwin-x86_64)  ARTIFACT_SUFFIX="" ;;
        *)              fatal "Unsupported platform: ${OS} ${ARCH}" ;;
    esac

    info "Detected platform: ${OS} ${ARCH}${ARTIFACT_SUFFIX:+ (${ARTIFACT_SUFFIX})}"
}

require_release_artifact() {
    [[ -n "$ARTIFACT_SUFFIX" ]] \
        || fatal "Intel Macs are not supported; Hypercolor for macOS requires Apple silicon."
}

validate_install_topology() {
    if [[ "$OS" == Linux ]]; then
        [[ "$INSTALL_PREFIX" == "${HOME}/.local" ]] \
            || fatal "Linux raw installs require HYPERCOLOR_INSTALL_PREFIX=${HOME}/.local"
        [[ "$INSTALL_DIR" == "${INSTALL_PREFIX}/bin" ]] \
            || fatal "Linux raw installs require HYPERCOLOR_INSTALL_DIR=${INSTALL_PREFIX}/bin"
    fi
}

# ─── Prerequisite checks ─────────────────────────────────────────────────────

check_dependencies() {
    local missing=()
    for cmd in curl python3; do
        command -v "$cmd" >/dev/null 2>&1 || missing+=("$cmd")
    done
    case "$OS" in
        Darwin)
            command -v tar >/dev/null 2>&1 || missing+=("tar")
            if ! command -v sha256sum >/dev/null 2>&1 && ! command -v shasum >/dev/null 2>&1; then
                missing+=("sha256sum or shasum")
            fi
            ;;
    esac
    if [[ ${#missing[@]} -gt 0 ]]; then
        fatal "Missing required tools: ${missing[*]}"
    fi
}

authenticate_file() {
    local helper
    helper="$(dirname -- "${BASH_SOURCE[0]}")/release-trust.py"
    [[ -f "$helper" ]] || fatal "Run the installer from an independently trusted Hypercolor checkout"
    if [[ "$EXPLICIT_VERSION" == true ]]; then
        python3 "$helper" --historical verify-download "$VERSION" "$1"
    else
        python3 "$helper" verify-latest "$VERSION" "$1"
    fi
}

# ─── GitHub API helpers ───────────────────────────────────────────────────────

fetch_latest_version() {
    if [[ -n "$VERSION" ]]; then
        info "Using specified version: ${VERSION}"
        return
    fi

    info "Fetching latest release..."
    local response
    response="$(curl -fsSL "${GITHUB_API}/repos/${GITHUB_REPO}/releases/latest" 2>&1)" \
        || fatal "Failed to fetch latest release from GitHub API. Check your internet connection."

    VERSION="$(printf '%s' "$response" | grep '"tag_name"' | sed -E 's/.*"tag_name": *"([^"]+)".*/\1/')"

    if [[ -z "$VERSION" ]]; then
        fatal "Could not determine latest version from GitHub API response"
    fi

    info "Latest version: ${VERSION}"
}

download_release_artifact() {
    local version_no_v="${VERSION#v}"
    local tarball="hypercolor-${version_no_v}-${ARTIFACT_SUFFIX}.tar.gz"
    local url="${GITHUB_DL}/${VERSION}/${tarball}"
    RELEASE_ARCHIVE="${TMPDIR_INSTALL}/${tarball}"
    RELEASE_CHECKSUM="${RELEASE_ARCHIVE}.sha256"

    info "Downloading ${tarball}..."
    if ! curl -fsSL --progress-bar -o "$RELEASE_ARCHIVE" "$url"; then
        fatal "Failed to download ${url}"
    fi

    [[ -s "$RELEASE_ARCHIVE" ]] || fatal "Downloaded file is empty: ${tarball}"
    local digest
    digest="$(authenticate_file "$RELEASE_ARCHIVE")" || fatal "Could not authenticate ${tarball}"
    printf '%s  %s\n' "$digest" "$tarball" > "$RELEASE_CHECKSUM"

    success "Downloaded release artifact"
}

download_release_verifier() {
    local url="https://raw.githubusercontent.com/${GITHUB_REPO}/${VERSION}/scripts/verify-release-artifact.sh"
    mkdir -p "${TMPDIR_INSTALL}/scripts"
    RELEASE_VERIFIER="${TMPDIR_INSTALL}/scripts/verify-release-artifact.sh"
    info "Downloading hardened release verifier..."
    if ! curl -fsSL -o "$RELEASE_VERIFIER" "$url"; then
        fatal "Failed to download release verifier from ${url}"
    fi
    authenticate_file "$RELEASE_VERIFIER" > /dev/null || fatal "Could not authenticate the release verifier"
}

install_release_candidate() {
    local candidate_args=(
        --install-candidate
        --archive "$RELEASE_ARCHIVE"
        --checksum "$RELEASE_CHECKSUM"
        --install-prefix "$INSTALL_PREFIX"
        --install-dir "$INSTALL_DIR"
    )
    if [[ "$NO_SERVICE" == true ]]; then
        candidate_args+=(--no-service)
    fi
    bash "$RELEASE_VERIFIER" "${candidate_args[@]}"
}

# ─── Temp directory with cleanup ──────────────────────────────────────────────

TMPDIR_INSTALL=""

setup_tmpdir() {
    TMPDIR_INSTALL="$(mktemp -d 2>/dev/null || mktemp -d -t hypercolor-install)"
    trap cleanup EXIT INT TERM
}

cleanup() {
    if [[ -n "$TMPDIR_INSTALL" ]] && [[ -d "$TMPDIR_INSTALL" ]]; then
        rm -rf "$TMPDIR_INSTALL"
    fi
}

# ─── Install logic ────────────────────────────────────────────────────────────

check_path() {
    case ":${PATH}:" in
        *":${INSTALL_DIR}:"*) ;;
        *)
            warn "${INSTALL_DIR} is not in your PATH"
            printf "\n"
            info "Add it to your shell profile:"
            printf "    ${DIM}export PATH=\"%s:\$PATH\"${RESET}\n" "$INSTALL_DIR"
            printf "\n"
            ;;
    esac
}

# The installer never writes to /etc, so rules the user copied there for an
# older release outlive the upgrade. Say how to replace them, unless this
# release is itself old enough to ship the previous name.
check_udev_rules() {
    [[ "$OS" == Linux && -f "$OLD_UDEV_RULES_PATH" ]] || return 0
    local cli release_rules
    cli="$(readlink -f "${INSTALL_DIR}/hypercolor")" || return 0
    release_rules="${cli%/bin/*}/lib/udev/rules.d/70-hypercolor.rules"
    [[ -f "$release_rules" ]] || return 0

    warn "${OLD_UDEV_RULES_PATH} is from an older release"
    printf "\n"
    info "Replace it with the rules from this release:"
    printf "    ${DIM}sudo install -Dm644 %s %s${RESET}\n" "$release_rules" "$UDEV_RULES_PATH"
    printf "    ${DIM}sudo rm -f %s${RESET}\n" "$OLD_UDEV_RULES_PATH"
    printf "    ${DIM}sudo udevadm control --reload-rules && sudo udevadm trigger${RESET}\n"
    printf "\n"
}

# ─── Main install flow ────────────────────────────────────────────────────────

do_install() {
    banner
    detect_platform
    require_release_artifact
    validate_install_topology
    check_dependencies
    setup_tmpdir
    fetch_latest_version
    [[ "$VERSION" =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z]+([.-][0-9A-Za-z]+)*)?$ ]] || fatal "Invalid release tag"
    download_release_artifact

    printf "\n"
    info "Installing Hypercolor ${VERSION} into ${INSTALL_PREFIX}"
    printf "\n"

    download_release_verifier
    install_release_candidate
    check_path
    check_udev_rules

    # ─── Success summary ──────────────────────────────────────────────────────

    printf "\n"
    printf "  ${GREEN}${BOLD}Hypercolor ${VERSION} installed successfully!${RESET}\n"
    printf "\n"
    printf "  ${DIM}CLI:${RESET}     ${INSTALL_DIR}/hypercolor\n"
    printf "  ${DIM}Daemon:${RESET}  ${INSTALL_DIR}/hypercolor-daemon\n"
    printf "  ${DIM}App:${RESET}     ${INSTALL_DIR}/hypercolor-app\n"
    printf "  ${DIM}Open UI:${RESET} ${INSTALL_DIR}/hypercolor-open\n"
    printf "  ${DIM}TUI:${RESET}     ${INSTALL_DIR}/hypercolor-tui\n"
    printf "  ${DIM}Web UI:${RESET}  ${CYAN}http://localhost:9420${RESET}\n"
    printf "\n"
    printf "  ${DIM}Quick start:${RESET}\n"
    printf "    hypercolor status     ${DIM}# Check daemon status${RESET}\n"
    printf "    hypercolor effects list ${DIM}# Browse available effects${RESET}\n"
    printf "    hypercolor devices list ${DIM}# List connected devices${RESET}\n"
    printf "\n"

    if [[ "$NO_SERVICE" == true ]]; then
        printf "  ${DIM}Service setup was left unchanged (--no-service).${RESET}\n"
        printf "\n"
    fi
}

# ─── Uninstall ────────────────────────────────────────────────────────────────

do_uninstall() {
    banner

    printf "  ${YELLOW}${BOLD}Uninstall Hypercolor${RESET}\n"
    printf "\n"
    printf "  This will remove:\n"
    printf "    - The Hypercolor service (systemd/launchd)\n"
    printf "    - Installed releases, update state and command links\n"
    printf "    - Desktop entry, icons and shell completions\n"
    printf "\n"
    printf "  ${DIM}Your Linux data (${DATA_DIR}) and configuration (~/.config/hypercolor) will be preserved.${RESET}\n"
    printf "\n"

    if [[ "$SKIP_CONFIRM" != true ]]; then
        printf "  Are you sure you want to uninstall? [y/N] "
        read -r answer
        case "$answer" in
            [yY]|[yY][eE][sS]) ;;
            *)
                info "Uninstall cancelled."
                exit 0
                ;;
        esac
        printf "\n"
    fi

    detect_platform

    case "$OS" in
        Linux)
            uninstall_raw_linux

            # udev rules, under the current name and the one older releases used
            if [[ -f "$UDEV_RULES_PATH" || -f "$OLD_UDEV_RULES_PATH" ]]; then
                printf "\n"
                info "udev rules found in ${UDEV_RULES_PATH%/*}"
                if [[ "$SKIP_CONFIRM" != true ]]; then
                    printf "  Remove udev rules? (requires sudo) [y/N] "
                    read -r answer
                    case "$answer" in
                        [yY]|[yY][eE][sS])
                            sudo rm -f "$UDEV_RULES_PATH" "$OLD_UDEV_RULES_PATH" "$INPUT_UDEV_RULES_PATH"
                            sudo udevadm control --reload-rules 2>/dev/null || true
                            success "Removed udev rules"
                            ;;
                        *)
                            info "Keeping udev rules"
                            ;;
                    esac
                else
                    sudo rm -f "$UDEV_RULES_PATH" "$OLD_UDEV_RULES_PATH" "$INPUT_UDEV_RULES_PATH"
                    sudo udevadm control --reload-rules 2>/dev/null || true
                    success "Removed udev rules"
                fi
            fi
            ;;
        Darwin)
            if [[ -f "$LAUNCHD_PLIST" ]]; then
                info "Booting out launchd agent..."
                launchctl bootout "gui/$(id -u)/${LAUNCHD_LABEL}" 2>/dev/null || true
                rm -f "$LAUNCHD_PLIST"
                success "Removed launchd agent"
            fi
            info "Removing binaries..."
            rm -f "${INSTALL_DIR}/hypercolor"
            rm -f "${INSTALL_DIR}/hypercolor-daemon"
            rm -f "${INSTALL_DIR}/hypercolor-app"
            rm -f "${INSTALL_DIR}/hypercolor-tui"
            rm -f "${INSTALL_DIR}/hypercolor-open"
            success "Removed binaries from ${INSTALL_DIR}"
            # macOS keeps daemon data under ~/Library, so this directory only
            # ever held bundled assets from script installs.
            rm -f "${BASH_COMPLETION_DIR}/hypercolor"
            rm -f "${ZSH_COMPLETION_DIR}/_hypercolor"
            rm -rf "${DATA_DIR}"
            rm -f "${DESKTOP_DIR}/hypercolor.desktop"
            rm -f "${ICONS_DIR}/hicolor/48x48/apps/hypercolor.png"
            rm -f "${ICONS_DIR}/hicolor/128x128/apps/hypercolor.png"
            rm -f "${ICONS_DIR}/hicolor/256x256/apps/hypercolor.png"
            ;;
    esac

    # Completions from releases that predate the current names.
    rm -f "${BASH_COMPLETION_DIR}/hyper"
    rm -f "${ZSH_COMPLETION_DIR}/_hyper"
    rm -f "${FISH_COMPLETION_DIR}/hypercolor.fish"
    rm -f "${FISH_COMPLETION_DIR}/hyper.fish"
    rm -f "${ICONS_DIR}/hicolor/scalable/apps/hypercolor.svg"

    printf "\n"
    success "Hypercolor has been uninstalled."
    printf "\n"
    if [[ "$OS" == Linux ]]; then
        warn "Data preserved at ${DATA_DIR} and configuration at ~/.config/hypercolor"
        info "To remove them: rm -rf ${DATA_DIR} ~/.config/hypercolor"
    else
        warn "Configuration preserved at ~/.config/hypercolor"
        info "To remove it: rm -rf ~/.config/hypercolor"
    fi
    printf "\n"
}

# ─── Raw Linux uninstall ──────────────────────────────────────────────────────

RAW_INSTALL_ROOT="${INSTALL_PREFIX}/lib/hypercolor"
RAW_INSTALL_LOCATOR="${RAW_INSTALL_ROOT}/install-journal.json"

# Whether the locator names a managed install (schema 2) rather than the
# historical journal.
managed_locator_present() {
    [[ -f "$RAW_INSTALL_LOCATOR" ]] && grep -q '"schema_version":2' "$RAW_INSTALL_LOCATOR"
}

# Print the release root a managed install recorded, if any. Recorded roots are
# validated as plain [A-Za-z0-9/._-] paths, so no JSON unescaping is needed.
recorded_release_root() {
    [[ -f "$RAW_INSTALL_LOCATOR" ]] || return 0
    sed -n 's/.*"release_root":"\([^"]*\)".*/\1/p' "$RAW_INSTALL_LOCATOR"
}

RAW_INSTALL_INTENT="${RAW_INSTALL_ROOT}/managed-adoption.json"

# Print the release root an interrupted upgrade recorded, if any.
intended_release_root() {
    [[ -f "$RAW_INSTALL_INTENT" ]] || return 0
    sed -n 's/.*"release_root":"\([^"]*\)".*/\1/p' "$RAW_INSTALL_INTENT"
}

# Find an installed CLI that implements the recorded-roots uninstall protocol.
# An upgrade interrupted before it switched staged its CLI in the recorded
# release root, so its units are searched too.
uninstall_capable_cli() {
    local release_root intended candidate
    release_root="$(recorded_release_root)"
    intended="$(intended_release_root)"
    for candidate in \
        "${INSTALL_DIR}/hypercolor" \
        "${release_root:+${release_root}/active/bin/hypercolor}" \
        "${RAW_INSTALL_ROOT}/active/bin/hypercolor" \
        ${intended:+"${intended}"/units/*/bin/hypercolor}; do
        [[ -n "$candidate" && -x "$candidate" ]] || continue
        if "$candidate" __uninstall-release --help >/dev/null 2>&1; then
            printf "%s" "$candidate"
            return 0
        fi
    done
}

# Remove a raw Linux install through the authority it recorded. The CLI stops
# the service, removes only the entries it generated, and deletes the release,
# update-state and locator roots while preserving data and configuration.
uninstall_raw_linux() {
    local cli
    cli="$(uninstall_capable_cli)"
    if [[ -n "$cli" ]]; then
        info "Removing the recorded installation with ${cli}..."
        "$cli" __uninstall-release \
            --install-prefix "$INSTALL_PREFIX" \
            --install-dir "$INSTALL_DIR"
        success "Removed the recorded installation"
        return 0
    fi
    if managed_locator_present || [[ -f "$RAW_INSTALL_INTENT" ]]; then
        fatal "A managed install or an interrupted upgrade is recorded in ${RAW_INSTALL_ROOT}, but no installed CLI can remove it. Run the installer again, then run --uninstall."
    fi

    # Installs from before the recorded-roots protocol: remove the historical
    # store and the entries the old installer created.
    if command -v systemctl >/dev/null 2>&1; then
        info "Stopping and disabling systemd service..."
        systemctl --user stop hypercolor.service 2>/dev/null || true
        systemctl --user disable hypercolor.service 2>/dev/null || true
        rm -f "${SYSTEMD_DIR}/hypercolor.service"
        systemctl --user daemon-reload 2>/dev/null || true
        success "Removed systemd service"
    fi
    rm -f "${INSTALL_DIR}/hypercolor"
    rm -f "${INSTALL_DIR}/hypercolor-daemon"
    rm -f "${INSTALL_DIR}/hypercolor-app"
    rm -f "${INSTALL_DIR}/hypercolor-tui"
    rm -f "${INSTALL_DIR}/hypercolor-open"
    rm -f "${DESKTOP_DIR}/hypercolor.desktop"
    rm -f "${BASH_COMPLETION_DIR}/hypercolor"
    rm -f "${ZSH_COMPLETION_DIR}/_hypercolor"
    rm -f "${INSTALL_PREFIX}/share/fish/vendor_completions.d/hypercolor.fish"
    rm -f "${ICONS_DIR}/hicolor/48x48/apps/hypercolor.png"
    rm -f "${ICONS_DIR}/hicolor/128x128/apps/hypercolor.png"
    rm -f "${ICONS_DIR}/hicolor/256x256/apps/hypercolor.png"
    if [[ -d "$RAW_INSTALL_ROOT" ]]; then
        chmod -R u+w "$RAW_INSTALL_ROOT"
        rm -rf "$RAW_INSTALL_ROOT"
    fi
    success "Removed the historical installation"
}

# ─── Entry point ──────────────────────────────────────────────────────────────

main() {
    setup_colors
    parse_args "$@"

    if [[ "$UNINSTALL" == true ]]; then
        do_uninstall
    else
        do_install
    fi
}

main "$@"
