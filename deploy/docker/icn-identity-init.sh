#!/bin/sh
# icn-identity-init — provision the node identity keystore BEFORE icnd starts.
#
# icnd reads its identity keystore (<data_dir>/identity.age) only at startup
# (icn/bins/icnd/src/main.rs, "Check for identity keystore"). A node started
# without one runs identity-less and has no governance authority; creating
# the keystore afterwards does nothing until icnd restarts. Run this as a
# one-shot step (compose service / init container) on the SAME volume icnd
# mounts, and start icnd only after it exits 0.
#
# Usage: icn-identity-init <data_dir>
#
# Passphrase: read by icnctl from ICN_KEYSTORE_PASSPHRASE (or legacy
# ICN_PASSPHRASE). It must be set AND non-empty, and icnd must receive the same
# value, or icnd cannot unlock the keystore. icnctl and icnd use
# ICN_KEYSTORE_PASSPHRASE whenever it is set, even when it is empty, and fall
# back to ICN_PASSPHRASE only when it is unset; this check follows the same
# precedence, so an empty ICN_KEYSTORE_PASSPHRASE is refused even when
# ICN_PASSPHRASE holds a value. An empty passphrase is refused before anything
# else, including for an existing keystore. The value is never printed.
#
# Idempotent: an existing non-empty keystore is kept, never overwritten, and
# verified (opened and unlocked with the passphrase via `icnctl id show`). A
# keystore is created only when none exists AND the data directory is otherwise
# empty (only `lost+found` may be present): a missing keystore on a volume that
# already holds node state is a lost identity, not uninitialized storage, and
# `icnctl id init` would mint a new DID under that state. Fails loudly (non-zero) when the
# keystore path is empty or not a regular file, when an existing keystore is
# corrupt, unreadable or the passphrase is wrong, and when no usable keystore
# results. It never replaces an identity that fails to load.
set -eu

DATA_DIR="${1:-}"
if [ -z "$DATA_DIR" ]; then
    echo "icn-identity-init: usage: icn-identity-init <data_dir>" >&2
    exit 64
fi
KEYSTORE="$DATA_DIR/identity.age"

# Resolve the passphrase variable icnctl and icnd will actually use.
if [ -n "${ICN_KEYSTORE_PASSPHRASE+set}" ]; then
    PASS_VAR=ICN_KEYSTORE_PASSPHRASE
    PASS_LEN=${#ICN_KEYSTORE_PASSPHRASE}
elif [ -n "${ICN_PASSPHRASE+set}" ]; then
    PASS_VAR=ICN_PASSPHRASE
    PASS_LEN=${#ICN_PASSPHRASE}
else
    echo "icn-identity-init: ICN_KEYSTORE_PASSPHRASE is not set; refusing." >&2
    echo "icn-identity-init: icnd needs the same passphrase non-interactively to unlock the keystore." >&2
    exit 1
fi
if [ "$PASS_LEN" -eq 0 ]; then
    echo "icn-identity-init: $PASS_VAR is set but empty; refusing. An empty passphrase does not protect the node identity." >&2
    if [ "$PASS_VAR" = ICN_KEYSTORE_PASSPHRASE ]; then
        echo "icn-identity-init: icnctl and icnd use ICN_KEYSTORE_PASSPHRASE whenever it is set (ICN_PASSPHRASE is not consulted)." >&2
    fi
    exit 1
fi

if [ -e "$KEYSTORE" ] && [ ! -f "$KEYSTORE" ]; then
    echo "icn-identity-init: $KEYSTORE exists but is not a regular file; refusing." >&2
    exit 1
fi

verify_keystore() {
    # icnctl's diagnostics are kept (they never contain the passphrase); its
    # stdout (the identity summary) is not needed here.
    if ! icnctl --data-dir "$DATA_DIR" id show </dev/null >/dev/null; then
        echo "icn-identity-init: $KEYSTORE cannot be opened or unlocked (corrupt, unreadable, or wrong passphrase); refusing. It is left untouched." >&2
        exit 1
    fi
}

if [ -s "$KEYSTORE" ]; then
    verify_keystore
    echo "icn-identity-init: identity keystore present at $KEYSTORE and unlocks; keeping it."
    exit 0
fi

if [ -e "$KEYSTORE" ]; then
    echo "icn-identity-init: $KEYSTORE is empty; refusing to overwrite. Inspect or remove it." >&2
    exit 1
fi

# Initialize only genuinely uninitialized storage.
if [ -d "$DATA_DIR" ]; then
    # A directory that cannot be listed cannot be shown to be empty: fail closed.
    if [ ! -r "$DATA_DIR" ] || [ ! -x "$DATA_DIR" ]; then
        echo "icn-identity-init: cannot list $DATA_DIR to confirm it is empty; refusing to create a node identity." >&2
        exit 1
    fi
    other=""
    for entry in "$DATA_DIR"/* "$DATA_DIR"/.[!.]* "$DATA_DIR"/..?*; do
        { [ -e "$entry" ] || [ -L "$entry" ]; } || continue
        [ "${entry##*/}" = "lost+found" ] && continue
        other=1
        break
    done
    if [ -n "$other" ]; then
        echo "icn-identity-init: no keystore at $KEYSTORE, but $DATA_DIR already holds node state; refusing to create a new node identity over it." >&2
        echo "icn-identity-init: restore the original identity.age (and its passphrase), or initialize a new node on empty storage." >&2
        exit 1
    fi
fi

echo "icn-identity-init: no keystore at $KEYSTORE; creating node identity on empty storage..."
mkdir -p "$DATA_DIR"
icnctl --data-dir "$DATA_DIR" id init </dev/null

if [ ! -s "$KEYSTORE" ]; then
    echo "icn-identity-init: icnctl id init exited 0 but $KEYSTORE is missing or empty." >&2
    exit 1
fi
verify_keystore
echo "icn-identity-init: identity keystore created at $KEYSTORE and unlocks."
