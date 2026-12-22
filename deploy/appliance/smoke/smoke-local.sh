#!/usr/bin/env bash
# smoke-local.sh
#
# Local one-VM smoke for the ICN appliance.
#
# Two modes:
#   --dry-run  Print the planned smoke and exit. No mutation.
#   --real     Boot the supplied QCOW2 in a disposable QEMU VM under
#              user-mode networking, wait for SSH, verify icnd is alive,
#              and confirm /v1/health on port 8080 from inside the VM.
#
# Demo-profile add-on (requires an image built with
# ICN_APPLIANCE_DEMO_PROFILE=1):
#   --demo     After the base checks pass, additionally:
#                - forward ONLY the in-VM restricted proxy to the host
#                  (hostfwd 127.0.0.1:PROXY_FWD->8088). The gateway binds
#                  127.0.0.1:8080 inside the VM and is never forwarded.
#                - verify the proxy serves the member shell (host-side, the
#                  stranger path) and that the restricted surface holds:
#                  bootstrap/dev/admin/metrics/entities 404, raw-URI tricks
#                  400, non-GET/POST on /v1/gov 403; in the VM, the gateway
#                  and nothing else listens on loopback 8080 and no session
#                  endpoint listens at all
#                - run `sudo icn-demo-seed --json` in the VM
#                - drive the member loop from the HOST through the proxy:
#                  standing -> action card -> complete -> receipt, with the
#                  receipt binding check (32-byte record_hash). The proxy
#                  allows GET|POST on /v1/gov/* plus PUT on exactly the
#                  action-item status route and the rehearsal pending-publish
#                  edit route; the completion PUT goes through the proxy
#                - drive the rehearsal organizer->member loop (#2406/#2407/
#                  #2408) from the HOST through the same proxy:
#                  organizer + member sessions via `icn-demo-seed --session`,
#                  review approve -> preview digest -> WRONG-digest 409 ->
#                  digest-bound confirm 201 -> member-only completion ->
#                  completion-receipt binding check, plus the capability
#                  negatives (member cannot review, organizer cannot bind or
#                  complete); then run the in-VM steward verifier
#                  (`sudo icn-demo-verify --rehearsal`) so the receipt ladder
#                  and value-withheld evidence export are validated on the VM
#                - mint sessions the only supported way, by a local operator
#                  action in the VM (`sudo icn-demo-session-link --json`), and
#                  use them through the proxy
#                - block guest-initiated outbound networking by DEFAULT
#                  (QEMU user-net restrict=on; explicitly set forwarding
#                  rules are unaffected per the QEMU manual) and prove it
#                  with an in-guest canary probe: a host-loopback listener
#                  started by this script must be reachable from the HOST
#                  and unreachable from the GUEST (via the 10.0.2.2 slirp
#                  host alias — no public internet host involved, so an
#                  offline runner cannot false-pass)
#              A --demo pass means the demo loop works end-to-end against
#              this image from a clean boot. It still does NOT mean
#              production, pilot, or federation.
#
# Test hook:
#   --print-netdev  Print the exact -netdev string this invocation would
#                   pass to QEMU (honoring --demo and env) and exit. Used
#                   by smoke/net-restrict-check.sh; no VM, no env needed.
#
# Required for --real:
#   ICN_APPLIANCE_IMAGE      Path to the QCOW2 produced by build-image.sh.
#   ICN_APPLIANCE_SSH_KEY    Path to the smoke-only SSH private key. The
#                            matching public key MUST be present in the
#                            cloud-init seed.
#
# Optional:
#   ICN_APPLIANCE_SSH_USER       Default: debian (Debian cloud image default).
#   ICN_APPLIANCE_SSH_PORT       Default: 2222 (host-side).
#   ICN_APPLIANCE_HEALTH_PORT    Default: 8080.
#   ICN_APPLIANCE_CLOUD_INIT_SEED  Path to a cloud-init seed ISO. If unset,
#                                  the script tries to build one from
#                                  smoke/cloud-init/*.example.yaml using
#                                  cloud-localds (operator must replace
#                                  the placeholder SSH key first; the
#                                  script refuses the placeholder).
#   ICN_APPLIANCE_VM_MEMORY      Default: 1024 (MiB; consider 2048 with --demo).
#   ICN_APPLIANCE_VM_CPUS        Default: 2.
#   ICN_APPLIANCE_VM_TIMEOUT     Default: 300 (seconds; total smoke budget).
#   ICN_APPLIANCE_PROXY_FWD_PORT Default: 18080 (host port forwarded to the
#                                VM restricted proxy :8088; --demo only).
#                                The image's CORS allowlist names
#                                localhost/127.0.0.1:18080, so keep the default
#                                unless the image says otherwise.
#   ICN_APPLIANCE_ALLOW_OUTBOUND Set to 1 to SKIP the --demo default of
#                                isolating the guest network (restrict=on).
#                                The run then permits guest-initiated
#                                outbound traffic and SKIPS the canary
#                                probe; the output says so loudly.
#   ICN_APPLIANCE_CANARY_PORT    Default: 18099. Host loopback port for the
#                                outbound-isolation canary listener
#                                (--demo restricted runs only).
#
# Required tools for --real:
#   qemu-system-x86_64, ssh, curl, sha256sum
#   Optional: cloud-localds (only if seed ISO is not pre-built).
#
# What this smoke does NOT do:
#   - Connect to any real ICN federation.
#   - Apply NYCN or partner fixtures.
#   - Mutate host networking, K3s, DNS, or systemd state.
#   - Require root on the host.
#
# Honest non-claims:
#   A pass here means the local dev image boots and reaches a healthy
#   icnd. It does NOT mean the appliance is production-ready, signed,
#   or fit for partner federation.

set -euo pipefail

MODE="dry-run"

log()  { printf '[appliance-smoke] %s\n' "$*"; }
warn() { printf '[appliance-smoke] WARN: %s\n' "$*" >&2; }
err()  { printf '[appliance-smoke] ERROR: %s\n' "$*" >&2; }

usage() {
    awk 'NR==1{next} /^#/{sub(/^# ?/,""); print; next} {exit}' "$0"
    exit 0
}

DEMO=0
PRINT_NETDEV=0

while [ "$#" -gt 0 ]; do
    case "$1" in
        --dry-run) MODE="dry-run" ; shift ;;
        --real)    MODE="real"    ; shift ;;
        --demo)    DEMO=1         ; shift ;;
        --print-netdev) PRINT_NETDEV=1 ; shift ;;
        --help|-h) usage ;;
        *)
            err "unknown argument: $1"
            exit 2
            ;;
    esac
done

# ---------- common context ----------
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# Redaction-safe seed diagnostic (never echoes the seed JWT). Shared with the
# VM-free regression test smoke/seed-redaction-check.sh.
# shellcheck source=deploy/appliance/smoke/lib-seed-diag.sh
. "$SCRIPT_DIR/lib-seed-diag.sh"
SSH_USER="${ICN_APPLIANCE_SSH_USER:-debian}"
SSH_PORT="${ICN_APPLIANCE_SSH_PORT:-2222}"
HEALTH_PORT="${ICN_APPLIANCE_HEALTH_PORT:-8080}"
VM_MEMORY="${ICN_APPLIANCE_VM_MEMORY:-1024}"
VM_CPUS="${ICN_APPLIANCE_VM_CPUS:-2}"
VM_TIMEOUT="${ICN_APPLIANCE_VM_TIMEOUT:-300}"
PROXY_FWD_PORT="${ICN_APPLIANCE_PROXY_FWD_PORT:-18080}"
# Guest port of the in-VM restricted proxy (deploy/appliance/nginx/icn-demo-site.conf).
PROXY_GUEST_PORT=8088
ALLOW_OUTBOUND="${ICN_APPLIANCE_ALLOW_OUTBOUND:-0}"
CANARY_PORT="${ICN_APPLIANCE_CANARY_PORT:-18099}"

# Single source of truth for the QEMU -netdev string. --demo defaults to an
# ISOLATED guest: user-net restrict=on blocks guest-initiated traffic to the
# host and to the outside, while explicitly set hostfwd rules keep working
# (QEMU manual, `restrict=on|off`). Base (non-demo) smoke is UNCHANGED.
build_netdev() {
    local nd="user,id=net0,hostfwd=tcp:127.0.0.1:${SSH_PORT}-:22"
    if [ "$DEMO" = 1 ]; then
        nd="${nd},hostfwd=tcp:127.0.0.1:${PROXY_FWD_PORT}-:${PROXY_GUEST_PORT}"
        if [ "$ALLOW_OUTBOUND" != "1" ]; then
            nd="${nd},restrict=on"
        fi
    fi
    printf '%s\n' "$nd"
}

# Test hook: print the constructed netdev and exit before any logging, env
# requirement, or tool check — deterministic and VM-free.
if [ "$PRINT_NETDEV" = 1 ]; then
    build_netdev
    exit 0
fi

log "Mode: $MODE"
log "Demo add-on:      $DEMO"
log "VM SSH:           ${SSH_USER}@127.0.0.1:${SSH_PORT}"
log "Health port:      ${HEALTH_PORT} (checked inside VM via SSH; never 8000)"
log "VM memory:        ${VM_MEMORY} MiB"
log "VM cpus:          ${VM_CPUS}"
log "Total budget:     ${VM_TIMEOUT}s"
log "Image:            ${ICN_APPLIANCE_IMAGE:-<unset>}"
log "SSH key:          ${ICN_APPLIANCE_SSH_KEY:-<unset>}"
log "Cloud-init seed:  ${ICN_APPLIANCE_CLOUD_INIT_SEED:-<not provided; will try to build from examples>}"
echo

# ---------- dry-run plan (shown in both modes) ----------
print_plan() {
cat <<'EOF_PLAN'
[appliance-smoke] Planned smoke steps:

  1) Validate tools: qemu-system-x86_64, ssh, curl, sha256sum.
     If no cloud-init seed ISO is provided, also require cloud-localds.

  2) Validate the appliance image exists at ICN_APPLIANCE_IMAGE.

  3) Stage a disposable working overlay so the original image is not
     mutated:
       qemu-img create -f qcow2 -b "$ICN_APPLIANCE_IMAGE" -F qcow2 vm-overlay.qcow2

  4) Prepare cloud-init seed:
       - If ICN_APPLIANCE_CLOUD_INIT_SEED is set, use it.
       - Else, refuse to use the example unless the placeholder SSH key
         has been replaced by the operator. If replaced, run
         cloud-localds against the example files to build a seed ISO.

  5) Launch qemu-system-x86_64 under user-mode networking with:
       - SSH hostfwd 127.0.0.1:${SSH_PORT}->22
       - drive: working overlay
       - drive: cloud-init seed ISO (read-only)
       - no display; serial-on-stdout for diagnostics
       - with --demo: gateway + member-shell hostfwd, and guest outbound
         BLOCKED by default (user-net restrict=on; set
         ICN_APPLIANCE_ALLOW_OUTBOUND=1 to permit outbound). After the
         member loop, --demo also drives the rehearsal organizer->member
         loop host-side (seed sessions over SSH; review -> preview digest
         -> wrong-digest 409 -> confirm 201 -> member completion receipt;
         member/organizer capability negatives) and runs the in-VM
         steward verifier (icn-demo-verify --rehearsal). A restricted
         --demo run ends with an isolation canary: a host-loopback
         listener must be reachable from the host and unreachable from
         the guest.

  6) Wait for SSH on 127.0.0.1:${SSH_PORT}, bounded by VM_TIMEOUT.

  7) Over SSH, verify:
       systemctl is-active icn-appliance-firstboot.service  || cat marker
       systemctl is-active icnd
       curl -sf http://127.0.0.1:${HEALTH_PORT}/v1/health

  8) On failure, capture journalctl for icn-appliance-firstboot.service
     and icnd. Print to stdout. Exit non-zero.

  9) On success, print one-line PASS summary.

  10) Trap-handler kills QEMU and removes the overlay on exit.
EOF_PLAN
}

print_plan

# ---------- dry-run exit ----------
if [ "$MODE" = "dry-run" ]; then
    log "Exiting cleanly. No VM was booted."
    exit 0
fi

# ---------- --real path ----------

# Required env vars
require_env() {
    local name="$1"
    if [ -z "${!name:-}" ]; then
        err "$name is required for --real. See script header."
        exit 2
    fi
}
require_env ICN_APPLIANCE_IMAGE
require_env ICN_APPLIANCE_SSH_KEY

# Required tools
require_tool() {
    local t="$1"
    if ! command -v "$t" >/dev/null 2>&1; then
        err "required tool not found on PATH: $t"
        return 1
    fi
}
MISSING=0
# sha256sum was previously listed but never used; the smoke validates the
# image by booting it, not by hashing it. Re-add if we ever log/verify the
# image hash here.
for t in qemu-system-x86_64 ssh curl qemu-img; do
    if ! require_tool "$t"; then
        MISSING=1
    fi
done
if [ "$MISSING" -ne 0 ]; then
    err "One or more required tools missing. On Debian/Ubuntu:"
    err "  qemu-system-x86_64 -> qemu-system-x86"
    err "  qemu-img           -> qemu-utils"
    err "  ssh                -> openssh-client"
    err "  curl               -> curl"
    err "  cloud-localds (if needed) -> cloud-image-utils"
    exit 3
fi

# Validate inputs
if [ ! -f "$ICN_APPLIANCE_IMAGE" ]; then
    err "Appliance image not found: $ICN_APPLIANCE_IMAGE"
    exit 4
fi
if [ ! -f "$ICN_APPLIANCE_SSH_KEY" ]; then
    err "SSH key not found: $ICN_APPLIANCE_SSH_KEY"
    exit 4
fi

# Cloud-init seed
WORK_DIR="$(mktemp -d -t icn-smoke.XXXXXX)"
log "Working dir: $WORK_DIR"

cleanup() {
    local rc=$?
    if [ -n "${CANARY_PID:-}" ] && kill -0 "$CANARY_PID" 2>/dev/null; then
        kill "$CANARY_PID" 2>/dev/null || true
    fi
    if [ -n "${QEMU_PID:-}" ] && kill -0 "$QEMU_PID" 2>/dev/null; then
        log "Terminating QEMU (pid $QEMU_PID)..."
        kill "$QEMU_PID" 2>/dev/null || true
        # Give it a moment then force-kill if still up.
        sleep 1
        kill -9 "$QEMU_PID" 2>/dev/null || true
    fi
    if [ -d "$WORK_DIR" ]; then
        rm -rf "$WORK_DIR"
    fi
    exit $rc
}
trap cleanup EXIT INT TERM

SEED_ISO=""
if [ -n "${ICN_APPLIANCE_CLOUD_INIT_SEED:-}" ]; then
    if [ ! -f "$ICN_APPLIANCE_CLOUD_INIT_SEED" ]; then
        err "Cloud-init seed not found: $ICN_APPLIANCE_CLOUD_INIT_SEED"
        exit 4
    fi
    SEED_ISO="$ICN_APPLIANCE_CLOUD_INIT_SEED"
    log "Using operator-supplied cloud-init seed: $SEED_ISO"
else
    # Build a seed ISO from the example files. Refuse the placeholder key.
    EX_USER="$SCRIPT_DIR/cloud-init/user-data.example.yaml"
    EX_META="$SCRIPT_DIR/cloud-init/meta-data.example.yaml"
    if [ ! -f "$EX_USER" ] || [ ! -f "$EX_META" ]; then
        err "Cloud-init example files missing under $SCRIPT_DIR/cloud-init/"
        exit 4
    fi
    if grep -q "INVALIDREPLACEME" "$EX_USER"; then
        err "user-data still has the placeholder SSH key."
        err "Copy $EX_USER, paste your smoke-only SSH PUBLIC key under"
        err "ssh_authorized_keys, save it somewhere outside the repo, and"
        err "either point ICN_APPLIANCE_CLOUD_INIT_SEED at a pre-built seed"
        err "ISO or supply the edited user-data via that path."
        exit 5
    fi
    if ! command -v cloud-localds >/dev/null 2>&1; then
        err "No seed ISO supplied and cloud-localds is missing."
        err "Install cloud-image-utils, or pre-build a seed ISO and set"
        err "ICN_APPLIANCE_CLOUD_INIT_SEED."
        exit 3
    fi
    SEED_ISO="$WORK_DIR/seed.iso"
    cloud-localds "$SEED_ISO" "$EX_USER" "$EX_META"
    log "Built seed ISO: $SEED_ISO"
fi

# Image overlay so we never mutate the source qcow2.
# The overlay itself is always qcow2 (we need copy-on-write semantics), but
# the BACKING image format must match whatever build-image.sh produced —
# ICN_APPLIANCE_IMAGE_FORMAT defaults to qcow2 but can be raw. Detect the
# real format from the file so `-F` is honest; otherwise qemu-img errors out
# with "Backing file specified without explicit format" on a raw base.
BACKING_FORMAT="$(qemu-img info --output=json "$ICN_APPLIANCE_IMAGE" 2>/dev/null \
    | python3 -c 'import json,sys; print(json.load(sys.stdin).get("format","qcow2"))' \
    2>/dev/null || echo qcow2)"
case "$BACKING_FORMAT" in
    qcow2|raw|vmdk|vdi|vhdx) ;;
    *)
        warn "Unrecognized backing-image format '$BACKING_FORMAT' from qemu-img info; defaulting to qcow2."
        BACKING_FORMAT="qcow2"
        ;;
esac
OVERLAY="$WORK_DIR/vm-overlay.qcow2"
log "Creating disposable overlay $OVERLAY (backing format: $BACKING_FORMAT) ..."
qemu-img create -f qcow2 -b "$ICN_APPLIANCE_IMAGE" -F "$BACKING_FORMAT" "$OVERLAY" >/dev/null

# Launch QEMU under user-mode networking. We do NOT touch host networking.
# Demo add-on forwards only the in-VM restricted proxy so the loop can be driven
# from the host — the same path a stranger's browser takes — and isolates the
# guest by default (see build_netdev).
NETDEV="$(build_netdev)"
if [ "$DEMO" = 1 ]; then
    log "Launching QEMU (user-mode net, hostfwd ${SSH_PORT}->22, ${PROXY_FWD_PORT}->${PROXY_GUEST_PORT} restricted proxy)..."
    if [ "$ALLOW_OUTBOUND" != "1" ]; then
        log "Guest outbound: BLOCKED by default (user-net restrict=on; hostfwd unaffected)."
        log "                Set ICN_APPLIANCE_ALLOW_OUTBOUND=1 to permit guest outbound."
    else
        warn "Guest outbound: ALLOWED (ICN_APPLIANCE_ALLOW_OUTBOUND=1) — the isolation canary probe will be SKIPPED."
    fi
else
    log "Launching QEMU (user-mode net, hostfwd ${SSH_PORT}->22)..."
fi
qemu-system-x86_64 \
    -machine accel=kvm:tcg \
    -m "$VM_MEMORY" \
    -smp "$VM_CPUS" \
    -display none \
    -serial file:"$WORK_DIR/serial.log" \
    -drive "if=virtio,format=qcow2,file=$OVERLAY" \
    -drive "if=virtio,format=raw,file=$SEED_ISO,readonly=on" \
    -netdev "$NETDEV" \
    -device "virtio-net-pci,netdev=net0" \
    -nographic \
    >"$WORK_DIR/qemu.stdout" 2>"$WORK_DIR/qemu.stderr" &
QEMU_PID=$!
log "QEMU pid: $QEMU_PID"

# Wait for SSH on the host-forwarded port.
SSH_OPTS=(
    -o "UserKnownHostsFile=/dev/null"
    -o "StrictHostKeyChecking=no"
    -o "PasswordAuthentication=no"
    -o "ConnectTimeout=5"
    -o "BatchMode=yes"
    -i "$ICN_APPLIANCE_SSH_KEY"
    -p "$SSH_PORT"
)

wait_for_ssh() {
    local deadline=$(( $(date +%s) + VM_TIMEOUT ))
    log "Waiting for SSH (up to ${VM_TIMEOUT}s)..."
    while [ "$(date +%s)" -lt "$deadline" ]; do
        if ! kill -0 "$QEMU_PID" 2>/dev/null; then
            err "QEMU exited before SSH became reachable."
            return 1
        fi
        if ssh "${SSH_OPTS[@]}" "${SSH_USER}@127.0.0.1" "true" 2>/dev/null; then
            log "SSH is up."
            return 0
        fi
        sleep 3
    done
    err "Timed out waiting for SSH."
    return 1
}

if ! wait_for_ssh; then
    err "Smoke failed: SSH never came up."
    echo "----- last 50 lines of serial.log -----"
    tail -50 "$WORK_DIR/serial.log" 2>/dev/null || true
    echo "----- qemu stderr -----"
    cat "$WORK_DIR/qemu.stderr" 2>/dev/null || true
    exit 6
fi

# Run verifications inside the VM.
run_in_vm() {
    ssh "${SSH_OPTS[@]}" "${SSH_USER}@127.0.0.1" "$@"
}

log "Verifying icn-appliance-firstboot.service ran (oneshot; check marker)..."
# Bounded wait. icn-appliance-firstboot.service is Before=icnd.service in the
# image's systemd unit, but that ordering is NOT relative to cloud-init / SSH.
# On slower boots SSH can be reachable before the oneshot finishes writing
# the marker. Mirror the bounded-wait pattern used below for icnd.service and
# /v1/health so a healthy image doesn't fail on the marker check.
FIRSTBOOT_DEADLINE=$(( $(date +%s) + 120 ))
FIRSTBOOT_OK=0
while [ "$(date +%s)" -lt "$FIRSTBOOT_DEADLINE" ]; do
    if run_in_vm "sudo test -f /var/lib/icn/.firstboot-complete"; then
        FIRSTBOOT_OK=1
        break
    fi
    sleep 3
done
if [ "$FIRSTBOOT_OK" -ne 1 ]; then
    err "firstboot marker still missing at /var/lib/icn/.firstboot-complete after 120s."
    run_in_vm "sudo systemctl status icn-appliance-firstboot.service --no-pager" || true
    run_in_vm "sudo journalctl -u icn-appliance-firstboot.service --no-pager -n 100" || true
    exit 7
fi
log "firstboot marker present."

log "Waiting for icnd.service to become active (bounded)..."
ICND_DEADLINE=$(( $(date +%s) + 120 ))
ICND_OK=0
while [ "$(date +%s)" -lt "$ICND_DEADLINE" ]; do
    if run_in_vm "systemctl is-active icnd >/dev/null"; then
        ICND_OK=1
        break
    fi
    sleep 3
done
if [ "$ICND_OK" -ne 1 ]; then
    err "icnd never reached active state."
    run_in_vm "sudo journalctl -u icnd.service --no-pager -n 200" || true
    exit 8
fi
log "icnd.service is active."

log "Verifying /v1/health on port ${HEALTH_PORT} from inside the VM..."
HEALTH_DEADLINE=$(( $(date +%s) + 60 ))
HEALTH_OK=0
while [ "$(date +%s)" -lt "$HEALTH_DEADLINE" ]; do
    if run_in_vm "curl -sf http://127.0.0.1:${HEALTH_PORT}/v1/health" >/dev/null 2>&1; then
        HEALTH_OK=1
        break
    fi
    sleep 3
done
if [ "$HEALTH_OK" -ne 1 ]; then
    err "/v1/health never returned 200."
    run_in_vm "sudo journalctl -u icnd.service --no-pager -n 200" || true
    exit 9
fi
log "/v1/health returned 200."

# ---------- --demo add-on: drive the member loop from the host ----------
if [ "$DEMO" = 1 ]; then
    command -v jq >/dev/null 2>&1 || { err "--demo requires jq on the host"; exit 10; }

    PXH="http://127.0.0.1:${PROXY_FWD_PORT}"
    log "[demo] Verifying the restricted proxy serves the member shell from the HOST (stranger path)..."
    SHELL_DEADLINE=$(( $(date +%s) + 60 ))
    SHELL_OK=0
    while [ "$(date +%s)" -lt "$SHELL_DEADLINE" ]; do
        if curl -sf -m 5 "$PXH/member-shell/index.html" >/dev/null 2>&1; then
            SHELL_OK=1
            break
        fi
        sleep 3
    done
    if [ "$SHELL_OK" -ne 1 ]; then
        err "[demo] the in-VM proxy never served the member shell on host port ${PROXY_FWD_PORT} (is the image built with ICN_APPLIANCE_DEMO_PROFILE=1 and nginx running?)"
        run_in_vm "sudo systemctl status nginx.service --no-pager" || true
        run_in_vm "sudo journalctl -u nginx.service --no-pager -n 50" || true
        exit 11
    fi
    curl -sf -m 5 "$PXH/pilot-ui/fixtures/icn-organizer-demo/standing.json" >/dev/null 2>&1 \
        || { err "[demo] fixture pack missing from the served payload"; exit 11; }
    [ "$(curl -s -o /dev/null -w '%{http_code}' -m 5 "$PXH/v1/health")" = "200" ] \
        || { err "[demo] /v1/health not reachable through the proxy"; exit 11; }
    [ "$(curl -s -o /dev/null -w '%{http_code}' -m 5 "$PXH/rehearsal-landing/")" = "200" ] \
        || { err "[demo] landing page not served through the proxy"; exit 11; }
    # The front door redirects must keep the browser on the forwarded origin
    # (host 127.0.0.1:PROXY_FWD_PORT): nginx's default absolute redirects would
    # name the guest port (:8088), which is not forwarded.
    for spec in "/ /rehearsal-landing/" "/rehearsal-landing /rehearsal-landing/"; do
        set -- $spec
        LOC="$(curl -s -o /dev/null -D - -m 5 "$PXH$1" | tr -d '\r' | awk 'tolower($1)=="location:"{print $2}')"
        case "$LOC" in
            "$2"|"$PXH$2") : ;;
            *) err "[demo] redirect from $1 has Location '$LOC' (expected '$2' on the forwarded origin)"; exit 11 ;;
        esac
    done
    log "[demo] proxy serves the member shell, landing page, fixture pack and /v1/health; front-door redirects keep the forwarded origin."

    # The gateway must be loopback-only in the VM, and no session endpoint may
    # listen at all (sessions come only from `sudo icn-demo-session-link`).
    VM_LISTEN="$(run_in_vm "ss -ltnH" 2>/dev/null | awk '{print $4}')"
    grep -qx '127.0.0.1:8080' <<<"$VM_LISTEN" \
        || { err "[demo] gateway is not listening on 127.0.0.1:8080 in the VM"; exit 11; }
    if grep -E ':8080$' <<<"$VM_LISTEN" | grep -qvx '127.0.0.1:8080'; then
        err "[demo] SECURITY: something listens on :8080 beyond 127.0.0.1 in the VM: $(grep -E ':8080$' <<<"$VM_LISTEN" | tr '\n' ' ')"
        exit 11
    fi
    if grep -qE ':8091$' <<<"$VM_LISTEN"; then
        err "[demo] SECURITY: a listener on :8091 exists in the VM (the removed demo-session endpoint?)"
        exit 11
    fi
    log "[demo] VM listeners ok: gateway only on 127.0.0.1:8080; no session endpoint."

    log "[demo] Seeding the demo loop in the VM (sudo icn-demo-seed --json)..."
    SEED_JSON="$(run_in_vm "sudo icn-demo-seed --json" 2>/dev/null)" || {
        err "[demo] icn-demo-seed failed."
        run_in_vm "sudo journalctl -u icnd.service --no-pager -n 100" || true
        exit 12
    }
    DEMO_JWT="$(jq -r '.jwt // empty' <<<"$SEED_JSON")"
    DEMO_ITEM="$(jq -r '.item_id // empty' <<<"$SEED_JSON")"
    DEMO_DOMAIN="$(jq -r '.domain // empty' <<<"$SEED_JSON")"
    DEMO_DID="$(jq -r '.did // empty' <<<"$SEED_JSON")"
    if [ -z "$DEMO_JWT" ] || [ -z "$DEMO_ITEM" ] || [ -z "$DEMO_DOMAIN" ] || [ -z "$DEMO_DID" ]; then
        # NEVER echo $SEED_JSON — it carries the browser session JWT. seed_incomplete_diag
        # reports which required fields are missing and whether the payload parsed
        # as JSON, without ever reproducing the JWT (see lib-seed-diag.sh).
        _missing=""
        [ -z "$DEMO_JWT" ]    && _missing="$_missing jwt"
        [ -z "$DEMO_ITEM" ]   && _missing="$_missing item_id"
        [ -z "$DEMO_DOMAIN" ] && _missing="$_missing domain"
        [ -z "$DEMO_DID" ]    && _missing="$_missing did"
        err "[demo] $(seed_incomplete_diag "$SEED_JSON" "$_missing")"
        exit 12
    fi
    # Fail closed if the standing bootstrap silently degraded — the standing
    # pane is step 1 of the demo, and the seed downgrades a failed bootstrap
    # to a warning that a happy-path check would never see.
    STANDING_NOTE="$(jq -r '.standing_note // empty' <<<"$SEED_JSON")"
    if [ "$STANDING_NOTE" != "bootstrap-standing: ok" ]; then
        err "[demo] standing bootstrap did not succeed: $STANDING_NOTE"
        exit 12
    fi
    log "[demo] seeded: item $DEMO_ITEM in $DEMO_DOMAIN for $DEMO_DID (standing bootstrap ok)"

    GWH="$PXH"
    AUTH="Authorization: Bearer $DEMO_JWT"

    # In-VM loopback call to the gateway (127.0.0.1:8080), for checks whose
    # meaning is the gateway's own answer, or for PUT, which the restricted
    # proxy does not forward. Prints the HTTP code only; never echoes the JWT.
    vm_http() { # method path jwt [json-body]
        local m="$1" p="$2" j="$3" b="${4:-}" bodyarg=""
        [ -n "$b" ] && bodyarg="-d '$b'"
        run_in_vm "curl -s -o /dev/null -w '%{http_code}' -m 10 -X $m -H 'Authorization: Bearer $j' -H 'Content-Type: application/json' $bodyarg 'http://127.0.0.1:8080$p'" 2>/dev/null
    }
    px_code() { curl -s -o /dev/null -w '%{http_code}' -m 10 "$@"; }
    # "<code> nginx" when nginx itself produced the response (its error page body
    # carries <center>nginx</center>), "<code> upstream" otherwise. A 400 from the
    # gateway must not satisfy a raw-URI guard assertion. (The Server header cannot
    # tell them apart: nginx replaces the upstream's Server header with its own.)
    px_nginx400() {
        local f="$WORK_DIR/px-body" c
        c="$(curl -s -o "$f" -w '%{http_code}' -m 10 "$@")"
        if grep -q '<center>nginx' "$f" 2>/dev/null; then echo "$c nginx"; else echo "$c upstream"; fi
    }
    # Hand-written HTTP/1.1 request to the proxy (lets a raw '#' through); same
    # "<code> nginx|upstream" output. Sends only an Authorization-free request.
    raw_req() { # method target
        python3 -I -c '
import socket, sys
port, m, t = int(sys.argv[1]), sys.argv[2], sys.argv[3]
b = b"{}" if m in ("POST", "PUT") else b""
s = socket.create_connection(("127.0.0.1", port), timeout=10)
s.sendall(("%s %s HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: %d\r\n\r\n" % (m, t, len(b))).encode() + b)
d = b""
while True:
    x = s.recv(65536)
    if not x: break
    d += x
code = d.split(b"\r\n", 1)[0].split(b" ")[1].decode() if d else "000"
print(code, "nginx" if b"<center>nginx" in d else "upstream")' "$PROXY_FWD_PORT" "$1" "$2" 2>/dev/null || echo "000 error"
    }

    # Same-origin: the browser loads the shell from the proxy origin and calls
    # the API on that origin; it still sends Origin on POST. The gateway's dev
    # CORS config must accept both loopback spellings of the forwarded port.
    for ORIGIN in "http://localhost:${PROXY_FWD_PORT}" "http://127.0.0.1:${PROXY_FWD_PORT}"; do
        OC="$(px_code -X POST -H "Origin: ${ORIGIN}" -H 'Content-Type: application/json' \
            -d "{\"did\":\"$DEMO_DID\"}" "$PXH/v1/auth/challenge")"
        [ "$OC" = "200" ] || {
            err "[demo] POST /v1/auth/challenge with Origin ${ORIGIN} got HTTP $OC through the proxy (expected 200)."
            err "[demo] the demo image allowlists localhost/127.0.0.1:18080; use that port or extend ICN_CORS_ORIGINS in the image's icnd drop-in."
            exit 11
        }
    done
    log "[demo] same-origin POST with both loopback Origin spellings accepted (key-based sign-in reachable)."

    # Restricted-surface negatives, with a VALID session, through the proxy.
    log "[demo] restricted surface: dev/admin/bootstrap/entities refused at the proxy..."
    for spec in "POST /v1/commons/dev/bootstrap-standing 404" "POST /v1/dev/demo/session 404" \
                "GET /v1/dev/demo/status 404" "GET /v1/metrics 404" "GET /v1/sdis/health 404" \
                "GET /v1/entities/probe-nonexistent-entity 404" "GET /v1/healthz 404"; do
        set -- $spec
        C="$(px_code -X "$1" -H "$AUTH" -H 'Content-Type: application/json' -d "{\"jurisdiction_id\":\"$DEMO_DOMAIN\"}" "$PXH$2")"
        [ "$C" = "$3" ] || { err "[demo] SECURITY: proxy $1 $2 got HTTP $C (expected $3)"; exit 16; }
    done
    # Raw-URI guard (400 before any location): encoded and doubled-slash forms,
    # interior dot-segments, and TRAILING dot-segments both at the end of the
    # request URI and directly before a query string (`/..?`, `/.?`).
    for trick in "/v1/gov/../commons/dev/bootstrap-standing" "/v1/gov/%2e%2e/commons/dev/bootstrap-standing" \
                 "//v1/commons/dev/bootstrap-standing" "/v1/gov/./domains" "/v1/gov%2fdomains" \
                 "/v1/gov/domains/$DEMO_DOMAIN/.." "/v1/gov/domains/$DEMO_DOMAIN/." \
                 "/v1/gov/domains/$DEMO_DOMAIN/..?q=1" "/v1/gov/domains/$DEMO_DOMAIN/.?q=1" \
                 "/v1/gov/domains/$DEMO_DOMAIN/action-items/x/status/..?" "/v1/gov/..?"; do
        C="$(px_nginx400 --path-as-is -X POST -H "$AUTH" -H 'Content-Type: application/json' -d '{}' "$PXH$trick")"
        [ "$C" = "400 nginx" ] || { err "[demo] SECURITY: proxy raw-URI $trick got '$C' (expected nginx's own 400)"; exit 16; }
    done
    # A raw '#' in the request-target (curl and browsers never send one): hand-written
    # request lines, so a dot-segment ending at '#' is exercised too.
    for raw in "PUT /v1/gov/domains/$DEMO_DOMAIN/..#" "GET /v1/gov/domains/$DEMO_DOMAIN/.#x" \
               "POST /v1/gov/domains/$DEMO_DOMAIN/..#frag" "GET /v1/gov/domains/$DEMO_DOMAIN#x"; do
        set -- $raw
        C="$(raw_req "$1" "$2")"
        [ "$C" = "400 nginx" ] || { err "[demo] SECURITY: raw request '$raw' got '$C' (expected nginx's own 400)"; exit 16; }
    done
    # /v1/health is GET (and HEAD) only.
    C="$(px_code -X POST -H 'Content-Type: application/json' -d '{}' "$PXH/v1/health")"
    [ "$C" = "403" ] || { err "[demo] proxy POST /v1/health got HTTP $C (expected 403: GET only)"; exit 16; }
    C="$(px_code -X DELETE -H "$AUTH" "$PXH/v1/gov/domains/$DEMO_DOMAIN")"
    [ "$C" = "403" ] || { err "[demo] proxy DELETE on /v1/gov got HTTP $C (expected 403)"; exit 16; }
    C="$(px_code -X PUT -H "$AUTH" -H 'Content-Type: application/json' -d '{}' "$PXH/v1/gov/domains/$DEMO_DOMAIN")"
    [ "$C" = "403" ] || { err "[demo] proxy PUT on a non-allowlisted /v1/gov path got HTTP $C (expected 403)"; exit 16; }
    C="$(px_code -X PUT -H "$AUTH" -H 'Content-Type: application/json' -d '{}' "$PXH/v1/commons/dev/bootstrap-standing")"
    [ "$C" = "404" ] || { err "[demo] proxy PUT on /v1/commons/dev got HTTP $C (expected 404)"; exit 16; }
    # Inside the VM, on loopback, the dev bootstrap IS mounted (that is how the
    # seed got standing): the same request the proxy refused succeeds locally.
    C="$(vm_http POST /v1/commons/dev/bootstrap-standing "$DEMO_JWT" "{\"jurisdiction_id\":\"$DEMO_DOMAIN\"}")"
    [ "$C" = "200" ] || { err "[demo] in-VM loopback bootstrap got HTTP $C (expected 200: mounted on loopback with the dev gates)"; exit 16; }
    log "[demo] restricted surface holds (404/400/403 at the proxy; loopback bootstrap 200 in the VM)."

    log "[demo] 1/4 standing (host-side GET /v1/gov/me/standing)..."
    curl -sf -m 10 -H "$AUTH" "$GWH/v1/gov/me/standing" | jq -e '.did' >/dev/null \
        || { err "[demo] standing fetch failed"; exit 13; }

    log "[demo] 2/4 action card visible (GET /v1/gov/me/action-cards)..."
    CARDS="$(curl -sf -m 10 -H "$AUTH" "$GWH/v1/gov/me/action-cards")" \
        || { err "[demo] action-cards fetch failed"; exit 13; }
    N_BEFORE="$(jq --arg id "$DEMO_ITEM" '[.cards[]? | select(.source_id==$id)] | length' <<<"$CARDS")"
    [ "$N_BEFORE" = "1" ] || { err "[demo] expected 1 open card for $DEMO_ITEM, found $N_BEFORE"; exit 13; }

    log "[demo] 3/4 discharge (PUT .../status {\"status\":\"completed\"} — the member-shell's documented call)..."
    # Through the proxy: PUT is allowed on exactly this status route (and the
    # rehearsal pending-publish edit route); no loopback fallback.
    C="$(px_code -X PUT -H "$AUTH" -H 'Content-Type: application/json' -d '{"status":"completed"}' \
        "$GWH/v1/gov/domains/$DEMO_DOMAIN/action-items/$DEMO_ITEM/status")"
    case "$C" in 2??) : ;; *) err "[demo] completion PUT through the proxy got HTTP $C (expected 2xx)"; exit 13 ;; esac

    log "[demo] 4/4 receipt (GET completion-receipt + binding check)..."
    RECEIPT="$(curl -sf -m 10 -H "$AUTH" \
        "$GWH/v1/gov/domains/$DEMO_DOMAIN/action-items/$DEMO_ITEM/completion-receipt")" \
        || { err "[demo] receipt fetch failed"; exit 13; }
    jq -e --arg id "$DEMO_ITEM" --arg dom "$DEMO_DOMAIN" --arg did "$DEMO_DID" \
        '(.record_hash | type == "array" and length == 32 and all(.[]; type == "number" and . >= 0 and . <= 255))
         and .item_id == $id and .domain_id == $dom and .actor_did == $did
         and .transition == "completed"' <<<"$RECEIPT" >/dev/null \
        || { err "[demo] receipt failed the binding check: $RECEIPT"; exit 13; }

    N_AFTER="$(curl -sf -m 10 -H "$AUTH" "$GWH/v1/gov/me/action-cards" \
        | jq --arg id "$DEMO_ITEM" '[.cards[]? | select(.source_id==$id)] | length')"
    [ "$N_AFTER" = "0" ] || { err "[demo] card did not clear after completion"; exit 13; }
    log "[demo] loop complete: standing -> card -> discharge -> receipt -> card cleared."

    # ---------- least-privilege negative (issue #2396 hardening) ----------
    # The browser session JWT is scoped to governance:read + the action-item
    # completion class ONLY. Prove it cannot reach entity/administrative routes:
    # GET /v1/entities/{id} guards on entity:read as its FIRST line (before any
    # lookup), which the browser JWT does not carry — so it MUST return 403,
    # not 200/404. This is the runtime counterpart to the deterministic scope-
    # boundary unit test in icn-http-kit (auth.rs).
    log "[demo] least-privilege: browser JWT must be denied entity routes (entity:read)..."
    # In the VM over loopback: the proxy already 404s /v1/entities/*, so the
    # gateway's own 403 is only observable on the loopback listener.
    LP_CODE="$(vm_http GET /v1/entities/probe-nonexistent-entity "$DEMO_JWT")"
    if [ "$LP_CODE" != "403" ]; then
        err "[demo] SECURITY: browser JWT got HTTP $LP_CODE (expected 403) on GET /v1/entities/{id} — the browser credential must not reach entity/admin routes"
        exit 14
    fi
    log "[demo] least-privilege OK: browser JWT 403'd on the entity route (no entity:read)."

    # ---------- rehearsal organizer->member loop (#2406/#2407/#2408) ----------
    # The current-main walkthrough (#2398): the assembled image must complete
    # the organizer review->confirm->action-item->member-completion loop over
    # the SAME forwarded gateway port a browser would use, with the digest and
    # capability negatives that make it evidence rather than a happy path.
    # Role JWTs come from `icn-demo-seed --session` over SSH (there is no
    # browser-reachable session endpoint at all).
    # Failures in this section exit 15. JWT-bearing seed JSON is NEVER echoed
    # (same seed_incomplete_diag discipline as the member loop above).
    log "[demo] rehearsal 1/8: organizer session (sudo icn-demo-seed --session organizer --json)..."
    ORG_SEED_JSON="$(run_in_vm "sudo icn-demo-seed --session organizer --json" 2>/dev/null)" || {
        err "[demo] rehearsal organizer seed failed."
        run_in_vm "sudo journalctl -u icnd.service --no-pager -n 100" || true
        exit 15
    }
    ORG_JWT="$(jq -r '.jwt // empty' <<<"$ORG_SEED_JSON")"
    ORG_DOMAIN="$(jq -r '.domain // empty' <<<"$ORG_SEED_JSON")"
    ORG_ROLE="$(jq -r '.role // empty' <<<"$ORG_SEED_JSON")"
    if [ -z "$ORG_JWT" ] || [ -z "$ORG_DOMAIN" ] || [ "$ORG_ROLE" != "organizer" ]; then
        _missing=""
        [ -z "$ORG_JWT" ]    && _missing="$_missing jwt"
        [ -z "$ORG_DOMAIN" ] && _missing="$_missing domain"
        [ "$ORG_ROLE" != "organizer" ] && _missing="$_missing role=organizer"
        err "[demo] $(seed_incomplete_diag "$ORG_SEED_JSON" "$_missing")"
        exit 15
    fi
    ORG_STANDING_NOTE="$(jq -r '.standing_note // empty' <<<"$ORG_SEED_JSON")"
    if [ "$ORG_STANDING_NOTE" != "bootstrap-standing: ok" ]; then
        err "[demo] rehearsal organizer seed standing bootstrap did not succeed: $ORG_STANDING_NOTE"
        exit 15
    fi

    log "[demo] rehearsal 2/8: member session (sudo icn-demo-seed --session member --json)..."
    MEM_SEED_JSON="$(run_in_vm "sudo icn-demo-seed --session member --json" 2>/dev/null)" || {
        err "[demo] rehearsal member seed failed."
        run_in_vm "sudo journalctl -u icnd.service --no-pager -n 100" || true
        exit 15
    }
    MEM_JWT="$(jq -r '.jwt // empty' <<<"$MEM_SEED_JSON")"
    MEM_DID="$(jq -r '.did // empty' <<<"$MEM_SEED_JSON")"
    MEM_ROLE="$(jq -r '.role // empty' <<<"$MEM_SEED_JSON")"
    MEM_DOMAIN="$(jq -r '.domain // empty' <<<"$MEM_SEED_JSON")"
    if [ -z "$MEM_JWT" ] || [ -z "$MEM_DID" ] || [ "$MEM_ROLE" != "member" ]; then
        _missing=""
        [ -z "$MEM_JWT" ] && _missing="$_missing jwt"
        [ -z "$MEM_DID" ] && _missing="$_missing did"
        [ "$MEM_ROLE" != "member" ] && _missing="$_missing role=member"
        err "[demo] $(seed_incomplete_diag "$MEM_SEED_JSON" "$_missing")"
        exit 15
    fi
    # Both role sessions must be scoped to the SAME rehearsal domain — fail
    # closed before any gateway call rather than surfacing as a confusing
    # 403/404 (or acting on a different domain's item) later.
    if [ "$MEM_DOMAIN" != "$ORG_DOMAIN" ]; then
        err "[demo] rehearsal seed domain mismatch: organizer=$ORG_DOMAIN member=$MEM_DOMAIN"
        exit 15
    fi
    ORG_AUTH="Authorization: Bearer $ORG_JWT"
    MEM_AUTH="Authorization: Bearer $MEM_JWT"
    REH="$GWH/v1/gov/domains/$ORG_DOMAIN/rehearsal"

    log "[demo] rehearsal 3/8: organizer lists pending-publish rows..."
    REH_ROWS="$(curl -sf -m 10 -H "$ORG_AUTH" "$REH/pending-publish")" \
        || { err "[demo] rehearsal pending-publish list failed (is the image's icnd running with ICN_GOVERNANCE_BUILD_MODE=rehearsal?)"; exit 15; }
    REH_ROW="$(jq -r '[.rows[]? | select(.kind=="action_item")][0].id // empty' <<<"$REH_ROWS")"
    [ -n "$REH_ROW" ] || { err "[demo] no action_item row in the rehearsal workspace"; exit 15; }
    N_EXEC_ROWS="$(jq '[.rows[]? | select(.kind=="action_item")] | length' <<<"$REH_ROWS")"
    [ "$N_EXEC_ROWS" = "1" ] || { err "[demo] expected exactly 1 action_item row, found $N_EXEC_ROWS"; exit 15; }

    # The second narrow PUT route: the organizer's pending-publish edit
    # (shell.js orgRowPath(rowId), GET row detail + PUT edit) through the proxy.
    # Done before review: an edit always demands fresh review.
    log "[demo] rehearsal 3b/8: organizer row detail (GET) + edit (PUT) through the proxy..."
    C="$(px_code -H "$ORG_AUTH" "$REH/pending-publish/$REH_ROW")"
    [ "$C" = "200" ] || { err "[demo] organizer row detail GET through the proxy got HTTP $C (expected 200)"; exit 15; }
    C="$(px_code -X PUT -H "$ORG_AUTH" -H 'Content-Type: application/json' \
        -d '{"plain_summary":"Smoke: organizer edit through the restricted proxy"}' "$REH/pending-publish/$REH_ROW")"
    case "$C" in 2??) : ;; *) err "[demo] organizer edit PUT through the proxy got HTTP $C (expected 2xx)"; exit 15 ;; esac

    # Capability negatives BEFORE the positive path: the loop is evidence of
    # separation only if the wrong role is denied on the same live surface.
    log "[demo] rehearsal 4/8: capability negatives (member!=review, organizer!=bind)..."
    NEG_CODE="$(curl -s -o /dev/null -w '%{http_code}' -m 10 -X POST -H "$MEM_AUTH" \
        -H 'Content-Type: application/json' -d '{"decision":"approve"}' \
        "$REH/pending-publish/$REH_ROW/review")"
    [ "$NEG_CODE" = "403" ] \
        || { err "[demo] SECURITY: member JWT got HTTP $NEG_CODE (expected 403) on organizer review"; exit 15; }
    NEG_CODE="$(curl -s -o /dev/null -w '%{http_code}' -m 10 -X POST -H "$ORG_AUTH" \
        -H 'Content-Type: application/json' \
        -d '{"label":"Example member (fictional)","did":"did:icn:zSmokeNegativeProbe"}' \
        "$REH/bindings")"
    [ "$NEG_CODE" = "403" ] \
        || { err "[demo] SECURITY: organizer JWT got HTTP $NEG_CODE (expected 403) on setup-only bindings route"; exit 15; }

    log "[demo] rehearsal 5/8: organizer approves + fetches digest-bound preview..."
    curl -sf -m 10 -X POST -H "$ORG_AUTH" -H 'Content-Type: application/json' \
        -d '{"decision":"approve"}' "$REH/pending-publish/$REH_ROW/review" \
        | jq -e '.decision_receipt.record_hash' >/dev/null \
        || { err "[demo] organizer review approve failed"; exit 15; }
    PREVIEW="$(curl -sf -m 10 -H "$ORG_AUTH" "$REH/pending-publish/$REH_ROW/preview")" \
        || { err "[demo] preview fetch failed"; exit 15; }
    PREVIEW_DIGEST="$(jq -r '.preview_digest // empty' <<<"$PREVIEW")"
    jq -e '.confirmable == true' <<<"$PREVIEW" >/dev/null \
        || { err "[demo] preview is not confirmable (approval or assignee binding missing)"; exit 15; }
    grep -qE '^[0-9a-f]{64}$' <<<"$PREVIEW_DIGEST" \
        || { err "[demo] preview_digest is not 64-hex"; exit 15; }

    log "[demo] rehearsal 6/8: WRONG digest must be rejected, right digest must confirm..."
    if [ "${PREVIEW_DIGEST%a}" != "$PREVIEW_DIGEST" ]; then
        WRONG_DIGEST="${PREVIEW_DIGEST%a}b"
    else
        WRONG_DIGEST="${PREVIEW_DIGEST%?}a"
    fi
    NEG_CODE="$(curl -s -o /dev/null -w '%{http_code}' -m 10 -X POST -H "$ORG_AUTH" \
        -H 'Content-Type: application/json' -d "{\"preview_digest\":\"$WRONG_DIGEST\"}" \
        "$REH/pending-publish/$REH_ROW/confirm")"
    [ "$NEG_CODE" = "409" ] \
        || { err "[demo] SECURITY: wrong preview digest got HTTP $NEG_CODE (expected 409) on confirm"; exit 15; }
    CONFIRM_BODY_FILE="$WORK_DIR/rehearsal-confirm.json"
    CONFIRM_CODE="$(curl -s -o "$CONFIRM_BODY_FILE" -w '%{http_code}' -m 20 -X POST -H "$ORG_AUTH" \
        -H 'Content-Type: application/json' -d "{\"preview_digest\":\"$PREVIEW_DIGEST\"}" \
        "$REH/pending-publish/$REH_ROW/confirm")"
    # Fresh overlay boot => first execution => 201 (200/idempotent would mean
    # this "fresh" VM already ran a confirm, which a smoke must not excuse).
    [ "$CONFIRM_CODE" = "201" ] \
        || { err "[demo] digest-bound confirm got HTTP $CONFIRM_CODE (expected 201 on a fresh image)"; exit 15; }
    REH_ITEM="$(jq -r '.action_item_id // empty' "$CONFIRM_BODY_FILE")"
    [ -n "$REH_ITEM" ] || { err "[demo] confirm response carried no action_item_id"; exit 15; }
    jq -e '(.plan_record_hash | test("^[0-9a-f]{64}$")) and (.application_record_hash | test("^[0-9a-f]{64}$"))' \
        "$CONFIRM_BODY_FILE" >/dev/null \
        || { err "[demo] confirm response missing ladder record hashes"; exit 15; }

    log "[demo] rehearsal 7/8: organizer cannot complete; assigned member completes + receipt binds..."
    NEG_CODE="$(px_code -X PUT -H "$ORG_AUTH" -H 'Content-Type: application/json' -d '{"status":"completed"}' \
        "$GWH/v1/gov/domains/$ORG_DOMAIN/action-items/$REH_ITEM/status")"
    [ "$NEG_CODE" = "403" ] \
        || { err "[demo] SECURITY: organizer JWT got HTTP $NEG_CODE (expected 403) on member completion"; exit 15; }
    N_CARDS="$(curl -sf -m 10 -H "$MEM_AUTH" "$GWH/v1/gov/me/action-cards" \
        | jq --arg id "$REH_ITEM" '[.cards[]? | select(.source_id==$id)] | length')"
    [ "$N_CARDS" = "1" ] \
        || { err "[demo] confirmed rehearsal item not visible as the member's action card (found $N_CARDS)"; exit 15; }
    C="$(px_code -X PUT -H "$MEM_AUTH" -H 'Content-Type: application/json' -d '{"status":"completed"}' \
        "$GWH/v1/gov/domains/$ORG_DOMAIN/action-items/$REH_ITEM/status")"
    case "$C" in 2??) : ;; *) err "[demo] member completion PUT through the proxy got HTTP $C (expected 2xx)"; exit 15 ;; esac
    REH_RECEIPT="$(curl -sf -m 10 -H "$MEM_AUTH" \
        "$GWH/v1/gov/domains/$ORG_DOMAIN/action-items/$REH_ITEM/completion-receipt")" \
        || { err "[demo] rehearsal completion-receipt fetch failed"; exit 15; }
    jq -e --arg id "$REH_ITEM" --arg dom "$ORG_DOMAIN" --arg did "$MEM_DID" \
        '(.record_hash | type == "array" and length == 32 and all(.[]; type == "number" and . >= 0 and . <= 255))
         and .item_id == $id and .domain_id == $dom and .actor_did == $did
         and .transition == "completed"' <<<"$REH_RECEIPT" >/dev/null \
        || { err "[demo] rehearsal completion receipt failed the binding check"; exit 15; }

    log "[demo] rehearsal 8/8: in-VM steward verifier (sudo icn-demo-verify --rehearsal)..."
    if ! run_in_vm "sudo icn-demo-verify --rehearsal" >/dev/null 2>&1; then
        err "[demo] icn-demo-verify --rehearsal FAILED on the VM (receipt ladder / evidence export / negative matrix)."
        run_in_vm "sudo icn-demo-verify --rehearsal" 2>&1 | tail -n 20 || true
        exit 15
    fi
    log "[demo] rehearsal loop complete: review -> digest confirm -> action item -> member receipt (+ negatives, + steward verify)."

    # ---------- operator session link (the only session path) ----------
    log "[demo] operator session link: sudo icn-demo-session-link --json (member, organizer)..."
    for ROLE_ARG in "" "--role organizer"; do
        LINK_JSON="$(run_in_vm "sudo icn-demo-session-link $ROLE_ARG --json --port ${PROXY_FWD_PORT}" 2>/dev/null)" \
            || { err "[demo] icn-demo-session-link $ROLE_ARG failed in the VM"; exit 17; }
        LINK_URL="$(jq -r '.url // empty' <<<"$LINK_JSON")"
        LINK_JWT="$(jq -r '.jwt // empty' <<<"$LINK_JSON")"
        case "$ROLE_ARG" in
            "") WANT_URL="http://localhost:${PROXY_FWD_PORT}/member-shell/?mode=live&demo=launcher" ;;
            *)  WANT_URL="http://localhost:${PROXY_FWD_PORT}/member-shell/?mode=live&demo=launcher&surface=organizer" ;;
        esac
        [ "$LINK_URL" = "$WANT_URL" ] || { err "[demo] session link URL '$LINK_URL' != '$WANT_URL'"; exit 17; }
        case "$LINK_URL" in *eyJ*|*"$LINK_JWT"*) err "[demo] SECURITY: credential found in the session link URL"; exit 17 ;; esac
        [ -n "$LINK_JWT" ] || { err "[demo] session link printed no credential"; exit 17; }
        C="$(px_code -H "Authorization: Bearer $LINK_JWT" "$PXH/v1/gov/me/standing")"
        [ "$C" = "200" ] || { err "[demo] session-link credential got HTTP $C on GET /v1/gov/me/standing via the proxy"; exit 17; }
        [ "$(curl -s -o /dev/null -w '%{http_code}' -m 5 "${LINK_URL/localhost/127.0.0.1}")" = "200" ] \
            || { err "[demo] session link page not served through the proxy"; exit 17; }
    done
    log "[demo] operator session links ok (credential not in URL; works through the proxy)."

    # Member-only walkthrough (DEMO_QUICKSTART): `icn-demo-session-link --example`
    # must leave the member an open card to complete, with no organizer step.
    log "[demo] member-only walkthrough: sudo icn-demo-session-link --example --json..."
    EX_JSON="$(run_in_vm "sudo icn-demo-session-link --example --json --port ${PROXY_FWD_PORT}" 2>/dev/null)" \
        || { err "[demo] icn-demo-session-link --example failed in the VM"; exit 17; }
    EX_JWT="$(jq -r '.jwt // empty' <<<"$EX_JSON")"
    EX_ITEM="$(jq -r '.item_id // empty' <<<"$EX_JSON")"
    EX_DOMAIN="$(jq -r '.domain // empty' <<<"$EX_JSON")"
    [ -n "$EX_JWT" ] && [ -n "$EX_ITEM" ] && [ -n "$EX_DOMAIN" ] \
        || { err "[demo] --example returned no credential/item_id/domain"; exit 17; }
    N_EX="$(curl -sf -m 10 -H "Authorization: Bearer $EX_JWT" "$PXH/v1/gov/me/action-cards" \
        | jq --arg id "$EX_ITEM" '[.cards[]? | select(.source_id==$id)] | length')"
    [ "$N_EX" = "1" ] || { err "[demo] member-only walkthrough: expected 1 open card for $EX_ITEM, found $N_EX"; exit 17; }
    C="$(px_code -X PUT -H "Authorization: Bearer $EX_JWT" -H 'Content-Type: application/json' -d '{"status":"completed"}' \
        "$PXH/v1/gov/domains/$EX_DOMAIN/action-items/$EX_ITEM/status")"
    case "$C" in 2??) : ;; *) err "[demo] member-only walkthrough completion through the proxy got HTTP $C"; exit 17 ;; esac
    log "[demo] member-only walkthrough ok: --example card visible and completed through the proxy."

    # ---------- outbound-isolation canary (restricted runs only) ----------
    if [ "$ALLOW_OUTBOUND" != "1" ]; then
        log "[demo] outbound-isolation canary: guest must NOT reach a host listener..."
        # 10.0.2.2 is the QEMU user-net (slirp) alias for the host. Without
        # restrict=on a guest can open TCP connections to it; with restrict=on
        # the QEMU-documented isolation must drop them. The listener is
        # started by THIS script and verified reachable host-side first, so a
        # guest-side connection failure is attributable to the isolation, not
        # to a dead listener — and no public internet host is involved, so an
        # offline runner cannot produce a false pass.
        # Serve a dedicated directory containing only a per-run marker file, and
        # validate the exact marker content — so a pre-existing squatter on the
        # port (or a python that failed to bind) can never stand in as the
        # control. The spawned PID is also re-checked AFTER the guest probe:
        # a server that died mid-window would make "guest could not connect"
        # unattributable, so that case fails closed instead of passing.
        CANARY_DIR="$WORK_DIR/canary"
        CANARY_MARKER="icn-canary-$$-$(date +%s)"
        mkdir -p "$CANARY_DIR"
        printf '%s' "$CANARY_MARKER" > "$CANARY_DIR/canary-marker.txt"
        ( cd "$CANARY_DIR" && exec python3 -m http.server "$CANARY_PORT" --bind 127.0.0.1 ) >/dev/null 2>&1 &
        CANARY_PID=$!
        CANARY_UP=0
        for _ in 1 2 3 4 5; do
            if [ "$(curl -sf -m 2 "http://127.0.0.1:${CANARY_PORT}/canary-marker.txt" 2>/dev/null)" = "$CANARY_MARKER" ]; then
                CANARY_UP=1
                break
            fi
            sleep 1
        done
        if [ "$CANARY_UP" -ne 1 ] || ! kill -0 "$CANARY_PID" 2>/dev/null; then
            err "[demo] canary listener did not serve this run's marker on 127.0.0.1:${CANARY_PORT}"
            err "[demo] (port in use by another process, or the listener failed to start)."
            err "[demo] Set ICN_APPLIANCE_CANARY_PORT to a free host port and re-run."
            exit 14
        fi
        # The remote command always emits a sentinel when it actually ran, so
        # an SSH/transport failure (no sentinel) is distinguishable from
        # blocked guest traffic (BLOCKED) and cannot masquerade as isolation.
        CANARY_PROBE="$(run_in_vm "curl -s -o /dev/null -m 4 http://10.0.2.2:${CANARY_PORT}/canary-marker.txt && echo CANARY_REACHED || echo CANARY_BLOCKED" 2>/dev/null || true)"
        case "$CANARY_PROBE" in
            *CANARY_REACHED*)
                err "[demo] FAIL-OPEN: the guest REACHED the host canary listener."
                err "[demo] Guest-initiated outbound is not blocked (restrict=on ineffective?)."
                exit 14
                ;;
            *CANARY_BLOCKED*)
                : # probe ran in the guest and the connection was blocked — the desired outcome
                ;;
            *)
                err "[demo] canary probe could not RUN in the guest (SSH failed; no sentinel returned)."
                err "[demo] The connection failure cannot be attributed to isolation — failing closed."
                exit 14
                ;;
        esac
        if ! kill -0 "$CANARY_PID" 2>/dev/null; then
            err "[demo] canary listener died during the probe window — the guest's"
            err "[demo] connection failure cannot be attributed to isolation. Re-run."
            exit 14
        fi
        kill "$CANARY_PID" 2>/dev/null || true
        CANARY_PID=""
        log "[demo] outbound-isolation canary held: per-run marker served to the host, unreachable from the guest, listener alive throughout."
    else
        warn "[demo] outbound isolation OVERRIDDEN (ICN_APPLIANCE_ALLOW_OUTBOUND=1) — canary probe SKIPPED; the guest may reach external networks."
    fi
fi

cat <<EOF_PASS
[appliance-smoke] PASS
  image:   $ICN_APPLIANCE_IMAGE
  ssh:     ${SSH_USER}@127.0.0.1:${SSH_PORT}
  health:  http://127.0.0.1:${HEALTH_PORT}/v1/health (via SSH-in-VM)
  budget:  ${VM_TIMEOUT}s wall, used $(( $(date +%s) - HEALTH_DEADLINE + 60 ))s past start of health wait

NOTE: PASS means the local dev image boots and icnd is healthy. It does
NOT mean the appliance is production, signed, or fit for partner federation.
EOF_PASS

if [ "$DEMO" = 1 ]; then
    cat <<EOF_DEMO
[appliance-smoke] DEMO PASS
  proxy:    http://127.0.0.1:${PROXY_FWD_PORT}/ (host-forwarded to the VM's restricted proxy :${PROXY_GUEST_PORT})
  gateway:  127.0.0.1:8080 inside the VM only (not forwarded)
  surface:  dev/bootstrap/admin/entities 404, raw-URI 400, other PUT/DELETE 403 at the proxy
  loop:     standing -> action card -> discharge (PUT via proxy) -> receipt
  rehearsal: review -> digest confirm -> action item -> member receipt
            (+ wrong-digest 409, role negatives, in-VM steward verify)
  outbound: $( [ "$ALLOW_OUTBOUND" != "1" ] \
      && echo "BLOCKED (restrict=on; in-guest canary probe held)" \
      || echo "ALLOWED (ICN_APPLIANCE_ALLOW_OUTBOUND=1; canary skipped)" )

NOTE: DEMO PASS means the member loop AND the rehearsal organizer->member
loop work end-to-end on this image from a clean boot, through the same
restricted proxy a stranger's browser would use. HTTP-contract coverage:
the browser surface itself is rendered by a human or a Playwright witness,
not by this smoke. Fictional fixture institution, dev gates, test posture —
NOT production, NOT a pilot, NOT federation.
EOF_DEMO
fi
