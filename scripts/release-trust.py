#!/usr/bin/env python3
"""Authenticate native release files against a locally provisioned trust anchor."""

import argparse
import hashlib
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
HISTORICAL = ROOT / "packaging/release-digests.tsv"
RELEASES = "https://github.com/hyperb1iss/hypercolor/releases/download"
SIGNATURE_SIZE = 3309
# RFC 9881 SubjectPublicKeyInfo prefix for id-ml-dsa-65, 1952 public key bytes.
SPKI_PREFIX = bytes.fromhex("308207b2300b0609608648016503040312038207a100")


def public_key():
    if "HYPERCOLOR_RELEASE_PUBLIC_KEY" in os.environ:
        return Path(os.environ["HYPERCOLOR_RELEASE_PUBLIC_KEY"])
    system_key = Path("/etc/hypercolor/release-ml-dsa-65.pem")
    if system_key.exists():
        return system_key
    return ROOT / "packaging/keys/release-ml-dsa-65.pem"


def digest(path):
    hasher = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            hasher.update(chunk)
    return hasher.hexdigest()


def openssl(*args, **kwargs):
    return subprocess.run(["openssl", *args], check=True, **kwargs)


def check_key(key):
    if not key.is_file():
        raise ValueError(
            f"Install the independently authenticated ML-DSA-65 public key at {key}"
        )
    der = openssl(
        "pkey",
        "-pubin",
        "-in",
        key,
        "-pubout",
        "-outform",
        "DER",
        stdout=subprocess.PIPE,
    ).stdout
    if len(der) != len(SPKI_PREFIX) + 1952 or not der.startswith(SPKI_PREFIX):
        raise ValueError("Expected an ML-DSA-65 SubjectPublicKeyInfo public key")


def process(args):
    if not re.fullmatch(
        r"v[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z]+(?:[.-][0-9A-Za-z]+)*)?", args.tag
    ):
        raise ValueError("Expected a release tag such as v1.2.3")
    private = os.environ.pop("HYPERCOLOR_RELEASE_SIGNING_KEY", None)
    key = public_key()
    pins = {}
    baseline = args.operation == "verify-windows-baseline"
    if baseline and any(
        a.name != f"Hypercolor_{args.tag[1:]}_x64-setup.exe" for a in args.assets
    ):
        raise ValueError("Expected the Windows installer for the selected release")
    if baseline or (
        (args.historical or args.operation == "verify-latest")
        and not key.exists()
        and "HYPERCOLOR_RELEASE_PUBLIC_KEY" not in os.environ
    ):
        for row in HISTORICAL.read_text(encoding="ascii").splitlines():
            tag, name, sha = row.split()
            pins[tag, name] = sha
        if args.operation == "verify-latest":
            stable = {
                tag for tag, _ in pins if re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag)
            }
            bridge = max(stable, key=lambda tag: tuple(map(int, tag[1:].split("."))))
            if args.tag != bridge:
                raise ValueError(
                    f"The trusted unsigned bridge is {bridge}; the latest lookup returned {args.tag}. "
                    "Provision the release public key to install signed releases."
                )
    if not pins:
        check_key(key)

    with tempfile.TemporaryDirectory() as directory:
        statement = Path(directory) / "statement"
        downloaded = Path(directory) / "signature"
        for asset in args.assets:
            name = asset.name
            if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.+-]{0,200}", name):
                raise ValueError(f"Invalid release asset name: {name!r}")
            if asset.is_symlink() or not asset.is_file():
                raise ValueError(f"Expected a regular release file: {asset}")
            sha = digest(asset)
            if (args.tag, name) in pins:
                if sha != pins[args.tag, name]:
                    raise ValueError(f"Historical digest mismatch for {name}")
                print(sha)
                continue
            if pins:
                check_key(key)
            statement.write_bytes(
                f"hypercolor-release-v1\n{args.tag}\n{name}\n{sha}\n".encode("ascii")
            )
            sig = Path(f"{asset}.mldsa65")
            if args.operation == "sign":
                if not private:
                    raise ValueError("Missing HYPERCOLOR_RELEASE_SIGNING_KEY")
                # Keep the private key off disk and out of argv and child environments.
                openssl(
                    "pkeyutl",
                    "-sign",
                    "-rawin",
                    "-inkey",
                    "/dev/stdin",
                    "-in",
                    statement,
                    "-out",
                    sig,
                    input=private.encode("ascii"),
                )
            elif args.operation in (
                "verify-download",
                "verify-latest",
                "verify-windows-baseline",
            ):
                sig = downloaded
                subprocess.run(
                    [
                        "curl",
                        "-fsSL",
                        "--max-filesize",
                        str(SIGNATURE_SIZE),
                        "-o",
                        sig,
                        f"{RELEASES}/{args.tag}/{name}.mldsa65",
                        "--retry",
                        "5",
                        "--retry-all-errors",
                        "--retry-max-time",
                        "120",
                    ],
                    check=True,
                )
            if sig.stat().st_size != SIGNATURE_SIZE:
                raise ValueError(f"Incorrect ML-DSA-65 signature size for {name}")
            openssl(
                "pkeyutl",
                "-verify",
                "-rawin",
                "-pubin",
                "-inkey",
                key,
                "-in",
                statement,
                "-sigfile",
                sig,
                stdout=subprocess.DEVNULL,
            )
            print(sha)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--historical",
        action="store_true",
        help="allow an explicitly selected historical file with a frozen digest",
    )
    parser.add_argument(
        "operation",
        choices=(
            "sign",
            "verify",
            "verify-download",
            "verify-latest",
            "verify-windows-baseline",
        ),
    )
    parser.add_argument("tag")
    parser.add_argument("assets", nargs="+", type=Path)
    args = parser.parse_args()
    if args.historical and args.operation != "verify-download":
        parser.error("--historical is only available for verify-download")
    try:
        process(args)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"Release authentication failed: {error}")
