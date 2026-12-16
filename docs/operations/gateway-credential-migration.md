# Gateway credential migration, rotation and read-only inspection

Status: operational procedure (not a protocol contract). Nothing here is run by the repository,
by CI, or by `icnd` itself; every mutating step is for an operator to run, per node, deliberately.

## 1. What is predictable and what is not

- Nodes initialized by an older `icnd --init` wrote `gateway.jwt_secret = "icn-dev-" + 32 characters
  of the node's public DID` with a `0.0.0.0` bind. Anyone who knows the DID can derive that secret
  and mint gateway tokens. This is a security blocker for any such node that is reachable.
- Nodes initialized by the current `icnd --init` get an OS-random 32-byte secret (64 hex characters),
  a loopback bind and a mode-0600 config file.
- Deployments that inject `ICN_GATEWAY_JWT_SECRET` (the Kubernetes coop deploy script, compose,
  quickstart, appliance first boot) are not affected by the file value, because the environment
  replaces the file value entirely (section 2).

The classification of an install is one of: `secure`, `insecure-dormant` (predictable secret or
non-loopback bind in a config no running daemon uses), `insecure-active` (the same, with a running
gateway), `no-gateway-config`, or `unknown` (the secret comes from a source the checker cannot see).

## 2. Effective precedence (verified by unit tests in `icnd`)

1. `--gateway-jwt-secret`
2. `ICN_GATEWAY_JWT_SECRET`
3. `gateway.jwt_secret` in the config file

A higher source replaces a lower one entirely, including a non-empty one. No other variable is
read. In particular the bare `JWT_SECRET` is read by nothing; the Helm chart used to set only that
name, so the chart's secret never reached the daemon. The chart now sets `ICN_GATEWAY_JWT_SECRET`.
The Helm chart still does not enable the gateway (it renders no `[gateway]` table and the gateway
defaults to disabled), so its gateway Service and Ingress have no listener until the chart is given
a gateway configuration. Enabling it is a separate decision.

A secret shorter than 32 bytes, or an empty secret on a bound gateway, is refused at startup unless
the loopback-only `--insecure-gateway-no-jwt` development flag is used.

## 3. Rotation: what it invalidates

Tokens are HS256-signed with one key. Replacing the secret invalidates every outstanding token at
once; there is no overlap window. Plan for a single re-authentication of every client and service
that holds a gateway token. Do not rotate a running node without a maintenance window and a list of
dependent clients (section 5).

## 4. Remediating a dormant insecure config (operator-run, per node)

Do these only while the node's daemon is not running, and never paste a secret into a terminal
history or ticket.

1. Confirm nothing is running against this config (process list, service units, listening sockets).
2. Copy the config to a sibling backup with the same mode (`cp -p`); do not place it inside the data
   directory.
3. Set the bind to loopback unless remote access is required and fronted by something that
   authenticates.
4. Replace the secret without printing it and without putting it in any command's arguments (arguments are
   visible to other local users through `ps` and `/proc/*/cmdline`). The secret travels only through the
   shell's `printf` builtin and a pipe:
   ```
   umask 077
   NEW="$(openssl rand -hex 32)"
   printf '%s\n' "$NEW" | awk 'NR==FNR { s = $0; next }
     /^jwt_secret *=/ { print "jwt_secret = \"" s "\""; next } { print }' - <config> > <config>.new
   chmod 600 <config>.new && mv -f <config>.new <config>
   unset NEW
   ```
   Run it with shell tracing off (`set +x`) and keep it out of shell history.
5. Re-run the read-only checker (`scripts/gateway-exposure-check.sh`) and confirm `legacy_did_derived=false`,
   `secret_len_ge32=true` and `file_mode=600`.
6. Start the daemon only after the above.

## 5. Read-only inspection packet for deployed gateways (network-ops)

Never retrieve or print a secret value. Everything below prints booleans, counts, key names or
lengths only. Record the answers per gateway instance:

- Which gateway instances are deployed, and which are actually running.
- The effective bind and how it is exposed (Service type, Ingress, published ports).
- The credential source: whether the workload sets `ICN_GATEWAY_JWT_SECRET` (environment variable
  NAME only), whether a Secret backs it (key names only), and whether the config file also holds a
  `jwt_secret` key.
- Boolean indicators of insecure construction: secret length at least 32 (a length, not the value);
  secret begins with `icn-dev-` (a count of 0 or 1); bind is loopback; file mode 600.
- Dependent clients and services that hold gateway tokens.

Suggested commands print only names, counts and lengths, for example listing a Secret's key names
with a JSON query over `.data | keys`, and measuring a decoded value with `wc -c` (a number) or
`grep -c '^icn-dev-'` (a count). Do not use any command that prints `.data` values.

Remediation order: (1) any `insecure-active` instance with a reachable bind; (2) any instance whose
effective source is the file with a legacy value; (3) dormant configs before their next
activation; (4) everything else on the normal rotation schedule.

## 6. Development environments

The devnet entrypoint no longer exports a shared constant. A volume created by an older image that
still holds an empty or legacy file secret gets a fresh random secret in the environment for that
start (the value is not printed). An operator-supplied `ICN_GATEWAY_JWT_SECRET` always wins.
