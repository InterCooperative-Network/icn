"""Rehearse the demo readers on freshly built local release binaries.

A disposable copy of the existing loopback rehearsal exercises the same
proof and chain readers as flows 2 and 4. No federation scripts are started.
"""
from pathlib import Path
import os
import shutil
import subprocess
import tempfile
import unittest


PROBE = r"""
(
    source "$ROOT/demo/scripts/lib-governance-receipts.sh" || exit 1
    gov_proof_matches "$OUT/proof.json" "$PID" "$DOMAIN" || exit 1
    [ "$(gov_decision_hash_hex "$OUT/proof.json")" = "$DHASH" ] || exit 1
    body="$OUT/reader.json"
    code="$(gov_fetch "$GW/v1/receipts/chain?decision_hash=$DHASH" "$TOKEN" "$body")"
    [ "$code" = 200 ] || exit 1
    [ "$(gov_classify "$code" "$body" chain "$DHASH")" = OK ] || exit 1
    [[ "$(gov_chain_summary "$body")" =~ ^allocations=[1-9][0-9]*\ intents=[1-9][0-9]*$ ]] || exit 1
    echo "Live receipt reader matched proposal, domain and economic records"
) || fatal "Live receipt reader rejected the gateway response"
"""


class LiveReceiptWire(unittest.TestCase):
    def test_proof_and_chain_match_current_gateway(self):
        repo = Path(__file__).resolve().parents[3]
        source = (repo / 'scripts/local_economic_receipt_chain_demo.sh').read_text()
        marker = '# --- [8/8] assert the chain is complete and audit-verified'
        self.assertEqual(source.count(marker), 1, 'Check the insertion point against the demo.')
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'scripts').mkdir()
            (root / 'demo/scripts').mkdir(parents=True)
            shutil.copyfile(repo / 'demo/scripts/lib-governance-receipts.sh',
                            root / 'demo/scripts/lib-governance-receipts.sh')
            script = root / 'scripts/receipt-wire.sh'
            script.write_text(source.replace(marker, PROBE + '\n' + marker))
            env = dict(os.environ, KEEP='0', NO_PROXY='127.0.0.1', no_proxy='127.0.0.1')
            env.pop('ICN_TOKEN', None)
            env.setdefault('ICN_GW_PORT', '28816')
            for name in ('icnd', 'icnctl'):
                binary = Path(env.get(name.upper(), repo / 'icn/target/release' / name))
                self.assertTrue(os.access(binary, os.X_OK), f'Missing {name} binary')
                env[name.upper()] = str(binary.resolve())
            run = subprocess.run(['bash', str(script)], cwd=root, env=env, timeout=180,
                                 stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            # Keep temporary gateway transcripts out of test output.
            self.assertEqual(run.returncode, 0, 'Gateway rehearsal or receipt read failed')
            for required in ('Live receipt reader matched proposal, domain and economic records',
                             'RESULT: PASS (full coordination receipt chain audit-verified: 14/14)'):
                if required not in run.stdout:
                    self.fail('Missing live evidence for ' + required)


if __name__ == '__main__':
    unittest.main()
