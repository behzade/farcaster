"""Relay lifecycle tests. Every path and system service belongs to the fixture."""

import argparse
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

os.environ.setdefault("FARCASTER_RELAY_PACKAGE", "/unused")
import manage as m


class ManagerTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name).resolve()
        for name in ("PACKAGE", "PROFILE", "STATE", "CONFIG", "UNITS", "LEGACY"):
            self.enterContext(patch.object(m, name, root / name.lower()))
        m.UNITS.mkdir()
        (m.PACKAGE / "share").mkdir(parents=True)
        for unit in m.DEPLOY_UNITS:
            (m.PACKAGE / "share" / unit).write_text("new unit")
        self.config = b'access = "everyone"\n[tls]\nhostname = "relay.example.org"\n'
        m.CONFIG.write_bytes(self.config)
        self.old = m.UNITS / m.SERVICE
        self.old.write_text("original service")
        self.cert = root / "existing certificate"
        self.cert.write_bytes(b"existing certificate")
        self.running = {m.SERVICE}
        self.calls = []
        self.enterContext(patch.object(m, "active", side_effect=lambda u: u in self.running))
        self.enterContext(patch.object(m, "run", side_effect=self.run_command))
        self.probe = self.enterContext(patch.object(m, "verify"))
        self.args = argparse.Namespace(host=None, email=None, device=None, public=False)

    def run_command(self, *args, **kwargs):
        self.calls.append(args)
        if args[0] == "nix-env":
            m.PROFILE.unlink(missing_ok=True)
            m.PROFILE.symlink_to(args[-1])
        elif args[0] == "systemctl" and args[1] in ("start", "restart"):
            self.running.add(args[2])
        elif args[0] == "systemctl" and args[1] == "stop":
            self.running.discard(args[2])
        elif args[-1] == "ids":
            return "a" * 64 + "\n" + "b" * 64 + "\n"

    def test_first_install_requires_an_explicit_access_policy(self):
        args = argparse.Namespace(host="relay.example.org", email="operator@example.org",
                                  bind="[::]:443", public=False, device=None)
        with self.assertRaisesRegex(ValueError, "Choose"):
            m.initial_config(args)
        args.public = True
        self.assertEqual(m.initial_config(args)["access"], "everyone")
        args.public, args.device = False, ["a" * 64, "b" * 64]
        self.assertEqual(m.initial_config(args)["access"], {"allowlist": args.device})

    def test_adopt_then_repeat_without_restart(self):
        m.install(self.args)
        self.assertEqual(self.config, m.CONFIG.read_bytes())
        self.assertEqual(self.cert.read_bytes(), b"existing certificate")
        self.assertTrue(m.enabled_link(m.TIMER).exists())
        self.assertFalse(m.status()["automatic"])
        self.calls.clear()
        m.install(self.args)
        self.assertEqual(self.calls, [])
        self.assertEqual(self.probe.call_count, 2)

    def test_broken_adoption_restores_service_and_enable_state(self):
        previous_link = m.enabled_link(m.SERVICE)
        previous_link.parent.mkdir()
        previous_link.symlink_to(self.old)
        self.probe.side_effect = ValueError("no forwarding")
        with self.assertRaisesRegex(ValueError, "no forwarding"):
            m.install(self.args)
        self.assertEqual(self.old.read_text(), "original service")
        self.assertEqual(previous_link.readlink(), self.old)
        self.assertFalse(m.PROFILE.exists())
        self.assertFalse(m.enabled_link(m.TIMER).is_symlink())
        self.assertEqual(self.running, {m.SERVICE})
        self.assertEqual(m.CONFIG.read_bytes(), self.config)
        self.assertEqual(self.cert.read_bytes(), b"existing certificate")

    def test_failed_upgrade_verifies_previous_generation(self):
        m.install(self.args)
        next_package = m.PACKAGE.with_name("new")
        next_package.mkdir()
        probes = []
        def check():
            probes.append(m.PROFILE.resolve())
            if probes[-1] == next_package:
                raise ValueError("no forwarding")
        self.probe.side_effect = check
        with self.assertRaisesRegex(ValueError, "no forwarding"):
            m.activate(next_package)
        self.assertEqual(probes, [next_package, m.PACKAGE])
        self.assertEqual(m.PROFILE.resolve(), m.PACKAGE)
        self.assertFalse((m.STATE / "rollback.json").exists())
        self.assertEqual(m.CONFIG.read_bytes(), self.config)

    def test_daily_check_reports_candidate_without_switching(self):
        m.install(self.args)
        candidate = {"tag": "v1.2.3", "package": "/nix/store/candidate", "revision": "a" * 40}
        with patch.object(m, "release", return_value=candidate):
            m.refresh(False)
        self.assertTrue(m.status()["upgrade"])
        self.assertEqual(m.PROFILE.resolve(), m.PACKAGE)
        m.json_write(m.STATE / "installed.json", dict(candidate, tag="v2.0.0"))
        with patch.object(m, "release", return_value=candidate), self.assertRaisesRegex(ValueError, "downgrade"):
            m.refresh(True)

    def test_unverified_manifest_never_becomes_an_update(self):
        data = [{"tag_name": "v1.0.0", "prerelease": False, "draft": False,
                 "assets": [{"name": "relay.json"}, {"name": "relay.sigstore.json"}]}]
        with patch.object(m, "download", side_effect=[json.dumps(data).encode(), b"{}", b"invalid"]), \
                patch.object(m, "run", side_effect=ValueError("signature rejected")) as verifier, \
                self.assertRaisesRegex(ValueError, "signature rejected"):
            m.refresh(True)
        self.assertIn("https://github.com/behzade/farcaster/.github/workflows/release.yml@refs/tags/v1.0.0", verifier.call_args.args)
        self.assertFalse((m.STATE / "available.json").exists())


if __name__ == "__main__":
    unittest.main()
