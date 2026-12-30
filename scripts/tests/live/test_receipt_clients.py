"""Loopback receipt client tests. Run from the repository root after
(cd icn && cargo build -p icnctl) with python3 scripts/tests/live/test_receipt_clients.py -v.
Set ICNCTL for other binary paths. PilotTests alone requires Bash, curl and jq.
"""
import json
import os
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
import subprocess
import tempfile
import threading
import unittest

ROOT = Path(__file__).resolve().parents[3]
BINARY = os.environ.get("ICNCTL", ROOT / "icn/target/debug/icnctl")
DECISION = "ab" * 32
CHAIN = {
    "decisionHash": DECISION, "governance": None, "allocations": [], "intents": [],
    "journalEntries": [], "structuralComplete": False, "executionComplete": False,
    "chainComplete": False, "execution": {
        "executionRecordPresent": False, "status": None, "totalEffects": 0,
        "executedEffects": 0, "notExecutedEffects": 0, "hardFailedEffects": 0,
        "executionComplete": False,
    },
}
LEDGER = {"transactions": [], "pagination": {"count": 0, "limit": 20, "has_more": False}}


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        self.server.requests.append((self.path, self.headers.get("Authorization")))
        code, body = self.server.replies.pop(0) if self.server.replies else (500, None)
        self.send_response(code)
        if code == 302:
            self.send_header("Location", "/redirect")
        self.end_headers()
        if body is not None:
            self.wfile.write(json.dumps(body).encode())

    def log_message(self, *args):
        pass


class ClientTests(unittest.TestCase):
    def setUp(self):
        self.server = HTTPServer(("127.0.0.1", 0), Handler)
        self.server.requests = []
        self.server.replies = []
        self.url = f"http://127.0.0.1:{self.server.server_port}"
        thread = threading.Thread(target=self.server.serve_forever, args=(0.02,), daemon=True)
        thread.start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(thread.join)
        self.addCleanup(self.server.shutdown)
        self.env = dict(os.environ, ICN_TOKEN="fixture-bearer", NO_PROXY="127.0.0.1",
                        no_proxy="127.0.0.1", ICN_COOP_ID="fixture", ICN_DECISION_HASH=DECISION)

    def invoke(self, cmd, replies):
        self.server.requests.clear()
        self.server.replies = list(replies)
        result = subprocess.run(cmd, env=self.env, text=True, capture_output=True, timeout=15)
        for marker in ("fixture-bearer", "cli-override", "private-error"):
            self.assertNotIn(marker, result.stdout + result.stderr)
        return result


class PilotTests(ClientTests):
    def setUp(self):
        super().setUp()
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        # Simulate only the unrelated Rust suites. The script and curl run for real.
        cargo = Path(tmp.name) / "cargo"
        cargo.write_text("""#!/bin/sh
test -z "$ICN_TOKEN" || exit 1
echo "test_economic_chain_canonical_hash_determinism ok"
echo "order-independent"
echo "test_provenance_chain_integrity ok"
""")
        cargo.chmod(0o700)
        self.env["PATH"] = tmp.name + os.pathsep + self.env["PATH"]
        self.cmd = ["bash", ROOT / "scripts/pilot_receipt_chain_demo.sh", self.url]

    def pilot(self, chain, ledger):
        return self.invoke(self.cmd, [(200, {}), chain, ledger])

    def test_reads_owned_receipts_then_transactions(self):
        chain = dict(CHAIN, allocations=[{"decisionHash": DECISION}], intents=[{"decisionHash": DECISION}])
        result = self.pilot((200, chain), (200, {"transactions": [{"decision_hash": DECISION}]}))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Ledger entries on this page: 1", result.stdout)
        self.assertEqual(self.server.requests, [
            ("/v1/healthz", None),
            (f"/v1/receipts/chain?decision_hash={DECISION}", "Bearer fixture-bearer"),
            (f"/v1/ledger/fixture/entries/by-decision?decision_hash={DECISION}", "Bearer fixture-bearer"),
        ])

    def test_http_failures_and_empty_body_fail_closed_on_either_read(self):
        for code in (200, 302, 401, 403, 404, 500):
            bad = (code, None if code == 200 else {"error": "private-error"})
            for first, second, count in ((bad, (200, LEDGER), 2), ((200, CHAIN), bad, 3)):
                with self.subTest(code=code, count=count):
                    result = self.pilot(first, second)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertNotIn("DEMO COMPLETE", result.stdout)
                    self.assertEqual(len(self.server.requests), count)
                    self.assertIn("Invalid" if code == 200 else f"HTTP {code}", result.stderr)

    def test_empty_success_is_not_a_complete_demo(self):
        result = self.pilot((200, CHAIN), (200, LEDGER))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("result was empty", result.stderr)
        self.assertIn("Allocations: 0, intents: 0", result.stdout)

    def test_ledger_link_must_match_decision(self):
        result = self.pilot((200, CHAIN), (200, {"transactions": [{"decision_hash": "cd" * 32}]}))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Invalid ledger response", result.stderr)

    def test_missing_token_or_unsafe_destination_sends_nothing(self):
        result = self.invoke([*self.cmd[:-1], "http://example.invalid"], [])
        self.assertNotEqual(result.returncode, 0)
        self.env.pop("ICN_TOKEN")
        self.assertNotEqual(self.invoke(self.cmd, []).returncode, 0)
        self.assertFalse(self.server.requests)

    def test_transport_error_does_not_look_empty(self):
        self.server.shutdown()
        self.server.server_close()
        result = self.invoke(self.cmd, [])
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("transport error", result.stderr)


class CliTests(ClientTests):
    def cli(self, kind, replies, *extra):
        return self.invoke([BINARY, "receipts", kind, DECISION, "--gateway", self.url,
                            "--json", *extra], replies)

    def test_owned_lookups_preserve_json_and_use_environment_token(self):
        artifact = dict(canonicalHash=DECISION, decisionHash=DECISION, createdAt=0, scope="Org")
        allocation = dict(artifact, intentCount=0, intentHashes=[])
        intent = dict(artifact, decisionReceiptId="demo", assetType="Hours", amount=1,
                      unit="hours", to="recipient", memo=None, **{"from": "sender"})
        for kind, body in (("chain", CHAIN), ("allocation", allocation), ("intent", intent)):
            with self.subTest(kind=kind):
                result = self.cli(kind, [(200, body)])
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(json.loads(result.stdout), body)
                self.assertEqual(self.server.requests[0][1], "Bearer fixture-bearer")

    def test_token_precedence_on_each_route_and_hidden_errors(self):
        for kind in ("chain", "allocation", "intent"):
            for code in (200, 302, 401, 403, 404, 500):
                with self.subTest(kind=kind, code=code):
                    args = ("--token", "cli-override") if code == 403 else ()
                    error = None if code == 200 else {"error": "private-error"}
                    result = self.cli(kind, [(code, error)], *args)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertEqual(result.stdout, "")
                    self.assertIn("Invalid gateway" if code == 200 else f"HTTP {code}", result.stderr)
                    self.assertEqual(len(self.server.requests), 1)
                    self.assertEqual(self.server.requests[0][1],
                                     "Bearer cli-override" if args else "Bearer fixture-bearer")

    def test_forced_accept_forwards_only_an_explicit_cooperative(self):
        journal = dict(entryId="entry", decisionReceiptId="receipt", decisionHash=DECISION,
                       accountCount=2, timestamp=1)
        forced = dict(CHAIN, journalEntries=[journal])
        path = f"/v1/receipts/chain/{DECISION}"
        result = self.cli("chain", [(404, None)])
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("HTTP 404", result.stderr)
        self.assertEqual(self.server.requests, [(path, "Bearer fixture-bearer")])

        result = self.cli("chain", [(200, forced), (200, LEDGER)], "--coop-id", "food-coop")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.server.requests, [
            (path + "?domain_id=food-coop", "Bearer fixture-bearer"),
            (f"/v1/ledger/food-coop/entries/by-decision?decision_hash={DECISION}", "Bearer fixture-bearer"),
        ])
        data = json.loads(result.stdout)
        self.assertIsNone(data["governance"])
        self.assertEqual(data["journalEntries"], [journal])

    def test_additional_ledger_query_uses_the_same_bearer_and_must_succeed(self):
        for code in (200, 403, 404):
            result = self.cli("chain", [(200, CHAIN), (code, LEDGER)],
                              "--coop-id", "fixture", "--token", "cli-override")
            self.assertEqual(self.server.requests, [
                (f"/v1/receipts/chain/{DECISION}?domain_id=fixture", "Bearer cli-override"),
                (f"/v1/ledger/fixture/entries/by-decision?decision_hash={DECISION}", "Bearer cli-override"),
            ])
            if code == 200:
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(json.loads(result.stdout)["ledgerEntries"]["transactions"], [])
            else:
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, "")
                self.assertIn(f"HTTP {code}", result.stderr)

    @staticmethod
    def voted_chain(domain):
        governance = dict(domainId=domain, decisionHash=DECISION, proposalId="fixture",
                          voteHash=DECISION, outcome="Accepted",
                          voteTally=dict(forVotes=1, againstVotes=0, abstainVotes=0))
        return dict(CHAIN, governance=governance)

    def test_authorized_bare_or_prefixed_domain_uses_explicit_ledger_target(self):
        for domain in ("fixture", "coop:fixture"):
            with self.subTest(domain=domain):
                result = self.cli("chain", [(200, self.voted_chain(domain)), (200, LEDGER)],
                                  "--coop-id", "fixture")
                self.assertEqual(result.returncode, 0, result.stderr)
                output = json.loads(result.stdout)
                self.assertEqual(output["governance"]["domainId"], domain)
                self.assertEqual(output["ledgerEntries"]["transactions"], [])
                self.assertEqual(self.server.requests, [
                    (f"/v1/receipts/chain/{DECISION}?domain_id=fixture", "Bearer fixture-bearer"),
                    (f"/v1/ledger/fixture/entries/by-decision?decision_hash={DECISION}", "Bearer fixture-bearer"),
                ])

    def test_explicit_cooperative_must_match_governance_domain(self):
        for domain in ("other", "coop:other", "community:fixture", "federation:fixture",
                       "Coop:fixture", "coop:coop:fixture", "coop:", "coop:fixture:extra"):
            with self.subTest(domain=domain):
                result = self.cli("chain", [(200, self.voted_chain(domain))],
                                  "--coop-id", "fixture")
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, "")
                self.assertIn("does not match the receipt domain", result.stderr)
                self.assertEqual(self.server.requests, [
                    (f"/v1/receipts/chain/{DECISION}?domain_id=fixture", "Bearer fixture-bearer"),
                ])

    def test_hidden_chain_is_never_retried_or_followed_by_ledger_read(self):
        result = self.cli("chain", [(404, {"error": "private-error"})], "--coop-id", "fixture")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        self.assertIn("HTTP 404", result.stderr)
        self.assertEqual(self.server.requests, [
            (f"/v1/receipts/chain/{DECISION}?domain_id=fixture", "Bearer fixture-bearer"),
        ])

    def test_ledger_body_and_provenance_are_required(self):
        row = dict(id="entry", accounts=[], timestamp=1, author="fixture", decision_hash=DECISION)
        page = dict(LEDGER, pagination=dict(LEDGER["pagination"], count=1))
        for body in (None, dict(page, transactions=[dict(row, decision_hash="cd" * 32)])):
            result = self.cli("chain", [(200, CHAIN), (200, body)], "--coop-id", "fixture")
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, "")
        result = self.cli("chain", [(200, CHAIN), (200, dict(page, transactions=[row]))],
                          "--coop-id", "fixture")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["ledgerEntries"]["transactions"], [row])

    def test_default_ledger_summary_omits_transaction_and_account_details(self):
        row = dict(id="private-entry", accounts=[], timestamp=1, author="private-author",
                   decision_hash=DECISION)
        page = dict(LEDGER, transactions=[row], pagination=dict(LEDGER["pagination"], count=1))
        result = self.invoke([BINARY, "receipts", "chain", DECISION, "--gateway", self.url,
                              "--coop-id", "fixture"], [(200, CHAIN), (200, page)])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Ledger Entries: 1", result.stdout)
        for detail in ("private-entry", "private-author", "0 accounts"):
            self.assertNotIn(detail, result.stdout + result.stderr)

    def test_invalid_coop_or_non_loopback_http_sends_nothing(self):
        for coop in ("bad/cooperative", "coop:fixture"):
            with self.subTest(coop=coop):
                result = self.cli("chain", [], "--coop-id", coop)
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(self.server.requests)
        self.url = "http://example.invalid"
        result = self.cli("intent", [])
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("trusted HTTPS", result.stderr)

    def test_help_obscures_environment_and_transport_error_is_explicit(self):
        result = self.cli("chain", [], "--help")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.server.shutdown()
        self.server.server_close()
        result = self.cli("chain", [])
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("transport error", result.stderr)
        self.assertEqual(result.stdout, "")

    def test_missing_token_sends_nothing(self):
        self.env.pop("ICN_TOKEN")
        self.assertNotEqual(self.cli("chain", []).returncode, 0)
        self.assertFalse(self.server.requests)


if __name__ == "__main__":
    unittest.main()
