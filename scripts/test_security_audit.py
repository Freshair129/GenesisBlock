"""Verify the read-only audit gate preserves cargo-audit failures."""

import json
import re
import unittest
from unittest.mock import patch

import run_security_audit


class SecurityAuditTests(unittest.TestCase):
    def test_warning_only_success(self):
        with patch.object(run_security_audit.subprocess, "call", return_value=0):
            self.assertEqual(run_security_audit.main(), 0)

    def test_vulnerability_failure_is_preserved(self):
        with patch.object(run_security_audit.subprocess, "call", return_value=1):
            self.assertEqual(run_security_audit.main(), 1)

    def test_tool_failure_is_preserved(self):
        with patch.object(run_security_audit.subprocess, "call", return_value=2):
            self.assertEqual(run_security_audit.main(), 2)

    def test_only_registered_exceptions_are_passed(self):
        with patch.object(run_security_audit.subprocess, "call", return_value=0) as call:
            run_security_audit.main()
        command = call.call_args.args[0]
        self.assertEqual(command[:4], ["cargo", "audit", "--file", "Cargo.lock"])
        self.assertEqual(command[4:], [
            "--ignore", "RUSTSEC-2025-0141",
        ])

    def test_crossbeam_vulnerability_is_not_registered_as_an_ignore(self):
        policy_file = run_security_audit.ROOT / ".github" / "security-advisory-exceptions.json"
        registry = json.loads(policy_file.read_text(encoding="utf-8"))
        self.assertNotIn("RUSTSEC-2026-0204", registry)

    def test_every_committed_lockfile_uses_patched_crossbeam_epoch(self):
        pattern = re.compile(
            r'^\[\[package\]\]\r?\nname = "crossbeam-epoch"\r?\nversion = "([^"]+)"',
            re.MULTILINE,
        )
        # This release line audits only the root lockfile; check all three.
        for lockfile in (
            "Cargo.lock",
            "studio/src-tauri/Cargo.lock",
            "genesisblock-mobile/src-tauri/Cargo.lock",
        ):
            text = (run_security_audit.ROOT / lockfile).read_text(encoding="utf-8")
            matches = pattern.findall(text)
            self.assertEqual(len(matches), 1, lockfile)
            version = tuple(int(part) for part in matches[0].split("."))
            self.assertGreaterEqual(version, (0, 9, 20), lockfile)


if __name__ == "__main__":
    unittest.main()
