#!/usr/bin/env python3
"""Exercise the relay installer with a temporary filesystem and fake VPS commands."""

import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest


SCRIPTS = Path(__file__).resolve().parent
OWNER, PEER, OTHER = (digit * 64 for digit in "abc")
HOST, EMAIL = "relay.example.com", "owner@example.com"

MOCK_COMMANDS = r"""
uname() { if [[ $1 == -s ]]; then echo Linux; else echo x86_64; fi; }
flock() { :; }
ss() { :; }
sleep() { :; }
ip() {
    case $2 in
        -4) printf '%s' "${IPV4_ADDRESSES:-}" ;;
        -6) printf '%s' "${IPV6_ADDRESSES:-}" ;;
        *) return 1 ;;
    esac
}
sha256sum() {
    if [[ $* == '--check --status' ]]; then
        cat >/dev/null
    else
        python3 -c 'import hashlib, sys; print(hashlib.sha256(sys.stdin.buffer.read()).hexdigest())'
    fi
}
systemctl() {
    printf 'systemctl %s\n' "$*" >>"$MOCK_LOG"
    case $1 in
        is-active|is-enabled) return 1 ;;
        enable) if [[ $2 != --quiet ]]; then echo 'Created symlink'; fi ;;
    esac
}
curl() {
    [[ $* == *' --resolve '* ]] || return 1
    printf 'curl %s\n' "$*" >>"$MOCK_LOG"
    printf '%s' "${PING_STATUS:-200}"
}
"""


class InstallerTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.config = self.root / "etc/farcaster-relay/relay.toml"
        self.unit = self.root / "etc/systemd/system/farcaster-relay.service"
        self.log = self.root / "calls"
        self.log.touch()
        (self.root / "run/systemd/system").mkdir(parents=True)
        self.unit.parent.mkdir(parents=True)
        lib = self.root / "usr/local/lib/farcaster-relay"
        lib.mkdir(parents=True)
        self.managed_installer = lib / "install-relay.sh"

        source = (SCRIPTS / "install-relay.sh").read_text()
        version = re.search(r"^version=(.+)$", source, re.MULTILINE)[1]
        binary = lib / f"iroh-relay-{version}"
        binary.touch(mode=0o755)
        for path in (
            "/run/systemd/system", "/run/farcaster-relay.lock", "/etc/farcaster-relay",
            "/etc/systemd/system", "/usr/local/lib/farcaster-relay", "/proc/sys/net/ipv6",
        ):
            source = source.replace(path, f"{self.root}{path}")
        source = source.replace("$EUID -eq 0", "$EUID -eq $EUID")
        self.installer = self.root / "installer.sh"
        self.installer.write_text(source.replace("set -euo pipefail\n", MOCK_COMMANDS + "set -euo pipefail\n", 1))
        self.ipv6_settings()

    def ipv6_settings(self, bindv6only="0", disabled="0", lo_disabled="0"):
        sysctl = self.root / "proc/sys/net/ipv6"
        for name, value in (
            ("bindv6only", bindv6only),
            ("conf/all/disable_ipv6", disabled),
            ("conf/lo/disable_ipv6", lo_disabled),
        ):
            path = sysctl / name
            path.parent.mkdir(parents=True, exist_ok=True)
            if value is None:
                path.unlink(missing_ok=True)
            else:
                path.write_text(value + "\n")

    def run_installer(self, *args, error=None, **settings):
        self.log.write_text("")
        result = subprocess.run(
            ["bash", self.installer, *args], capture_output=True, text=True, timeout=10,
            env={**os.environ, "MOCK_LOG": str(self.log), "TMPDIR": str(self.root), **settings},
        )
        if error is None:
            self.assertEqual(result.returncode, 0, result.stderr)
        else:
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(error, result.stderr)
            self.assertEqual(result.stdout, "")
        return result.stdout

    def allowlist(self):
        return re.findall(r'^  "([0-9a-f]{64})",$', self.config.read_text(), re.MULTILINE)

    def test_shell_syntax(self):
        for script in ("install-relay.sh", "enable-relay-management.sh"):
            subprocess.run(["bash", "-n", SCRIPTS / script], check=True)

    def test_install_canonicalizes_hostname_and_keeps_owner_first(self):
        out = self.run_installer(HOST.upper(), EMAIL, OWNER, PEER, OWNER, OTHER, PEER)
        self.assertEqual(out, f"https://{HOST}/\n")
        self.assertIn(f'hostname = "{HOST}"', self.config.read_text())
        self.assertEqual(self.allowlist(), [OWNER, PEER, OTHER])
        self.assertIn("systemctl enable --quiet", self.log.read_text())
        self.run_installer("Invalid.-hostname", EMAIL, OWNER, error="fully qualified DNS name")

    def test_bind_and_verification_agree(self):
        for bindv6only, disabled, lo_disabled, ipv4, ipv6, v6 in (
            (None, "0", "0", "", "", False),
            ("0", "1", "0", "", "", False),
            ("0", "0", "1", "", "", False),
            ("0", "0", "0", "", "", True),
            ("1", "0", "0", "", "", False),
            ("1", "0", "0", "192.0.2.1/24", "2001:db8::1/64", False),
            ("1", "0", "0", "", "2001:db8::1/64", True),
        ):
            with self.subTest(bindv6only=bindv6only, disabled=disabled, lo_disabled=lo_disabled, ipv4=ipv4, ipv6=ipv6):
                self.ipv6_settings(bindv6only, disabled, lo_disabled)
                self.run_installer(HOST, EMAIL, OWNER, IPV4_ADDRESSES=ipv4, IPV6_ADDRESSES=ipv6)
                bind, loopback = ("[::]", "[::1]") if v6 else ("0.0.0.0", "127.0.0.1")
                self.assertIn(f'https_bind_addr = "{bind}:443"', self.config.read_text())
                self.assertIn(f"--resolve {HOST}:443:{loopback} ", self.log.read_text())

    def test_revoke_rejects_bad_arguments_owner_and_tampered_config(self):
        self.run_installer(HOST, EMAIL, OWNER, PEER)
        for args in ((), (PEER.upper(),), (PEER, OTHER)):
            self.run_installer("--revoke", *args, error="one peer device ID")
        self.run_installer("--revoke", OWNER, error="owner cannot be revoked")
        config = self.config.read_text()
        for tampered in (config + "# manual edit\n", config.replace("[::]:443", "127.0.0.1:443")):
            self.config.write_text(tampered)
            self.run_installer("--revoke", PEER, error="changes outside the installer")
            self.assertEqual(self.config.read_text(), tampered)
            self.assertEqual(self.log.read_text(), "")

    def test_revoke_preserves_bind_and_does_not_enable_service(self):
        self.ipv6_settings(disabled="1")
        self.run_installer(HOST, EMAIL, OWNER, PEER, OTHER)
        self.ipv6_settings()
        for _ in range(2):
            out = self.run_installer("--revoke", PEER)
            self.assertEqual(out, f"FARCASTER-REVOKED-v1 https://{HOST}/ {PEER}\n")
            self.assertEqual(self.allowlist(), [OWNER, OTHER])
            self.assertIn('https_bind_addr = "0.0.0.0:443"', self.config.read_text())
            self.assertIn(f"--resolve {HOST}:443:127.0.0.1 ", self.log.read_text())
            self.assertNotIn("systemctl enable", self.log.read_text())

    def test_revoke_accepts_legacy_config(self):
        self.run_installer(HOST, EMAIL, OWNER, PEER)
        legacy = self.config.read_text().replace(HOST, HOST.upper())
        self.config.write_text(legacy.replace(f'  "{PEER}",', f'  "{PEER}",\n  "{PEER}",'))
        out = self.run_installer("--revoke", PEER)
        self.assertEqual(out, f"FARCASTER-REVOKED-v1 https://{HOST}/ {PEER}\n")
        self.assertEqual(self.allowlist(), [OWNER])
        self.assertIn(f"--resolve {HOST}:443:[::1] ", self.log.read_text())

    def test_upgrade_refreshes_management_installer_and_rolls_back_on_failure(self):
        self.run_installer(HOST, EMAIL, OWNER)
        self.assertFalse(self.managed_installer.exists())
        previous_installer = "old installer\n"
        self.managed_installer.write_text(previous_installer)
        previous_config, previous_unit = self.config.read_bytes(), self.unit.read_bytes()
        self.run_installer(HOST, EMAIL, OWNER, PEER, error="HTTPS verification failed", PING_STATUS="503")
        self.assertEqual(self.managed_installer.read_text(), previous_installer)
        self.assertEqual(self.config.read_bytes(), previous_config)
        self.assertEqual(self.unit.read_bytes(), previous_unit)
        self.run_installer(HOST, EMAIL, OWNER, PEER)
        self.assertEqual(self.managed_installer.read_bytes(), self.installer.read_bytes())
        self.assertTrue(os.access(self.managed_installer, os.X_OK))


if __name__ == "__main__":
    unittest.main()
