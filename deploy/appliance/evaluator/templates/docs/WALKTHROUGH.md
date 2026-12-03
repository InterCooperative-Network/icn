# Browser Walkthrough

## Goal

See what exists today in the browser, running against the local VM.

## Setup Path

```text
extract zip
   |
install host tools
   |
run setup-and-run
   |
verify checksums automatically
   |
VM starts automatically
   |
open browser URL printed by launcher
   |
run the session command printed by launcher
```

## Browser Path

```text
member shell
   |
paste session credential
   |
standing/action card
   |
complete (refused today; see Step 5)
   |
receipt
```

## Step 1: Start The VM

From the package root:

```bash
./setup-and-run.sh
```

On Debian/Ubuntu, this installs missing host tools, verifies the package, and
starts the VM. Wait until the terminal says:

```text
ICN demo VM is ready.
```

## Step 2: Open The Member Shell

Open:

```text
http://localhost:18080/member-shell/?mode=live&demo=launcher
```

The gateway address is already filled in with the page's own address.

## Step 3: Get A Session

Sessions are started by an operator inside the VM, never from the browser. In a
second terminal, run the session command the launcher printed (it ends in
`sudo icn-demo-session-link`). It prints the same link and, separately, a
short-lived session credential. Paste the credential into the page's
credential field and connect. The credential is never put in the link.

## Step 4: Inspect Standing And The Action Card

The page shows your fictional membership standing and one open action card.

## Step 5: Complete The Action (Known Limitation)

The intended click-through is:

```text
standing -> action card -> complete -> receipt
```

Today the completion step is **refused** in the browser (HTTP 403). The VM's
browser proxy forwards only `GET` and `POST` to the governance API, and
completing an action uses `PUT`. This is a known, open limitation pending a
maintainer decision; the browser flow does not currently reach the receipt.
What you can confirm in the browser is the session, standing and the action
card.

## What To Notice

- The browser UI is served from the VM.
- The gateway health check is from the VM.
- The demo is local and self-contained after download.
- The original image remains unchanged because the launcher uses a throwaway
  overlay.

## Stop

Press `Ctrl-C` in the launcher terminal.
