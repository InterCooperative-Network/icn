# Migration: explicit compute provider consent (`compute.accept_tasks`)

**Applies to:** every node. **Default:** `false`. **Not automatic:** no installation is opted in
by an upgrade.

## What changed

Before this change a node whose trust score reached the execution threshold (0.3) claimed and
executed tasks submitted by other participants, with no setting that said the operator had agreed
to provide compute. Trust, membership and being on the network were treated as if they were consent.

Now a node claims or executes a peer's task only when its configuration says so:

```toml
[compute]
accept_tasks = true
```

With the key absent or `false`, the node does not claim or execute a peer task, does not answer
placement requests, does not accept a migrated actor or a federated task, and does not advertise
capacity. It may still submit tasks to consenting providers, and **a task submitted by the node's
own identity still runs locally**: that is the resource owner's own work, not provision to another
participant. A task submitted by any other identity, including a member or device using this node,
is provision and needs consent. This holds for organization-operated nodes exactly as for any other.

## Who needs to do something

| Situation | Action |
| --- | --- |
| The node only submits tasks and some other node executes them | Nothing. |
| The node runs only tasks its own identity submitted | Nothing. |
| The node is expected to run tasks submitted by other identities (a single-node setup where users submit through the node, a demo, local development) | Set `accept_tasks = true` deliberately; without it those tasks stay pending. |
| The node is a deliberately provisioned compute provider | Set `accept_tasks = true` under `[compute]` in `icn.toml`, then restart `icnd`. |
| You are not sure whether you intended this node to host others' work | Leave it unset. Absence is the safe answer; set it later if you decide to provide. |

An upgrade must not set the key for you, and deployment templates in this repository do not.
Do not add it to a shared template or an image: consent belongs to the operator of each node.

## Checking a node (read-only)

Use Python 3.11 or newer from the repository root to read just the consent result.
Use the file intended for the node you administer. Keep the file private.

```sh
python3 scripts/check-provider-consent.py /path/to/icn.toml
```

- **ON** lets other identities use this node's resources, subject to scheduling and
  eligibility checks. This can increase CPU use and electricity costs. The setting applies
  across contexts and makes no promise of payment.
- **OFF** means this file leaves peer provision disabled. Choosing OFF does not prevent
  submitting work to other providers. The node's own identity retains its local exemption.
- **Unknown** means the file could not be read or parsed, or the setting had the wrong
  type. Resolve the problem before drawing a conclusion. Only a boolean is valid.

Exit 0 means the file setting was read (ON or OFF). Exit 2 means unknown. This checks
neither the full daemon configuration nor the state of a running node.

## Revoking consent

Set `accept_tasks = false` under `[compute]` or remove the key. Coordinate a restart of
`icnd` with the operator and verify the intended configuration was loaded. Until then,
the old setting may still be active. There is no live toggle. After the change takes
effect the node stops claiming new peer tasks. Check outstanding work and receipts
separately. Changing this flag does not establish cancellation or settlement.

## What this does not do

- It is node-wide. Consent scoped to one cooperative, community or household context, revocable on
  its own, is a separate later mechanism. Do not stretch `accept_tasks` to mean it.
- It does not decide which tasks a consenting node accepts. Trust thresholds, scheduling policy,
  region and capability checks still apply on top of consent.
- It is not an access-control boundary against a node's own operator: an operator who sets the key
  has consented, and who may submit tasks to that node remains governed by the existing gates.

## Known flows that rely on a node executing tasks

None of these set the key, and this change does not set it for them. Each needs an explicit,
visible decision by whoever runs it:

- `scripts/demo-single-node.sh`, `scripts/demo-flow-a.sh`: submit a task and treat a missing
  executor as a soft pass. Whether they are affected depends on whether the submitting identity is
  the node's own; the ones that submit as another identity will keep "passing" while no longer
  executing. Unverified here; check before relying on them.
- `demo/scripts/flow-5-compute.sh`: demonstrates execution through gossip loopback; it will
  stop doing so.
- Nodes initialised by `deploy/devnet/entrypoint.sh`, `deploy/install.sh` and the appliance
  first-boot script get no `[compute]` section from `icnd --init`.

## Inventorying current providers before adopting this change (read-only)

Do this for each deployment before this change reaches it, so the nodes that are intentionally
providers are opted in on purpose rather than discovered after they stop serving. Nothing here
changes a node.

- Configuration: search each node's config (or the ConfigMap / Secret-free config text it renders
  from) for a `[compute]` table and for `accept_tasks`. A node with neither is not opted in.
- Behaviour: on each running node's metrics endpoint, read `icn_compute_tasks_claimed_total` and
  `icn_compute_tasks_completed_total`. A non-zero claimed count means the node has claimed tasks
  since it started. The counter includes the node's own tasks, so a non-zero value is a lead to
  follow (who submitted them?), not proof that the node served others.
- Eligibility: any node whose trust score reached the execution threshold was eligible to serve
  peers before this change, whether or not anyone intended it.
- Decide per node: keep it a provider (set `accept_tasks = true` deliberately and record who
  authorized it) or leave it unset. Do not set it fleet-wide.

## What the owner exemption trusts, and what it does not

Provider consent (`compute.accept_tasks`, default false) gates everything that takes on a *peer's*
work: claiming and executing a peer task, answering placement requests, accepting federated
workloads and migrated actors, and advertising capacity. Each of these is an offer to or from another
participant, so none has an owner exemption. Only `on_task_submitted` lets a task whose submitter is
this node's own DID run without consent, because that is the node's own work.

The exemption is **not** evidence by itself. It is exactly as strong as whatever authenticated the
`submitter` field:

| Case | Who authenticated the submitter | Owner exemption |
|---|---|---|
| Local owner-authorized computation | The gateway/API layer: the JWT subject (a DID key-possession challenge) or the authenticated caller context | applies only when that authenticated principal is the node's own DID |
| Authenticated remote submission on behalf of the owner | Not modelled: a remote caller authenticates as its own DID | does not apply |
| Third-party consumption on this node | The same gateway path, as the third party's DID | does not apply; needs consent |
| Peer workload admission (gossip) | The signed gossip entry (entry author must equal the task submitter, #1342) | applies only to the node's own signature |
| Explicitly authorized provision | The operator, by setting `compute.accept_tasks = true` | not an exemption: consent |

Consequences to act on before adopting this change:

- A predictable gateway secret lets anyone mint a token naming the node's public DID. Gateway
  credential hardening (#3023 and the credential-delivery change) must reach a node first.
- An owner who works under a personal or household DID that differs from the node's DID is **not**
  exempt: the exemption names the node, not "whoever owns the machine". Letting a configured set of
  owner principals use their own node is a separate, deliberately unbuilt change (scoped, revocable
  provision authority); do not infer it from this one.
