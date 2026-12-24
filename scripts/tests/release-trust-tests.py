"""Exercise release signatures and the shell-to-downloaded-verifier boundary."""

import hashlib
import os
import shutil
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/release-trust.py"
TAG = "v1.2.3"


class ReleaseTrust(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.key = self.root / "public.pem"
        self.private = self.generate("ML-DSA-65", self.key)
        self.env = {
            **os.environ,
            "HYPERCOLOR_RELEASE_PUBLIC_KEY": str(self.key),
            "HYPERCOLOR_RELEASE_SIGNING_KEY": self.private,
        }
        self.file = self.root / "Hypercolor_1.2.3_x64-setup.exe"
        self.file.write_bytes(b"installer")
        self.run_tool("sign", TAG, self.file)

    @staticmethod
    def generate(algorithm, public):
        private = subprocess.check_output(
            ["openssl", "genpkey", "-algorithm", algorithm]
        )
        subprocess.run(
            ["openssl", "pkey", "-pubout", "-out", public], input=private, check=True
        )
        return private.decode("ascii")

    def run_tool(self, *args, success=True):
        result = subprocess.run(
            [SCRIPT, *args], env=self.env, check=False, capture_output=True
        )
        self.assertEqual(result.returncode == 0, success, result.stderr.decode())
        return result.stdout

    def test_detached_signature_binds_all_fields(self):
        self.assertEqual(
            self.run_tool("verify", TAG, self.file).decode().strip(),
            hashlib.sha256(self.file.read_bytes()).hexdigest(),
        )
        self.run_tool("verify", "v1.2.4", self.file, success=False)
        renamed = self.root / "other.exe"
        shutil.copyfile(self.file, renamed)
        shutil.copyfile(f"{self.file}.mldsa65", f"{renamed}.mldsa65")
        self.run_tool("verify", TAG, renamed, success=False)
        self.file.write_bytes(b"replaced")
        self.run_tool("verify", TAG, self.file, success=False)

    def test_untrusted_key_wrong_algorithm_and_stripping(self):
        signature = Path(f"{self.file}.mldsa65")
        self.generate("ML-DSA-65", self.key)
        self.run_tool("verify", TAG, self.file, success=False)
        self.generate("ED25519", self.key)
        self.run_tool("verify", TAG, self.file, success=False)
        self.key.unlink()
        self.run_tool("verify", TAG, self.file, success=False)
        self.env["HYPERCOLOR_RELEASE_SIGNING_KEY"] = self.generate(
            "ML-DSA-65", self.key
        )
        signature.unlink()
        self.run_tool("verify", TAG, self.file, success=False)
        signature.write_bytes(b"x" * 3310)
        self.run_tool("verify", TAG, self.file, success=False)

    def test_installer_only_executes_the_authenticated_verifier(self):
        release = self.root / "release"
        release.mkdir()
        bindir = self.root / "bin"
        bindir.mkdir()
        home = self.root / "home"
        home.mkdir()
        verifier = release / "verify-release-artifact.sh"
        verifier.write_text('printf ok > "$WITNESS"\n')
        archive = release / "hypercolor-1.2.3-linux-amd64.tar.gz"
        archive.write_text("fixture archive")
        self.run_tool("sign", TAG, archive, verifier)
        fixture_curl = bindir / "curl"
        fixture_curl.write_text(
            "#!/usr/bin/env bash\nset -eu\n"
            'while (($#)); do case "$1" in -o) dest=$2; shift 2;; '
            "--max-filesize) shift 2;; https://*) url=$1; shift;; *) shift;; esac; done\n"
            'if [[ "$url" == */latest ]]; then echo \'{"tag_name":"v1.2.3"}\'; exit 0; fi\n'
            'cp "$RELEASE/${url##*/}" "$dest"\n'
        )
        fixture_curl.chmod(0o755)
        uname = bindir / "uname"
        uname.write_text(
            '#!/bin/sh\ncase "$1" in -s) echo Linux;; -m) echo x86_64;; esac\n'
        )
        uname.chmod(0o755)
        witness = self.root / "executed"
        env = {
            **self.env,
            "HOME": str(home),
            "WITNESS": str(witness),
            "RELEASE": str(release),
            "PATH": f"{bindir}:{os.environ['PATH']}",
        }

        def install(ok, *, latest=False):
            witness.unlink(missing_ok=True)
            run = subprocess.run(
                [
                    "bash",
                    ROOT / "scripts/install-release.sh",
                    *([] if latest else ["--version", TAG]),
                    "--yes",
                    "--no-service",
                ],
                env=env,
                check=False,
                capture_output=True,
            )
            self.assertEqual(run.returncode == 0, ok, run.stderr.decode())
            self.assertEqual(witness.exists(), ok)

        install(True)
        install(True, latest=True)
        original = verifier.read_bytes()
        verifier.write_bytes(original + b"# changed\n")
        install(False)
        verifier.write_bytes(original)
        signature = Path(f"{verifier}.mldsa65")
        signature.unlink()
        install(False)
        install(False, latest=True)
        self.run_tool("sign", TAG, verifier)
        archive.write_text("changed")
        install(False)

    def test_signing_selftest_uses_only_the_public_key_at_the_tip_of_main(self):
        workflow = (ROOT / ".github/workflows/release-signing-selftest.yml").read_text()

        def step(name, **env):
            body = workflow.split(f"      - name: {name}\n")[1].split("\n      - ")[0]
            shell = textwrap.dedent(body.split("        run: |\n")[1])
            return subprocess.run(
                ["bash", "-c", shell],
                cwd=ROOT,
                env={
                    "PATH": f"{self.root}:{os.environ['PATH']}",
                    "RUNNER_TEMP": str(self.root),
                    **env,
                },
                capture_output=True,
                check=False,
            )

        sha = "a" * 40
        gh = self.root / "gh"
        gh.write_text(
            "#!/bin/sh\n"
            'case "$*" in\n'
            "  'api repos/owner/repo/git/ref/heads/main --jq .object.sha') echo " + sha + " ;;\n"
            "  *'repos/owner/repo/contents/packaging/keys/release-ml-dsa-65.pem?ref=" + sha + "') "
            'cat "$RUNNER_TEMP/public.pem.fixture" ;;\n'
            "  *) exit 99 ;;\n"
            "esac\n"
        )
        gh.chmod(0o755)
        public = self.root / "public.pem"
        self.key.rename(self.root / "public.pem.fixture")
        read = "Read the public key from the release source"
        ref = "refs/tags/verify-release"
        for source, tag, ok in [
            ("b" * 40, ref, False),
            ("main", ref, False),
            (sha, "refs/heads/verify-release", False),
            (sha, ref, True),
        ]:
            result = step(read, SOURCE=source, GITHUB_REF=tag, GITHUB_REPOSITORY="owner/repo")
            self.assertEqual(result.returncode == 0, ok, result.stderr)
            self.assertEqual(public.exists(), ok)

        for private, ok in [
            ("", False),
            ("malformed", False),
            (self.generate("ML-DSA-65", self.root / "other.pem"), False),
            (self.private, True),
        ]:
            result = step(
                "Sign and verify a disposable probe",
                HYPERCOLOR_RELEASE_PUBLIC_KEY=str(public),
                HYPERCOLOR_RELEASE_SIGNING_KEY=private,
            )
            self.assertEqual(result.returncode == 0, ok, result.stderr)
            self.assertNotIn(b"BEGIN PRIVATE KEY", result.stdout + result.stderr)

    def test_prerelease_signing_stages_only_authenticated_distributables(self):
        tag = "v1.2.3-rc.1"
        checkout = self.root / "checkout"
        scripts = checkout / "scripts"
        files = checkout / "release-artifacts"
        windows = files / "target/release/bundle/nsis"
        scripts.mkdir(parents=True)
        windows.mkdir(parents=True)
        shutil.copy(SCRIPT, scripts)
        (scripts / "verify-release-artifact.sh").write_text("verifier")
        (windows / "Hypercolor_1.2.3-rc.1_x64-setup.exe").write_bytes(b"NSIS")
        for arch in ("amd64", "arm64"):
            (files / f"hypercolor_1.2.3~rc.1_{arch}.deb").write_bytes(b"deb")
            archive = files / f"hypercolor-1.2.3-rc.1-linux-{arch}.tar.gz"
            archive.write_bytes(b"archive")
            Path(f"{archive}.sha256").write_text(hashlib.sha256(b"archive").hexdigest())
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        step = workflow.split("      - name: Sign release files\n")[1].split(
            "      - name:"
        )[0]
        shell = textwrap.dedent(step.split("        run: |\n")[1])
        env = {**self.env, "GITHUB_REF_NAME": tag, "RUNNER_TEMP": str(self.root)}
        result = subprocess.run(
            ["bash", "-c", shell],
            cwd=checkout,
            env=env,
            check=False,
            capture_output=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        staged = (self.root / "native-release-files").read_text().splitlines()
        signatures = [checkout / f for f in staged if f.endswith(".mldsa65")]
        self.assertEqual(len(signatures), 6)
        for sig in signatures:
            self.run_tool("verify", tag, sig.with_suffix(""))
        self.assertIn("release-artifacts/hypercolor_1.2.3.rc.1_amd64.deb", staged)

    def test_historical_tag_pin_has_no_signature_downgrade(self):
        # Model a frozen pre-signature release in a trusted checkout.
        checkout = self.root / "checkout"
        (checkout / "scripts").mkdir(parents=True)
        (checkout / "packaging").mkdir()
        helper = checkout / "scripts/release-trust.py"
        shutil.copy(SCRIPT, helper)
        frozen = hashlib.sha256(self.file.read_bytes()).hexdigest()
        (checkout / "packaging/release-digests.tsv").write_text(
            f"{TAG}\t{self.file.name}\t{frozen}\n"
        )
        env = dict(self.env)
        del env["HYPERCOLOR_RELEASE_PUBLIC_KEY"]
        command = [helper, "--historical", "verify-download", TAG, self.file]
        self.assertEqual(
            subprocess.run(
                command, env=env, check=False, capture_output=True
            ).returncode,
            0,
        )
        env["HYPERCOLOR_RELEASE_PUBLIC_KEY"] = str(self.root / "missing-key")
        self.assertNotEqual(
            subprocess.run(
                command, env=env, check=False, capture_output=True
            ).returncode,
            0,
        )
        del env["HYPERCOLOR_RELEASE_PUBLIC_KEY"]
        baseline = [helper, "verify-windows-baseline", TAG, self.file]
        self.assertEqual(
            subprocess.run(
                baseline, env=self.env, check=False, capture_output=True
            ).returncode,
            0,
        )
        self.file.write_bytes(b"tampered")
        self.assertNotEqual(
            subprocess.run(
                command, env=env, check=False, capture_output=True
            ).returncode,
            0,
        )
        self.assertNotEqual(
            subprocess.run(
                baseline, env=self.env, check=False, capture_output=True
            ).returncode,
            0,
        )

    def test_keyless_default_accepts_only_the_newest_frozen_stable(self):
        checkout = self.root / "checkout"
        scripts = checkout / "scripts"
        pins = checkout / "packaging"
        scripts.mkdir(parents=True)
        pins.mkdir()
        helper = scripts / "release-trust.py"
        shutil.copy(SCRIPT, helper)
        env = dict(self.env)
        del env["HYPERCOLOR_RELEASE_PUBLIC_KEY"]
        asset = self.root / "verify-release-artifact.sh"
        asset.write_bytes(b"bridge")
        sha = hashlib.sha256(asset.read_bytes()).hexdigest()
        tags = ("v0.9.0", "v0.10.0", "v0.11.0-rc.1")
        (pins / "release-digests.tsv").write_text(
            "".join(f"{tag}\t{asset.name}\t{sha}\n" for tag in tags)
        )
        for tag, allowed in [
            ("v0.10.0", True),
            ("v0.9.0", False),
            ("v0.11.0-rc.1", False),
            ("v0.11.0", False),
        ]:
            run = subprocess.run(
                [helper, "verify-latest", tag, asset],
                env=env,
                capture_output=True,
                check=False,
            )
            self.assertEqual(run.returncode == 0, allowed, run.stderr)
        asset.write_bytes(b"changed")
        run = subprocess.run(
            [helper, "verify-latest", "v0.10.0", asset],
            env=env,
            capture_output=True,
            check=False,
        )
        self.assertNotEqual(run.returncode, 0)

    def test_future_windows_baseline_requires_authentic_signature(self):
        bindir = self.root / "bin"
        bindir.mkdir()
        curl = bindir / "curl"
        curl.write_text(
            '#!/bin/sh\n[ "$6" ] || exit 1\n'
            'case "$*" in *" --retry 5 --retry-all-errors "*) ;; *) exit 22 ;; esac\n'
            'cp "$FIXTURE_SIGNATURE" "$5"\n'
        )
        curl.chmod(0o755)
        signature = Path(f"{self.file}.mldsa65")
        self.env.update(
            PATH=f"{bindir}:{os.environ['PATH']}", FIXTURE_SIGNATURE=str(signature)
        )
        self.run_tool("verify-windows-baseline", TAG, self.file)
        signature.unlink()
        self.run_tool("verify-windows-baseline", TAG, self.file, success=False)
        self.run_tool("verify-windows-baseline", "v1.2.4", self.file, success=False)


if __name__ == "__main__":
    unittest.main()
