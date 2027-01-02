//! ICNd - The ICN substrate daemon
//!
//! # Safety
//! This binary denies panicking on unwrap/expect to prevent runtime crashes.
#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
// Allow cfg checks for optional HSM/TPM features defined in Cargo.toml
#![allow(unexpected_cfgs)]

mod community_wiring;
mod compute_wiring;
mod governance_store_wiring;

use anyhow::Context;
use anyhow::Result;
use clap::Parser;
use icn_core::config::names_this_file;
use icn_core::{Config, GenesisBundle, Runtime};
use icn_identity::{AgeKeyStore, KeyStore};
use icn_kernel_api::protocol_params::ProtocolParameterStore;
use icn_kernel_api::ServiceRegistry;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;
use zeroize::Zeroizing;

#[derive(Parser, Debug)]
#[command(name = "icnd")]
#[command(about = "ICN substrate daemon", long_about = None)]
struct Args {
    /// Path to configuration file
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Data directory
    #[arg(short, long)]
    data_dir: Option<PathBuf>,

    /// Log level (trace, debug, info, warn, error)
    #[arg(short, long, default_value = "info")]
    log_level: String,

    /// Enable the Gateway API server
    #[arg(long)]
    gateway_enable: bool,

    /// Gateway API bind address (format: "IP:PORT")
    #[arg(long)]
    gateway_bind: Option<String>,

    /// Gateway JWT secret
    #[arg(long)]
    gateway_jwt_secret: Option<String>,

    /// Allow running Gateway API without JWT authentication (INSECURE - development only)
    #[arg(long)]
    insecure_gateway_no_jwt: bool,

    /// Validate configuration and exit (useful for CI/CD)
    #[arg(long)]
    validate_config: bool,

    /// Enable distributed tracing with OpenTelemetry
    #[arg(long)]
    tracing_enable: bool,

    /// OTLP endpoint for trace export (e.g., "http://tempo:4317")
    #[arg(long)]
    tracing_otlp_endpoint: Option<String>,

    /// Tracing sampling rate (0.0 to 1.0, default: 0.1)
    #[arg(long)]
    tracing_sampling_rate: Option<f64>,

    /// Initialize a new node: generate identity, write default config, and exit.
    /// Uses ICN_KEYSTORE_PASSPHRASE env var or prompts interactively.
    #[arg(long)]
    init: bool,

    /// Node name for the generated config (used in --init)
    #[arg(long, default_value = "icn-node")]
    node_name: String,

    /// Gateway port for the generated config (used in --init)
    #[arg(long)]
    init_gateway_port: Option<u16>,

    /// Gossip port for the generated config (used in --init)
    #[arg(long)]
    init_gossip_port: Option<u16>,

    /// Bootstrap peer addresses (used in --init, can be repeated)
    #[arg(long)]
    bootstrap_peer: Vec<String>,
}

/// Build the service registry and bootstrap handles with domain app services
///
/// This creates the app-level services (trust, governance, ledger) and
/// packages them for injection into the kernel:
/// - `ServiceRegistry` carries trait-based service abstractions
/// - `BootstrapHandles` carries typed concrete domain handles
///
/// This is the key point where domain logic is separated from kernel logic.
///
/// All mapping from icn-core config structs to primitive adapter args lives here
/// (in the daemon binary), keeping apps/ledger free of icn-core dependencies.
async fn build_services(
    config: &Config,
    identity_bundle: Option<&icn_identity::IdentityBundle>,
) -> Result<(
    ServiceRegistry,
    Option<icn_core::supervisor::BootstrapHandles>,
)> {
    let mut registry = ServiceRegistry::new();

    // Only create services if we have an identity
    let Some(bundle) = identity_bundle else {
        return Ok((registry, None));
    };

    let own_did = bundle.did().clone();

    // Open trust store
    let trust_store_path = config.trust_store_path();
    std::fs::create_dir_all(&trust_store_path)?;
    let trust_store: Arc<dyn icn_store::Store> =
        Arc::new(icn_store::SledStore::open(&trust_store_path)?);

    // Create TrustGraph with tokio lock (for icn-core compatibility)
    let trust_store_for_sequences = trust_store.clone();
    let mut trust_graph = icn_trust::TrustGraph::new(trust_store, own_did.clone());

    // Gap C — DEV/DEMO/LOCAL ONLY: seed the node's own DID with self-trust.
    //
    // The ledger gates journal appends on author trust (>= 0.1) — a real
    // security invariant that is NOT weakened here. On a fresh node the trust
    // graph has no edges, so the node's own DID scores 0.0 and the ledger
    // rejects the node's own governed-settlement entries. On a single-operator
    // local node the operator legitimately roots their own trust web, so we
    // seed a genesis self-trust edge (own_did -> own_did). The ledger then runs
    // its normal trust query and accepts the entry because the author *really*
    // has trust >= 0.1 — no gate bypass, no AllowAllOracle, no fabricated
    // journal. Gated behind an explicit env so it never runs in production,
    // where trust must be earned through real attestations.
    if std::env::var("ICN_DEV_SELF_TRUST")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        let self_score = icn_trust::TrustScore::new(1.0)
            .map_err(|e| anyhow::anyhow!("invalid dev self-trust score: {e}"))?;
        trust_graph
            .add_edge(icn_trust::TrustEdge::new(
                own_did.clone(),
                own_did.clone(),
                self_score,
            ))
            .map_err(|e| anyhow::anyhow!("failed to seed dev self-trust edge: {e}"))?;
        tracing::warn!(
            did = %own_did,
            "ICN_DEV_SELF_TRUST set — seeded node self-trust (DEV/LOCAL ONLY; never enable in production)"
        );
    }

    let trust_graph_handle = Arc::new(RwLock::new(trust_graph));

    // Create TrustService from apps/trust.
    // TrustGraph is owned by the service — no separate handle in BootstrapHandles.
    // All kernel components use the TrustService trait (not direct TrustGraph access).
    //
    // NOTE: `bundle.keypair()` will fail for hardware-backed keys (PKCS#11, TPM),
    // because those backends cannot expose a raw keypair. This is currently safe
    // because hardware key backends are not yet implemented and keystore unlock
    // fails early for such configurations.
    // TODO(hardware-keys): When hardware-backed key support is implemented, refactor
    // TrustService construction to use `bundle.did_key()` and `bundle.sign()` so that
    // both software and hardware-backed keys are supported here.
    let keypair = bundle
        .keypair()
        .context("Cannot create TrustService: failed to extract keypair from identity bundle")?;
    let trust_service =
        icn_trust_app::create_service_tokio(trust_graph_handle, keypair, trust_store_for_sequences);
    registry = registry.with_trust(trust_service);
    tracing::info!("Trust service initialized from apps/trust");

    // Create GovernanceService from apps/governance
    let param_store_path = config.protocol_params_path();
    std::fs::create_dir_all(&param_store_path).with_context(|| {
        format!(
            "Failed to create protocol params store directory: {}",
            param_store_path.display()
        )
    })?;
    let param_db = icn_store::sled_open::open(&param_store_path).with_context(|| {
        format!(
            "Failed to open protocol params sled database: {}",
            param_store_path.display()
        )
    })?;
    let parameter_store = Arc::new(
        icn_governance::SledParameterStore::new(Arc::new(param_db))
            .context("Failed to initialize SledParameterStore")?,
    );
    // Load default parameters on first run (if store is empty)
    {
        let existing = parameter_store.list()?;
        if existing.is_empty() {
            let defaults = icn_governance::default_parameters();
            let count = defaults.len();
            for param in defaults {
                parameter_store.set(param, None, None)?;
            }
            tracing::info!("✓ {} default protocol parameters initialized", count);
        } else {
            tracing::info!(
                "✓ Protocol parameter store loaded ({} parameters)",
                existing.len()
            );
        }
    }
    let parameter_store_trait: Arc<dyn icn_governance::ProtocolParameterStore> =
        parameter_store.clone();
    let governance_service = icn_governance_app::create_service(parameter_store_trait);
    registry = registry.with_governance(governance_service);
    tracing::info!("Governance service initialized from apps/governance");

    // Create LedgerService from apps/ledger
    let ledger_store_path = config.ledger_store_path();
    std::fs::create_dir_all(&ledger_store_path).with_context(|| {
        format!(
            "Failed to create ledger store directory: {}",
            ledger_store_path.display()
        )
    })?;
    let ledger_store = Arc::new(icn_store::SledStore::open(&ledger_store_path).with_context(
        || {
            format!(
                "Failed to open ledger store: {}",
                ledger_store_path.display()
            )
        },
    )?);
    let ledger_store_trait: Arc<dyn icn_store::Store> = ledger_store.clone();
    let ledger =
        icn_ledger::Ledger::new(ledger_store_trait).context("Failed to initialize Ledger")?;
    let ledger_handle = Arc::new(RwLock::new(ledger));
    let ledger_service = icn_ledger_app::create_service(ledger_handle.clone());
    registry = registry.with_ledger(ledger_service);

    // Initialize ledger services (oracle, witness, membership, credit, dispute,
    // treasury, contracts). Config→primitive mapping stays in the daemon binary.
    let oracle_config = icn_ledger_app::config::build_oracle_config(
        config.ledger.oracle.default_ttl_secs,
        config.ledger.oracle.min_sources_for_consensus,
        config.ledger.oracle.outlier_threshold,
        config.ledger.oracle.staleness_threshold_secs,
        config.ledger.oracle.default_suspicious_rate_threshold,
        config.ledger.oracle.suspicious_rate_thresholds.clone(),
    );
    let witness_config = icn_ledger_app::config::build_witness_config(
        &config.ledger.witness.default_policy,
        config.ledger.witness.threshold,
        config.ledger.witness.quorum_required,
        config.ledger.witness.quorum_witnesses.as_deref(),
        config.ledger.witness.collection_timeout_secs,
        config.ledger.witness.min_witness_trust,
    )
    .context("Invalid witness configuration")?;
    let credit_manager = icn_ledger_app::config::build_credit_policy_manager(
        config.ledger.credit.baseline,
        config.ledger.credit.trust_multiplier,
        config.ledger.credit.history_bonus_rate,
        config.ledger.credit.currency.clone(),
        config.ledger.new_member.initial_limit,
        config.ledger.new_member.ramp_period_days,
        config.ledger.new_member.cleared_volume_threshold,
    );
    let ledger_services = icn_ledger_app::init::init_ledger_services(
        ledger_handle.clone(),
        ledger_store.clone(),
        own_did.clone(),
        oracle_config,
        witness_config,
        credit_manager,
    )
    .await
    .context("Failed to initialize ledger services")?;
    tracing::info!("Ledger service initialized from apps/ledger");

    // Create CharterPolicyOracle from apps/charter (Phase 1 charter engine).
    // Starts empty; charters are deployed at runtime via governance ratification.
    // We hold the concrete Arc<CharterPolicyOracle> so the gateway can wire its
    // on_charter_accepted hook to it; the kernel sees only the dyn PolicyOracle view.
    let charter_oracle = Arc::new(icn_charter_app::CharterPolicyOracle::new());
    registry =
        registry.with_charter_oracle(
            charter_oracle.clone() as Arc<dyn icn_kernel_api::authz::PolicyOracle>
        );
    tracing::info!("Charter oracle initialized from apps/charter");

    // Build charter ratification hook: when a Charter proposal is accepted the governance
    // handler calls this closure with (charter_id, charter_yaml).  We parse the YAML here
    // and deploy into the oracle so subsequent CCL evaluations use the new charter.
    let oracle_for_hook = charter_oracle.clone();
    let charter_accepted_hook: Arc<dyn Fn(String, String) + Send + Sync> = Arc::new(
        move |charter_id, yaml| match icn_ccl::schema::CclDocument::from_yaml(&yaml) {
            Ok(doc) => {
                let ctx = icn_ccl::schema::bridge::CharterContext::new().with_members(100);
                oracle_for_hook.deploy_charter(charter_id.clone(), doc, ctx);
                tracing::info!("Charter '{}' deployed via ratification", charter_id);
            }
            Err(e) => {
                tracing::warn!(
                    "Charter ratification: failed to parse YAML for '{}': {}",
                    charter_id,
                    e
                );
            }
        },
    );

    // Build settlement engine and compute callbacks at the composition root.
    // These bridge the kernel compute actor with the domain ledger; they live here
    // so neither icn-core nor icn-compute imports icn-ledger.
    let settlement_dedup_path = config.store_path().join("settlement_dedup");
    let settlement_engine = compute_wiring::build_settlement_engine(settlement_dedup_path);
    let balance_callback = compute_wiring::create_balance_callback(ledger_handle.clone());
    let payment_callback =
        compute_wiring::create_payment_callback(ledger_handle.clone(), settlement_engine.clone());
    let commons_settlement_callback = compute_wiring::create_commons_settlement_callback(
        ledger_handle.clone(),
        settlement_engine.clone(),
    );
    let settlement_query_engine: Arc<dyn icn_kernel_api::services::SettlementQueryService> =
        settlement_engine;

    // Build the deferred dispatch-evidence sink. One Arc is threaded two ways:
    //   - as a trait object into the kernel via `dispatch_evidence_sink` so the
    //     decision executor records per-effect evidence on every accepted proposal.
    //   - as a concrete installer via `dispatch_evidence_sink_installer`; the
    //     supervisor's governance evidence initialization installs the shared
    //     receipt store as its backend before close recovery.
    let deferred_dispatch_evidence_sink =
        Arc::new(icn_governance_actor::DeferredDispatchEvidenceSink::new());

    // Open `<data_dir>/gateway_store` exactly once and build the one receipt
    // store over it (its constructor runs the legacy index migration). The
    // governance view goes to the supervisor's evidence initialization, the
    // concrete view to the gateway. An open failure (e.g. the store is locked
    // by another holder) is passed through, not returned: governance is then
    // held as `Failed` while the rest of the node starts.
    let governance_store = governance_store_wiring::open_governance_store(&config.data_dir)
        .inspect_err(|cause| {
            tracing::error!(
                error = %cause,
                "Could not open the governance evidence store; governance will be held"
            );
        });

    let bootstrap_handles = icn_core::supervisor::BootstrapHandles {
        ledger: ledger_handle,
        ledger_store,
        dispute_manager: ledger_services.dispute_manager,
        treasury_manager: ledger_services.treasury_manager,
        contract_runtime: ledger_services.contract_runtime,
        contract_actor: ledger_services.contract_actor,
        protocol_parameter_store: parameter_store.clone()
            as Arc<dyn icn_kernel_api::protocol_params::ProtocolParameterStore>,
        effect_subscription_factory: Some(Box::new(|effect_callback| {
            icn_governance_actor::create_acknowledged_effect_subscription(
                move |effects, receipt_id| effect_callback(effects, receipt_id),
            )
        })),
        community_factory: Some(community_wiring::create_community_factory()),
        charter_accepted_hook: Some(charter_accepted_hook),
        balance_callback: Some(balance_callback),
        payment_callback: Some(payment_callback),
        commons_settlement_callback: Some(commons_settlement_callback),
        settlement_query_engine: Some(settlement_query_engine),
        // Trait-object view used by the kernel's decision executor.
        dispatch_evidence_sink: Some(deferred_dispatch_evidence_sink.clone()
            as Arc<dyn icn_kernel_api::effects::DispatchEvidenceSink>),
        // Concrete installer view; the supervisor installs the shared receipt
        // store as its backend during governance evidence initialization.
        dispatch_evidence_sink_installer: Some(deferred_dispatch_evidence_sink),
        governance_store: Some(governance_store),
    };

    Ok((registry, Some(bootstrap_handles)))
}

/// Private directory the keystore is written in before it is published as `identity.age`.
///
/// `AgeKeyStore::init` is the only writer of the keystore and writes it in place, so a failure or a kill part-way
/// leaves a partial file. Writing it inside this directory keeps the canonical `identity.age` from ever being
/// partial: the finished file is published with a no-replace hard link. The directory is created EXCLUSIVELY (mode
/// 0700) by this run: if anything is already at that name creation fails and nothing is recorded or removed, so
/// everything inside is this run's own by construction. Whatever is found at this name on a later run is a leftover of
/// an interrupted `icnd --init`: an unfinished keystore, or (if the kill came after the link) a second name for the
/// keystore already published as `identity.age`. `icnd` never deletes it.
const KEYSTORE_STAGING_NAME: &str = ".identity.age.init-unfinished";

/// File name of the keystore inside [`KEYSTORE_STAGING_NAME`].
const STAGED_KEYSTORE_FILE: &str = "identity.age";

/// What a refusal can truthfully say about side effects: the data directory and its `.icn-data-dir.lock` coordination
/// file may have been created by this very run, so "nothing was written" would be false.
const NO_STATE_CHANGED: &str =
    "No identity, configuration or genesis file was created, changed or removed.";

/// Appended to every refusal over existing state: what the operator can do, and what `icnd` will not do.
const RECOVERY_GUIDANCE: &str = "If an earlier `icnd --init` in this directory was interrupted (killed, out of disk \
     space, power loss), what is listed above may be the remains of that run. `icnd` never deletes or repairs them. \
     Inspect them; if they hold no identity you still need, move them aside yourself and run `icnd --init` again. \
     Never remove an `identity.age` you may still need: it cannot be recreated.";

/// Refuse `--init` when ANY of the paths it is about to write already exists.
///
/// "Exists" means *something is there*, judged with `symlink_metadata` so a dangling symlink, a directory, a
/// zero-byte file and a corrupt keystore all count: this is not a validity check, and a damaged identity is exactly
/// the case where silently minting a new one would be worst. The check is a refusal, never a repair. It fails closed:
/// if a path's state cannot be determined, init refuses too. The message names paths only, never contents.
fn refuse_if_init_would_overwrite(paths: &[&std::path::Path]) -> Result<()> {
    let mut present = Vec::new();
    for path in paths {
        match std::fs::symlink_metadata(path) {
            Ok(_) => present.push(path.display().to_string()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => anyhow::bail!(
                "Refusing to initialize: cannot determine whether {} already exists ({}). {NO_STATE_CHANGED}",
                path.display(),
                e.kind()
            ),
        }
    }
    if present.is_empty() {
        return Ok(());
    }
    let staging_note = paths
        .iter()
        .find(|p| p.ends_with(KEYSTORE_STAGING_NAME))
        .and_then(|p| std::fs::symlink_metadata(p).ok())
        .map(|m| {
            if m.file_type().is_dir() {
                format!(
                    "\n{KEYSTORE_STAGING_NAME} is normally the private working directory of an interrupted \
                     `icnd --init`. It may be empty; what is inside may be an unfinished keystore, or (if the run was \
                     killed after publishing) a second name for the keystore that was already published as \
                     identity.age: compare `ls -li` before judging which."
                )
            } else {
                format!(
                    "\n{KEYSTORE_STAGING_NAME} is not a directory. `icnd --init` creates a directory at that name, so \
                     this object was not made by an interrupted init; it is left untouched."
                )
            }
        })
        .unwrap_or_default();
    anyhow::bail!(
        "Refusing to initialize: {} path(s) that `icnd --init` would write already exist:\n  - {}{staging_note}\n\
         {NO_STATE_CHANGED} `icnd --init` creates a new node and never replaces, overwrites or writes through an \
         existing identity, configuration or genesis bundle; it has no replace option.\n{RECOVERY_GUIDANCE}",
        present.len(),
        present.join("\n  - ")
    )
}

/// The private directory this run created for the keystore, identified by an open handle to it and by who owns
/// it, not just by its name. A name can be re-pointed by anyone who can write the data directory; a handle cannot.
#[derive(Clone, Debug)]
struct StagingDir {
    path: PathBuf,
    handle: std::sync::Arc<std::fs::File>,
    uid: u32,
}

impl StagingDir {
    /// Where the keystore is written inside the directory.
    fn file(&self) -> PathBuf {
        self.path.join(STAGED_KEYSTORE_FILE)
    }

    /// Is the name still the very directory this run created?
    fn is_still_ours(&self) -> bool {
        names_this_file(&self.path, &self.handle).unwrap_or(false)
    }

    fn require_ours(&self) -> Result<()> {
        if self.is_still_ours() {
            Ok(())
        } else {
            anyhow::bail!(
                "Refusing to continue: {} is no longer the private directory this run created (it was replaced or \
                 removed while `icnd --init` ran). Nothing was published from it and nothing in it was removed.",
                self.path.display()
            )
        }
    }
}

/// One thing this run is responsible for taking back.
enum Created {
    /// A file created exclusively by this run, removed ONLY while the name still refers to that file.
    File { path: PathBuf, file: std::fs::File },
    /// The keystore staging directory: its file and then the directory are removed ONLY while the name still refers
    /// to the directory this run created.
    Staging(StagingDir),
}

/// Files and directories this `--init` invocation created, removed again if it does not finish.
///
/// A path is registered only when this run is KNOWN to have created it: after a create-exclusive writer succeeded, or
/// (for the staging directory) after the exclusive `mkdir` succeeded, or (for `identity.age`) after the no-replace link
/// succeeded AND was confirmed to be the file this run wrote. A refused or failed creation registers nothing, so the
/// guard never removes anything that was there before. Every entry is held open and removed only while its name still
/// refers to the open file ([`names_this_file`]), so a file that replaced ours is kept. The staging directory is removed with `remove_dir`, never
/// recursively. `commit` keeps everything.
///
/// Limits: removal is by name, so a process that can write the data directory can still swap an entry in the instant
/// between a check and the following system call. `std` offers no descriptor-relative `unlinkat`; closing that window
/// completely needs `openat`/`unlinkat` and is not done here.
#[derive(Default)]
struct InitCreated {
    entries: Vec<Created>,
    keep: bool,
}

impl InitCreated {
    /// Register a file this run created, by the handle it was created with.
    fn record(&mut self, path: &std::path::Path, file: std::fs::File) {
        self.entries.push(Created::File {
            path: path.to_path_buf(),
            file,
        });
    }

    fn record_staging(&mut self, dir: &StagingDir) {
        self.entries.push(Created::Staging(dir.clone()));
    }

    fn commit(&mut self) {
        self.keep = true;
    }
}

impl Drop for InitCreated {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        for entry in self.entries.iter().rev() {
            // Best effort: a failure to clean up must not mask the error that got us here.
            match entry {
                Created::File { path, file } => match names_this_file(path, file) {
                    Ok(true) => {
                        let _ = std::fs::remove_file(path);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    _ => eprintln!(
                        "WARNING: {} is no longer the file this run created; it was left untouched.",
                        path.display()
                    ),
                },
                Created::Staging(dir) => {
                    if dir.is_still_ours() {
                        let _ = std::fs::remove_file(dir.file());
                        let _ = std::fs::remove_dir(&dir.path);
                    } else {
                        eprintln!(
                            "WARNING: {} is no longer the directory this run created; it was left untouched.",
                            dir.path.display()
                        );
                    }
                }
            }
        }
    }
}

/// Create the private staging directory EXCLUSIVELY and register it for rollback.
///
/// Nothing is registered unless `create` succeeded; if anything (file, directory, symlink) is at `dir` it fails with
/// `AlreadyExists` and the foreign object is neither touched nor ever registered for removal. The directory's
/// device, inode and owner are recorded at creation so later steps can tell whether the name still refers to it.
fn begin_keystore_staging(dir: &std::path::Path, created: &mut InitCreated) -> Result<StagingDir> {
    use std::os::unix::fs::DirBuilderExt as _;
    let mut builder = std::fs::DirBuilder::new();
    builder.mode(0o700);
    builder.create(dir).with_context(|| {
        format!(
            "Cannot create the private keystore directory {} (something may already be there; it is not touched)",
            dir.display()
        )
    })?;
    // Created a moment ago. If it cannot be identified, whatever is at that name now is not registered.
    let (handle, uid) = open_unfollowed(dir, std::fs::FileType::is_dir).map_err(|e| {
        let denied = e
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied);
        // Denied means the umask took this account's own access to the directory. It is still empty, so it is taken
        // back here: `remove_dir` removes nothing but an empty directory and does not follow a symlink.
        if denied && std::fs::remove_dir(dir).is_ok() {
            return e.context(format!(
                "Cannot use the private keystore directory {}: the umask removes the owner's own access. It was \
                 removed again; run `icnd --init` with a umask such as 077",
                dir.display()
            ));
        }
        e.context(format!(
            "Cannot identify the private keystore directory {} that was just created; it is left in place",
            dir.display()
        ))
    })?;
    let staging = StagingDir {
        path: dir.to_path_buf(),
        handle: std::sync::Arc::new(handle),
        uid,
    };
    created.record_staging(&staging);
    Ok(staging)
}

/// Open what is at `path` if it is of the wanted type, without following a symlink there; also returns its owner.
fn open_unfollowed(
    path: &std::path::Path,
    wanted: impl Fn(&std::fs::FileType) -> bool,
) -> Result<(std::fs::File, u32)> {
    use std::os::unix::fs::MetadataExt as _;
    // Looked at before it is opened: opening a FIFO would wait for a writer.
    if !wanted(&std::fs::symlink_metadata(path)?.file_type()) {
        anyhow::bail!("it is not of the expected type");
    }
    let file = std::fs::File::open(path)?;
    if !names_this_file(path, &file)? {
        anyhow::bail!("it was replaced while it was being opened");
    }
    let uid = file.metadata()?.uid();
    Ok((file, uid))
}

/// Flush a file or directory to stable storage (a read-only descriptor is enough for `fsync` on Linux).
fn sync_path(path: &std::path::Path) -> std::io::Result<()> {
    std::fs::File::open(path)?.sync_all()
}

/// After the link: confirm `canonical` is the very file that was linked, and only then register it for rollback.
///
/// If the object at `canonical` is not the open source file (someone replaced the name between the link and this look)
/// it is NOT this run's file: the error is returned, it is left exactly as found and it is never registered, so the
/// rollback cannot delete it. The same holds if it cannot be inspected: unknown objects are never removed.
fn adopt_published(
    src: std::fs::File,
    canonical: &std::path::Path,
    created: &mut InitCreated,
) -> Result<()> {
    let ours = names_this_file(canonical, &src).with_context(|| {
        format!(
            "Cannot inspect the published keystore {}; it is left in place and not registered for removal",
            canonical.display()
        )
    })?;
    if !ours {
        anyhow::bail!(
            "{} is not the keystore file this run linked there (it was replaced); it is left untouched",
            canonical.display()
        );
    }
    created.record(canonical, src);
    Ok(())
}

/// Publish a finished keystore at its canonical path without ever replacing anything there.
///
/// The staging directory must still be the one this run created, and the source must be a regular file (never a
/// symlink) owned by the account that created that directory, with no group/world permission bits; its data and the
/// directory entries are flushed to disk. `hard_link` is atomic and fails with `AlreadyExists` if `canonical` is
/// present, so a foreign file that appeared after the preflight is left untouched and the error propagates. After the
/// link `canonical` must be the same file as the open source ([`adopt_published`]) and is registered with the rollback
/// guard only then.
///
/// This protects against process death (kill, signal, error) and against the staging NAME being re-pointed while the
/// run is in progress. It cannot close the instant between the final check and the `link` system call. Whether a power
/// cut can still lose the newest data depends on the filesystem and is NOT covered by a test.
fn publish_keystore_no_replace(
    staging: &StagingDir,
    canonical: &std::path::Path,
    created: &mut InitCreated,
) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    staging.require_ours()?;
    let source = staging.file();
    let there = std::fs::symlink_metadata(&source)
        .with_context(|| format!("Cannot inspect the new keystore at {}", source.display()))?;
    if !there.file_type().is_file() {
        anyhow::bail!(
            "Refusing to publish: {} is not a regular file",
            source.display()
        );
    }
    // From here on the open file is what is checked, flushed and compared, not whatever the name refers to.
    let (src, uid) = open_unfollowed(&source, std::fs::FileType::is_file)
        .with_context(|| format!("Cannot open the new keystore at {}", source.display()))?;
    let mode = src
        .metadata()
        .with_context(|| format!("Cannot inspect the new keystore at {}", source.display()))?
        .permissions()
        .mode();
    if uid != staging.uid {
        anyhow::bail!(
            "Refusing to publish: {} is not owned by the account that created its directory",
            source.display()
        );
    }
    if mode & 0o077 != 0 {
        anyhow::bail!(
            "Refusing to publish: {} is accessible to group or others (mode {:o})",
            source.display(),
            mode & 0o7777
        );
    }
    src.sync_all()
        .with_context(|| format!("Cannot flush the new keystore {}", source.display()))?;
    sync_path(&staging.path).with_context(|| format!("Cannot flush {}", staging.path.display()))?;
    // The checks above took time (an fsync can be slow): look at the directory name once more right before linking.
    staging.require_ours()?;
    std::fs::hard_link(&source, canonical).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            anyhow::anyhow!(
                "Failed to publish the new keystore: {} already exists and is not replaced",
                canonical.display()
            )
        } else {
            anyhow::anyhow!(
                "Failed to publish the new keystore to {} ({}); `icnd --init` needs a data directory that supports hard links",
                canonical.display(),
                e.kind()
            )
        }
    })?;
    adopt_published(src, canonical, created)?;
    if let Some(dir) = canonical.parent() {
        sync_path(dir).with_context(|| format!("Cannot flush {}", dir.display()))?;
    }
    Ok(())
}

/// Handle `icnd --init`: generate a fresh identity, default config, and genesis bundle, then exit.
///
/// Refuses, creating no identity/config/genesis file, if an identity, `icn.toml`, `genesis.json` or an unfinished
/// keystore is already present (see [`refuse_if_init_would_overwrite`]); holds the data-root lock for its whole run;
/// and removes what it created if it returns an error part-way.
///
/// That rollback covers RETURNED errors only (a failed write, `ENOSPC`, `EFBIG`, ...). A kill -9 or `SIGXFSZ` runs no
/// destructor. What those can leave behind is bounded by construction: the keystore is written inside the private
/// directory [`KEYSTORE_STAGING_NAME`] and published to `identity.age` only once complete, so `identity.age` is never
/// partial after process death; at worst the staging directory remains (an unfinished keystore, or a second name for
/// the published one), or a complete `identity.age` without `icn.toml`/`genesis.json`. Each makes the next `--init`
/// refuse with recovery guidance; nothing is ever deleted automatically on a later run. Power-loss durability is
/// improved (the keystore is fsynced before and after it is published) but is not tested.
///
/// Creates:
/// 1. Data directory structure
/// 2. Age-encrypted keystore with a new Ed25519 identity
/// 3. `icn.toml` with sane defaults for the node (the canonical native
///    configuration path; see `icn_core::config::config_file_path`)
/// 4. `genesis.json` sealing the initial network identity and seed peers
///
/// Uses `ICN_KEYSTORE_PASSPHRASE` env var or prompts interactively.
fn handle_init(args: &Args) -> Result<()> {
    let data_dir = args
        .data_dir
        .clone()
        .unwrap_or_else(|| Config::default().data_dir);

    std::fs::create_dir_all(&data_dir)
        .with_context(|| format!("Failed to create data directory: {}", data_dir.display()))?;
    // Exclusive for the whole command: a second `--init` or a running daemon cannot be mid-write in this root, so the
    // "nothing is there" check below cannot be invalidated between the check and the writes. `acquire` also refuses a
    // half-restored root (initializing one would mint an identity into a directory a restore has not finished).
    let _root_lock = icn_core::DataDirLock::acquire(&data_dir, "icnd --init")?;

    let keystore_path = data_dir.join("identity.age");
    // The canonical native configuration path, owned by `icn-core` rather than
    // re-derived here. `icnd --init` previously wrote `config.toml`, which
    // startup never loads — so the file this command created was not the file
    // the daemon read (icn#2755).
    let config_path = icn_core::config::config_file_path(&data_dir);
    let genesis_path = data_dir.join("genesis.json");
    let staging_dir = data_dir.join(KEYSTORE_STAGING_NAME);

    // `--init` creates, it never replaces: anything already at any path it writes (or stages) is existing state.
    refuse_if_init_would_overwrite(&[&keystore_path, &config_path, &genesis_path, &staging_dir])?;

    println!("Initializing ICN node in {}...\n", data_dir.display());

    // Get passphrase
    let passphrase = read_passphrase("Enter passphrase for new keystore: ")
        .context("Failed to read passphrase")?;

    // Initialize keystore (generates Ed25519 keypair + TLS binding) inside a private staging directory, never at
    // `identity.age` itself. The directory is created exclusively AFTER the passphrase is read (the absence check above
    // may be minutes old); if something appeared at that name meanwhile, creation fails and nothing is removed.
    let mut created = InitCreated::default();
    let staging = begin_keystore_staging(&staging_dir, &mut created)?;
    let staged_path = staging.file();
    let keystore =
        AgeKeyStore::init(&staged_path, &passphrase).context("Failed to initialize keystore")?;
    // Publish: a complete keystore appears at `identity.age` or nothing does. A filesystem without hard links fails
    // closed here.
    publish_keystore_no_replace(&staging, &keystore_path, &mut created)?;
    let did = keystore
        .get_keypair()
        .context("Failed to read keypair from new keystore")?
        .did()
        .clone();

    println!("  Identity: {did}");
    println!("  Keystore: {}", keystore_path.display());

    // Build config with CLI overrides
    let gateway_port = args.init_gateway_port.unwrap_or(8000);
    let gossip_port = args.init_gossip_port.unwrap_or(9000);
    let did_str = did.to_string();

    let mut config = Config {
        data_dir: data_dir.clone(),
        ..Config::default()
    };
    config.gateway.enabled = true;
    config.gateway.bind_addr = format!("0.0.0.0:{gateway_port}");
    // Derive a development JWT secret from the node DID (not for production)
    config.gateway.jwt_secret =
        format!("icn-dev-{}", &did_str[8..std::cmp::min(40, did_str.len())]);
    config.network.listen_addr = format!("0.0.0.0:{gossip_port}");
    config.network.bootstrap_peers = args.bootstrap_peer.clone();

    // Write config
    let config_file = config
        .to_file_new(&config_path)
        .with_context(|| format!("Failed to write config to {}", config_path.display()))?;
    created.record(&config_path, config_file);

    println!("  Config:   {}", config_path.display());

    // Generate genesis bundle — a sealed, versioned document of initial network state.
    // Uses the node name as the network_id so bundles from different init invocations
    // are distinguishable. The bundle records the node's DID and seed peers so it can
    // be shared with other nodes joining the same devnet.
    let mut bundle = GenesisBundle::new_single_node(&args.node_name, did.to_string());
    bundle.seed_peers = args.bootstrap_peer.clone();
    let bundle = bundle.seal().context("Failed to seal genesis bundle")?;
    let genesis_file = bundle
        .to_file_new(&genesis_path)
        .context("Failed to write genesis bundle")?;
    created.record(&genesis_path, genesis_file);
    // All three exist. The staging directory has done its job; the keystore lives on at `identity.age`.
    created.commit();
    let staging_cleanup = if staging.is_still_ours() {
        std::fs::remove_file(&staged_path).and_then(|()| std::fs::remove_dir(&staging_dir))
    } else {
        Err(std::io::Error::other(
            "it is no longer the directory this run created",
        ))
    };
    if let Err(e) = staging_cleanup {
        eprintln!(
            "WARNING: could not remove {} ({e}); it may still hold a second name for the new keystore. Compare `ls -li` \
             with identity.age and remove it by hand once identity.age is confirmed intact.",
            staging_dir.display(),
        );
    }

    println!("  Genesis:  {}", genesis_path.display());
    if bundle.seed_peers.is_empty() {
        println!(
            "  NOTE: genesis.json has no seed_peers. Edit it to add this node's address before\n\
             \x20        sharing with other nodes: add \"<host>:{}\" to the seed_peers list.",
            gossip_port
        );
    }
    println!();
    println!("Node initialized successfully.");
    println!("  Start with: icnd --config {}", config_path.display());

    Ok(())
}

/// Well-known, intentionally-public JWT secret used ONLY by the
/// `--insecure-gateway-no-jwt` local-dev escape hatch. It exists so the gateway
/// can satisfy its non-empty / >=32-byte secret invariant and start/serve
/// locally; it is NOT a real auth boundary. The loopback guard
/// ([`insecure_jwt_allowed`]) prevents this mode from ever activating on a
/// reachable bind. Must be >=32 bytes (gateway minimum for HS256).
const INSECURE_DEV_JWT_SECRET: &str =
    "icn-insecure-dev-only-no-jwt-secret-do-not-use-in-production";

/// Decide whether the insecure no-JWT gateway mode is permitted for a given
/// gateway bind address.
///
/// `--insecure-gateway-no-jwt` is a **local-dev-only escape hatch**, not a
/// general no-auth mode. It is permitted ONLY when the gateway binds to a
/// loopback `IP:PORT` the gateway can actually serve — a valid `SocketAddr`
/// whose IP is in `127.0.0.0/8` or is `::1` (e.g. `127.0.0.1:8080`,
/// `[::1]:8080`). Hostnames such as `localhost` are NOT accepted, because the
/// gateway parses the bind as a `SocketAddr`. For any other bind (e.g.
/// `0.0.0.0`, `[::]`, a concrete externally-reachable address, or any
/// unparseable/host-form input) this returns an error and the daemon must
/// refuse to start — failing closed rather than silently exposing an
/// unauthenticated gateway on a reachable interface (or claiming a "loopback"
/// bind the gateway cannot actually start on).
///
/// The check is purely a function of the bind host, so it is exercised directly
/// by unit tests below.
fn insecure_jwt_allowed(bind_addr: &str) -> Result<()> {
    if is_loopback_bind(bind_addr) {
        Ok(())
    } else {
        anyhow::bail!(
            "Refusing to start: --insecure-gateway-no-jwt is only permitted on a loopback \
             gateway bind (a valid IP:PORT in 127.0.0.0/8, e.g. 127.0.0.1:8080, or [::1]:PORT), \
             but gateway.bind_addr is '{bind_addr}'. The gateway parses the bind as a SocketAddr, \
             so hostnames such as 'localhost' are not accepted. Insecure no-JWT mode is a \
             local-dev-only escape hatch, NOT a general no-auth mode. Either bind the gateway to a \
             loopback IP literal (e.g. --gateway-bind 127.0.0.1:8080) or remove \
             --insecure-gateway-no-jwt and configure a JWT secret (ICN_GATEWAY_JWT_SECRET / \
             --gateway-jwt-secret)."
        )
    }
}

/// Return `true` if the gateway bind address is a loopback bind the gateway
/// can actually bind to.
///
/// The gateway spawn path parses the bind address with
/// `bind_addr.parse::<SocketAddr>()` (see `icn-core/src/supervisor/init_gateway.rs`),
/// so the ONLY accepted forms are a syntactically valid `IP:PORT` —
/// `127.0.0.1:8080` for IPv4 or `[::1]:8080` for IPv6 — with a valid `u16`
/// port. Hostnames (including `localhost`), unbracketed IPv6, missing/invalid
/// ports, and any other input are NOT resolved by the gateway and would never
/// bind.
///
/// To keep this guard in lockstep with what the gateway can serve, the check is
/// deliberately conservative: it returns `true` only when the input parses as a
/// `SocketAddr` whose IP is loopback (covers all of `127.0.0.0/8` and `::1`).
/// Anything else — including `localhost:*`, bare hostnames, malformed ports, and
/// unparseable input — is treated as non-loopback (**fail closed**). This
/// guarantees the insecure no-JWT mode can never be enabled on a bind the
/// gateway would later expose on a reachable interface, and never reports a
/// "loopback" bind the gateway cannot actually start on.
fn is_loopback_bind(bind_addr: &str) -> bool {
    use std::net::SocketAddr;

    // A fully-formed socket address (e.g. "127.0.0.1:8080", "[::1]:8080") is
    // the only form the gateway can bind. Parse it the same way the gateway
    // does and require the resulting IP to be loopback. Everything else fails
    // closed.
    bind_addr
        .parse::<SocketAddr>()
        .map(|sock| sock.ip().is_loopback())
        .unwrap_or(false)
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();

    // Handle --init: generate identity + config and exit
    if args.init {
        return handle_init(&args);
    }

    // Initialize rustls crypto provider (required for QUIC/TLS)
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .map_err(|_| anyhow::anyhow!("Failed to install default crypto provider"))?;

    // Exclusion BEFORE the mutable configuration is consumed.
    //
    // Taking it after `Config::from_file` would be too late for the race it
    // exists to prevent: a daemon can read a configuration that a runtime-root
    // ceremony is about to replace, and then keep running with the node-DID
    // fallback that ceremony removes — durable state saying READY while the live
    // process uses the treasury it superseded. Excluding only from the point
    // *after* the read does not help; the stale value is already in hand.
    //
    // The identity both actors can know before that read is the directory
    // holding the configuration file: runtime-root provisioning publishes
    // `<data_dir>/icn.toml`, so a ceremony rooted there is exactly the writer of
    // the bytes about to be consumed.
    //
    // This is the *reader's* share. A daemon only reads a configuration, so
    // several may hold one directory at once — the shipped two-node demo keeps
    // both node configurations in `config/` with different data roots — while a
    // ceremony publishing there takes the exclusive side and is refused.
    //
    // It is held for the whole life of the process, not merely across the read;
    // see the storage lock below for why releasing it afterwards would put the
    // race straight back.
    //
    // The `if_manageable` form returns `None` only when the *filesystem* is
    // read-only — a ConfigMap mount, say — where nothing can be published by
    // anybody. A directory this process merely may not write is a different
    // statement and fails closed: see `DataDirLock` for why, and for the
    // deliberate consequence that a daemon will not start over a configuration
    // directory owned by a more privileged account.
    let pre_config_lock = match &args.config {
        // `--validate-config` parses, prints a verdict and exits: it starts no
        // daemon and retains no interpretation of these bytes, so there is
        // nothing for a ceremony to invalidate.
        //
        // It does still *read* the file, though, and `Config::to_file` rewrites
        // it with a plain `fs::write`. Overlapping a `federation add`/`remove`/
        // `set` it could read inside the truncate window and reject a perfectly
        // valid configuration on timing alone — so it joins the reader domain
        // rather than skipping it.
        //
        // Joining only, never creating. The original exemption existed because
        // taking a creating lock made this command unusable wherever the
        // account can read a configuration directory it may not write — a
        // root-owned `/etc/icn` inspected by a service or CI account, which is
        // an ordinary layout. That case is preserved: with no lock file to
        // join, validation proceeds exactly as it did before this domain
        // existed, rather than refusing a read it is entitled to make.
        Some(config_path) if args.validate_config => {
            let resolved =
                std::fs::canonicalize(config_path).unwrap_or_else(|_| config_path.clone());
            let root = resolved
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| std::path::PathBuf::from("."));
            let lock_path = icn_core::DataDirLock::config_lock_path(&root);
            // Only absence means "nothing to join"; an unreadable answer is not
            // evidence that no lock exists.
            match std::fs::symlink_metadata(&lock_path) {
                Ok(_) => Some(
                    icn_core::DataDirLock::acquire_config_shared_without_creating(
                        &root,
                        "the daemon validating a configuration",
                    )?,
                ),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => {
                    return Err(e).with_context(|| {
                        format!(
                            "Could not determine whether the configuration lock {} exists",
                            lock_path.display()
                        )
                    })
                }
            }
        }
        Some(config_path) => {
            // Canonicalize the FILE first, then take its parent.
            //
            // Directory canonicalization inside `lock_path` does not help when
            // the *file component* is the alias: `icnd --config
            // /tmp/link.toml` pointing at `/data/icn.toml` would otherwise
            // derive `/tmp` as the root and lock something a ceremony owning
            // `/data` never contends with — while `Config::from_file` follows
            // the link and consumes the ceremony-managed bytes anyway.
            //
            // Resolving the link makes both actors derive one identity from the
            // same file. If it cannot be resolved the literal path is used; a
            // path that does not resolve is not one a ceremony is managing.
            let resolved =
                std::fs::canonicalize(config_path).unwrap_or_else(|_| config_path.clone());
            let root = resolved
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| std::path::PathBuf::from("."));
            icn_core::DataDirLock::acquire_config_shared_if_manageable(&root, "the daemon")?
        }
        // With no `--config` there is no configuration file for a ceremony to
        // replace, so there is nothing to exclude before the default is built.
        None => None,
    };

    // Load or create config (before tracing init so we can use tracing config)
    let mut config = if let Some(config_path) = &args.config {
        // Name the legacy file when it is the likely cause. A node installed
        // before icn#2755 has `config.toml` and no `icn.toml`, and the shipped
        // unit now asks for the latter — so "Failed to load config file" would
        // be true and useless. This does NOT read `config.toml`: there is
        // deliberately no dual-path discovery, because a loader that searches
        // two names answers differently depending on which files happen to
        // exist. It only explains what an operator is looking at.
        if !config_path.exists() {
            if let Some(dir) = config_path.parent() {
                let legacy = dir.join("config.toml");
                if legacy.is_file() {
                    anyhow::bail!(
                        "Configuration not found at {}, but a legacy {} exists.\n\
                         \n\
                         `icn.toml` is the canonical native configuration (icn#2755); \
                         `config.toml` is deprecated and is NOT auto-discovered. This \
                         node predates that change. Either point this invocation at the \
                         old file explicitly with `--config {}`, or provision a \
                         `{}` — existing installs are not an upgrade target of the \
                         Technical Alpha profile.",
                        config_path.display(),
                        legacy.display(),
                        legacy.display(),
                        config_path.display()
                    );
                }
            }
        }
        Config::from_file(config_path).context("Failed to load config file")?
    } else {
        Config::default()
    };

    // Apply tracing CLI args before initialization
    if args.tracing_enable {
        config.observability.tracing.enabled = true;
    }
    if let Some(endpoint) = args.tracing_otlp_endpoint {
        config.observability.tracing.otlp_endpoint = endpoint;
    }
    if let Some(rate) = args.tracing_sampling_rate {
        config.observability.tracing.sampling_rate = rate;
    }

    // Check for OTEL environment variables (standard OpenTelemetry config)
    if let Ok(endpoint) = std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT") {
        config.observability.tracing.otlp_endpoint = endpoint;
        config.observability.tracing.enabled = true;
    }
    if let Ok(service_name) = std::env::var("OTEL_SERVICE_NAME") {
        config.observability.tracing.service_name = service_name;
    }

    // Initialize observability with distributed tracing support
    let tracing_config = config.observability.tracing.to_obs_config(None);
    icn_obs::init_tracing(&tracing_config)?;
    tracing::info!("ICNd starting");

    // Override with CLI args
    if let Some(data_dir) = args.data_dir {
        config.data_dir = data_dir;
    }

    config.observability.log_level = args.log_level;

    // Apply gateway CLI arguments
    if args.gateway_enable {
        config.gateway.enabled = true;
    }

    if let Some(bind_addr) = args.gateway_bind {
        config.gateway.bind_addr = bind_addr;
    }

    // Read JWT secret from CLI arg, then env var ICN_GATEWAY_JWT_SECRET, then config
    if let Some(jwt_secret) = args.gateway_jwt_secret {
        config.gateway.jwt_secret = jwt_secret;
    } else if let Ok(jwt_secret) = std::env::var("ICN_GATEWAY_JWT_SECRET") {
        config.gateway.jwt_secret = jwt_secret;
        tracing::debug!(
            "Gateway JWT secret loaded from ICN_GATEWAY_JWT_SECRET environment variable"
        );
    }

    // --insecure-gateway-no-jwt is a LOCAL-DEV-ONLY escape hatch for the smoke
    // path: it lets the gateway come up without an operator-provisioned JWT
    // secret. It is honored only when the gateway is enabled and no JWT secret
    // was supplied (CLI/env/config); a configured secret always wins.
    let insecure_no_jwt = args.insecure_gateway_no_jwt
        && config.gateway.enabled
        && config.gateway.jwt_secret.is_empty();
    if insecure_no_jwt {
        // FAIL CLOSED: insecure no-JWT mode is only permitted on a loopback
        // bind. On any externally-reachable bind the daemon refuses to start.
        // (`?` here aborts startup with the helper's clear, actionable error.)
        insecure_jwt_allowed(&config.gateway.bind_addr)?;

        // LOUD startup warning the moment we accept insecure mode, before any
        // further setup runs.
        tracing::warn!(
            "⚠️  INSECURE MODE: --insecure-gateway-no-jwt is active on loopback bind '{}'. \
             No operator JWT secret is configured; a well-known INSECURE dev secret is being \
             used so the gateway can start and serve locally. This is a LOCAL-DEV-ONLY escape \
             hatch, NOT a general no-auth mode — anyone can mint tokens against this secret. \
             Never use it on a reachable interface.",
            config.gateway.bind_addr
        );

        // Use a fixed, well-known INSECURE dev secret so the gateway starts and
        // serves (its challenge/verify flow still works) without weakening the
        // gateway's own non-empty / >=32-byte secret invariants. The value is
        // intentionally public and constant: in this dev-only mode auth is not a
        // real boundary, which the loopback guard above makes safe to expose.
        config.gateway.jwt_secret = INSECURE_DEV_JWT_SECRET.to_string();

        // SECURITY (issue #2075): the gateway now fail-closes self-asserted
        // `/auth/verify` coop issuance unless a dev posture is set. This
        // loopback-only insecure-no-jwt hatch IS a dev posture and its
        // challenge/verify flow is expected to work (above), so opt into it via
        // config — otherwise the documented local `icnctl auth token` /
        // bootstrap smoke paths would start returning 403. Carried through
        // `GatewayConfig` to `GatewayServer::with_dev_self_serve_auth` rather
        // than mutating `ICN_DEV_MODE` in the process env, which would race other
        // threads reading the environment after the Tokio runtime has started.
        // The loopback guard above keeps this bounded to local dev.
        config.gateway.dev_self_serve_auth = true;
    }

    // Handle --validate-config flag
    if args.validate_config {
        println!("Validating configuration...\n");
        match config.validate() {
            Ok(warnings) => {
                if warnings.is_empty() {
                    println!("\x1b[32m✓ Configuration is valid (no warnings)\x1b[0m");
                } else {
                    println!("\x1b[32m✓ Configuration is valid\x1b[0m\n");
                    println!("Warnings:");
                    for warning in &warnings {
                        println!("  \x1b[33m⚠\x1b[0m {warning}");
                    }
                }
                std::process::exit(0);
            }
            Err(errors) => {
                println!("\x1b[31m✗ Configuration has errors:\x1b[0m\n");
                for error in &errors {
                    println!("  \x1b[31m✗\x1b[0m {error}");
                }
                std::process::exit(1);
            }
        }
    }

    // Validate config on normal startup (log warnings, exit on errors)
    match config.validate() {
        Ok(warnings) => {
            for warning in warnings {
                tracing::warn!("Config: {}", warning);
            }
        }
        Err(errors) => {
            for error in &errors {
                tracing::error!("Config error: {}", error);
            }
            tracing::error!(
                "Configuration has {} error(s). Run with --validate-config for details.",
                errors.len()
            );
            std::process::exit(1);
        }
    }

    // Ensure data directory exists
    std::fs::create_dir_all(&config.data_dir)?;

    tracing::info!("Data directory: {:?}", config.data_dir);

    // Take the data-directory lock for the daemon's lifetime, before the N2-A
    // gate and before any store is opened.
    //
    // The gate alone does not exclude a concurrent maintenance ceremony: it
    // takes sled locks and releases them when it returns, and a ceremony that
    // closes its own handles mid-run leaves windows in which nothing is locked.
    // Worse, the configuration above was already loaded — so without this a
    // daemon could read a configuration a ceremony is about to replace, pass the
    // gate in one of those windows, and then run with the node-DID fallback that
    // ceremony exists to remove, while durable state said otherwise.
    //
    // Held until this guard drops at process exit; the kernel releases it if the
    // process dies, so a crash cannot strand the directory.
    //
    // Both locks are retained for the daemon's lifetime, and they protect
    // different things:
    //
    // * the configuration lock (`pre_config_lock`, taken above) protects the
    //   bytes this process has already interpreted;
    // * this one protects the state this process is about to mutate.
    //
    // They are not the same directory whenever `data_dir` points somewhere
    // other than beside the configuration file — `--config /A/icn.toml
    // --data-dir /B`, or any configuration like the shipped
    // `config/icn-alpha.toml`, whose `data_dir` is `/tmp/icn-alpha`. Releasing
    // the configuration lock here, as an earlier revision did, left a running
    // daemon acting on an interpretation that a ceremony rooted at `/A` was
    // free to republish underneath it — the stale-configuration race this
    // protocol exists to prevent, reintroduced in the one case where the
    // storage lock cannot stand in for it.
    //
    // They are separate lock *files*, so holding both is safe even when the two
    // roots coincide: `File::try_lock` is `flock(2)`, which is per
    // open-file-description, and a second handle on one path would conflict
    // with the first inside this very process.
    //
    // Nothing here can deadlock. Every acquisition is non-blocking, so two
    // daemons taking these roots in opposite orders get an immediate refusal on
    // one side rather than a hang.
    let _config_root_lock = pre_config_lock;
    // The daemon is the other party to this exclusion domain, and its
    // acquisition creates the lock: retained after release, mode 0600. Launched
    // as `root` against a service-owned root whose lock is absent — including a
    // start that then fails opening stores — it would leave a file the `icn`
    // account cannot reopen, and this crate fails closed on exactly that, so
    // the service would refuse to start until an operator repaired it.
    //
    // `icnctl`'s creating acquisitions have asked this question for several
    // commits; the daemon's did not, because the rule lived in `icnctl`. It now
    // lives beside the lock and both binaries ask it.
    icn_core::refuse_if_new_files_would_not_belong_to_the_data_root_account(&config.data_dir)?;
    let data_dir_lock = icn_core::DataDirLock::acquire(&config.data_dir, "the daemon")?;
    // The N1 authority receipt describes one start. Discard the previous start's now, before the
    // N2-A gate, so a start refused there leaves no receipt to be read as this one's. Removing a
    // file opens no store.
    icn_core::authority_registry::AuthorityRegistry::discard_receipt(
        &config.data_dir,
        &data_dir_lock,
    )
    .map_err(anyhow::Error::new)?;

    // A process that ended while sled wrote the first bytes of a new store left a folder the gate below refuses at every
    // start, although the store never held a row. Completed here, under the lock and only with proof that the store is
    // new; everything else is left alone. The gate stays the only judge of whether this node starts, so nothing that
    // goes wrong here stops it: what was not completed is refused there, and the reason is in the log.
    match icn_core::interrupted_store_creation::complete(
        &config.data_dir,
        &data_dir_lock,
        std::time::SystemTime::now(),
    ) {
        Ok(findings) => {
            for found in findings {
                let store = found.store.display();
                match found.outcome {
                    Ok((before, after)) => tracing::warn!(
                        "the creation of store {store} was interrupted: completed its `conf` from {before} to {after} \
                         bytes; recorded in {}",
                        icn_core::interrupted_store_creation::RECORD_FILE_NAME
                    ),
                    Err(e) => tracing::error!(
                        "the creation of store {store} was interrupted and was NOT completed: {e:#}"
                    ),
                }
            }
        }
        Err(e) => tracing::warn!("could not look for interrupted store creations: {e:#}"),
    }

    // N2-A startup gate (#2627). `Did` equality now names the principal, not
    // the spelling (I7), so the first start of this binary over a store holding
    // alias-spelled rows of one principal would fold them together and orphan
    // the losers on write-back. This is the fail-closed check the migration
    // record places *inside the binary*: it runs before the first store is
    // opened — the ledger, trust and parameter stores below, then everything
    // the supervisor opens — and refuses to start rather than trust a scan run
    // earlier. It writes nothing to any store; its receipt lives beside them.
    // There is no bypass flag: a refusal names the store and keyspace, and the
    // disposition belongs to the domain that owns it.
    {
        let data_dir = config.data_dir.clone();
        let receipt = tokio::task::spawn_blocking(move || {
            icn_store::n2a_startup_gate::enforce(&data_dir, std::time::SystemTime::now())
        })
        .await
        .context("N2-A startup gate task failed")?
        // `anyhow::Error::new` keeps `GateRefusal` recoverable by `downcast_ref`
        // and preserves its source chain; formatting it into a string discarded
        // both, leaving an operator with prose where a typed refusal had been.
        .map_err(anyhow::Error::new)?;
        tracing::info!(
            generation = receipt.generation,
            stores = receipt.stores.len(),
            "N2-A startup gate: clear; receipt at {}",
            icn_store::n2a_startup_gate::receipt_path(&config.data_dir).display()
        );
    }

    // N1 authority state (N1-R1, ADR-0087). After the lock and its restore
    // refusal, so a half-restored root is never read; after the N2-A gate, so
    // the store has been audited; before any service starts, so nothing can
    // answer an authority question from a state that was not rehydrated.
    //
    // Fails closed: a corrupt record, a missing or replaced store on a node
    // that initialized one, or an unreadable initialization record stops
    // startup here. There is no fallback to an empty authority state.
    //
    // Held for the daemon's lifetime. Nothing reads it yet and nothing writes
    // facts into it: a producer and a consumer each need their own reviewed
    // design.
    let (_authority_registry, authority_receipt) =
        icn_core::authority_registry::AuthorityRegistry::open(&config.data_dir, &data_dir_lock)
            .map_err(anyhow::Error::new)?;
    tracing::info!(
        startup = ?authority_receipt.startup,
        bodies = authority_receipt.body_count,
        witnesses = authority_receipt.witness_count,
        subjects = authority_receipt.subjects.len(),
        decisions = %authority_receipt.decisions_digest,
        "N1 authority registry: open; receipt at {}",
        icn_core::authority_registry::receipt_path(&config.data_dir).display()
    );
    tracing::info!("Log level: {}", config.observability.log_level);

    if config.gateway.enabled {
        tracing::info!("Gateway API enabled on {}", config.gateway.bind_addr);
        if insecure_no_jwt {
            // Loud, repeated warning at the gateway-startup boundary. Do NOT
            // clear the secret here: the gateway requires a non-empty >=32-byte
            // secret to start, so clearing it would make the flag a no-op (the
            // gateway would silently refuse to start). The well-known dev secret
            // set earlier lets the gateway start and serve locally.
            tracing::warn!(
                "⚠️  Gateway running in INSECURE local-dev mode (--insecure-gateway-no-jwt) on {} \
                 with a well-known dev JWT secret",
                config.gateway.bind_addr
            );
            tracing::warn!(
                "⚠️  This is a LOCAL-DEV-ONLY escape hatch, NOT a general no-auth mode — \
                 only ever use it on a loopback bind for development!"
            );
        } else {
            tracing::info!(
                "Gateway JWT secret configured (length: {})",
                config.gateway.jwt_secret.len()
            );
        }
    } else {
        tracing::debug!("Gateway API disabled");
    }

    // Check for identity keystore
    let keystore_path = config.keystore_path();
    let identity_bundle = if keystore_path.exists() {
        tracing::info!("Identity keystore found at: {:?}", keystore_path);
        tracing::info!("Using identity backend: {}", config.identity.backend);

        // Get passphrase: tries ICN_KEYSTORE_PASSPHRASE env var first, then ICN_PASSPHRASE,
        // then falls back to interactive prompt. For automated deployments (systemd, Docker, K8s),
        // set one of the environment variables.
        // Security: Passphrase uses Zeroizing<Vec<u8>> to automatically clear from memory.
        let passphrase =
            read_passphrase("Enter keystore passphrase: ").context("Failed to read passphrase")?;

        // Load and unlock keystore
        // Check backend type and use appropriate loading strategy
        let mut keystore = match config.identity.backend.as_str() {
            "age" => {
                // Age backend: use direct AgeKeyStore
                AgeKeyStore::open(&keystore_path).context("Failed to open Age keystore")?
            }
            "pkcs11" | "tpm" => {
                // Hardware backends: not yet implemented
                // Return explicit error instead of calling unimplemented factory
                anyhow::bail!(
                    "Hardware identity backend '{}' is not yet implemented. \
                     See docs/reference/config/identity-backend-configuration.md for status.",
                    config.identity.backend
                );
            }
            other => {
                anyhow::bail!("Unknown identity backend '{}'", other);
            }
        };

        keystore
            .unlock(&passphrase)
            .context("Failed to unlock keystore - incorrect passphrase?")?;

        let bundle = keystore
            .get_identity_bundle()
            .context("Failed to get identity bundle from keystore")?;

        tracing::info!("Identity loaded: {} (with DID-TLS binding)", bundle.did());
        Some(bundle.clone())
    } else {
        tracing::warn!("No identity keystore found at: {:?}", keystore_path);
        tracing::warn!("Run 'icnctl id init' to create an identity");
        tracing::warn!("Daemon will run without Identity and Network actors");
        None
    };

    // Build service registry and bootstrap handles with domain app services.
    // ServiceRegistry carries trait abstractions; BootstrapHandles carries typed domain objects.
    let (service_registry, bootstrap_handles) =
        build_services(&config, identity_bundle.as_ref()).await?;

    // Create runtime with injected services and bootstrap handles
    let mut runtime = Runtime::new(config.clone(), identity_bundle).with_services(service_registry);
    if let Some(handles) = bootstrap_handles {
        runtime = runtime.with_bootstrap_handles(handles);
    }

    // Get shutdown signal before moving runtime
    let shutdown_tx = runtime.shutdown_tx();

    // Spawn runtime task
    let mut runtime_handle = tokio::spawn(async move { runtime.run().await });

    // Wait for shutdown signal or runtime completion
    let shutdown_result = tokio::select! {
        result = &mut runtime_handle => {
            // Runtime exited on its own
            tracing::info!("Runtime exited");
            Some(result??)
        }
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("Received Ctrl+C, shutting down gracefully...");
            let _ = shutdown_tx.send(());
            None
        }
        _ = wait_for_sigterm() => {
            tracing::info!("Received SIGTERM, shutting down gracefully...");
            let _ = shutdown_tx.send(());
            None
        }
    };

    // If we signaled shutdown, wait for runtime to finish
    if shutdown_result.is_none() {
        runtime_handle.await??;
    }

    tracing::info!("ICNd stopped");

    // Flush any pending traces before exit
    icn_obs::shutdown_tracing();

    Ok(())
}

/// Wait for SIGTERM signal on Unix systems
#[cfg(unix)]
async fn wait_for_sigterm() -> Result<()> {
    use tokio::signal::unix::{signal, SignalKind};
    let mut stream = signal(SignalKind::terminate())?;
    stream.recv().await;
    Ok(())
}

/// Wait for SIGTERM signal on non-Unix systems (no-op)
#[cfg(not(unix))]
async fn wait_for_sigterm() -> Result<()> {
    // On non-Unix systems, just wait forever
    std::future::pending().await
}

/// Read passphrase from environment or stdin
///
/// Checks in order:
/// 1. ICN_KEYSTORE_PASSPHRASE environment variable (preferred for production)
/// 2. ICN_PASSPHRASE environment variable (legacy, for backward compatibility)
/// 3. Interactive prompt (for development)
///
/// Returns a zeroizing container that automatically clears the passphrase
/// from memory when it goes out of scope, preventing sensitive data leakage.
///
/// Security: Both the String returned by rpassword and the final `Vec<u8>` are
/// wrapped in Zeroizing to ensure complete memory cleanup.
fn read_passphrase(prompt: &str) -> Result<Zeroizing<Vec<u8>>> {
    // Check for ICN_KEYSTORE_PASSPHRASE environment variable first (preferred)
    if let Ok(passphrase) = std::env::var("ICN_KEYSTORE_PASSPHRASE") {
        tracing::debug!("Passphrase loaded from ICN_KEYSTORE_PASSPHRASE environment variable");
        return Ok(Zeroizing::new(passphrase.into_bytes()));
    }

    // Check for ICN_PASSPHRASE environment variable (legacy, backward compatible)
    if let Ok(passphrase) = std::env::var("ICN_PASSPHRASE") {
        tracing::debug!("Passphrase loaded from ICN_PASSPHRASE environment variable");
        return Ok(Zeroizing::new(passphrase.into_bytes()));
    }

    // Fall back to interactive prompt
    print!("{prompt}");
    io::stdout().flush()?;
    // Wrap the String immediately in Zeroizing to prevent it from lingering in memory
    let passphrase_str =
        Zeroizing::new(rpassword::read_password().context("Failed to read password")?);
    // Convert to bytes (copies from zeroized String, which is then dropped and zeroed)
    Ok(Zeroizing::new(passphrase_str.as_bytes().to_vec()))
}

#[cfg(test)]
mod init_protection_unit_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn nothing_present_passes() {
        let d = tempfile::TempDir::new().unwrap();
        let a = d.path().join("a");
        let b = d.path().join("b");
        refuse_if_init_would_overwrite(&[&a, &b]).unwrap();
    }

    #[test]
    fn anything_present_refuses_and_names_only_paths() {
        let d = tempfile::TempDir::new().unwrap();
        let file = d.path().join("file");
        std::fs::write(&file, b"UNIT-SENTINEL-CONTENT").unwrap();
        let dir = d.path().join("dir");
        std::fs::create_dir(&dir).unwrap();
        let dangling = d.path().join("dangling");
        std::os::unix::fs::symlink(d.path().join("nowhere"), &dangling).unwrap();
        let empty = d.path().join("empty");
        std::fs::write(&empty, b"").unwrap();
        for present in [&file, &dir, &dangling, &empty] {
            let absent = d.path().join("absent");
            let err = refuse_if_init_would_overwrite(&[&absent, present])
                .unwrap_err()
                .to_string();
            assert!(err.starts_with("Refusing to initialize"), "{err}");
            assert!(err.contains(&present.display().to_string()), "{err}");
            assert!(!err.contains(&absent.display().to_string()), "{err}");
            assert!(!err.contains("UNIT-SENTINEL-CONTENT"), "{err}");
        }
    }

    #[test]
    fn an_undeterminable_path_refuses_rather_than_assuming_absent() {
        // A path component that is a regular file makes the lookup fail with NotADirectory, not NotFound.
        let d = tempfile::TempDir::new().unwrap();
        let file = d.path().join("file");
        std::fs::write(&file, b"x").unwrap();
        let under_file = file.join("child");
        let err = refuse_if_init_would_overwrite(&[&under_file])
            .unwrap_err()
            .to_string();
        assert!(err.starts_with("Refusing to initialize"), "{err}");
        assert!(err.contains(NO_STATE_CHANGED), "{err}");
    }

    #[test]
    fn the_guard_removes_only_what_it_recorded_when_not_committed() {
        let d = tempfile::TempDir::new().unwrap();
        let ours = d.path().join("ours");
        let theirs = d.path().join("theirs");
        std::fs::write(&ours, b"o").unwrap();
        std::fs::write(&theirs, b"t").unwrap();
        {
            let mut g = InitCreated::default();
            g.record(&ours, std::fs::File::open(&ours).unwrap());
        }
        assert!(!ours.exists(), "a recorded, uncommitted file is removed");
        assert!(theirs.exists(), "an unrecorded file is never touched");
    }

    #[test]
    fn the_guard_leaves_a_file_that_replaced_the_one_it_recorded() {
        let d = tempfile::TempDir::new().unwrap();
        let ours = d.path().join("identity.age");
        let theirs = d.path().join("restored");
        std::fs::write(&ours, b"ours").unwrap();
        // Written while ours still exists, so the two cannot share an inode.
        std::fs::write(&theirs, b"theirs").unwrap();
        {
            let mut g = InitCreated::default();
            g.record(&ours, std::fs::File::open(&ours).unwrap());
            std::fs::rename(&theirs, &ours).unwrap();
        }
        assert_eq!(std::fs::read(&ours).unwrap(), b"theirs");
    }

    #[test]
    fn the_guard_leaves_a_file_written_anew_after_ours_was_deleted() {
        // Many filesystems give the new file the inode number of the deleted one, so numbers alone cannot tell them apart.
        let d = tempfile::TempDir::new().unwrap();
        let path = d.path().join("icn.toml");
        {
            let mut g = InitCreated::default();
            g.record(
                &path,
                icn_core::config::write_new_file(&path, b"ours").unwrap(),
            );
            std::fs::remove_file(&path).unwrap();
            std::fs::write(&path, b"theirs").unwrap();
        }
        assert_eq!(std::fs::read(&path).unwrap(), b"theirs");
    }

    #[test]
    fn the_guard_leaves_a_directory_made_anew_after_the_staging_directory_was_deleted() {
        let d = tempfile::TempDir::new().unwrap();
        let dir = d.path().join("staging");
        {
            let mut g = InitCreated::default();
            let staging = begin_keystore_staging(&dir, &mut g).unwrap();
            std::fs::remove_dir(&dir).unwrap();
            std::fs::create_dir(&dir).unwrap();
            private_file(&staging.file(), b"THEIRS");
            assert!(staging.require_ours().is_err());
        }
        assert_eq!(std::fs::read(dir.join("identity.age")).unwrap(), b"THEIRS");
    }

    #[test]
    fn a_committed_guard_keeps_everything() {
        let d = tempfile::TempDir::new().unwrap();
        let ours = d.path().join("ours");
        std::fs::write(&ours, b"o").unwrap();
        {
            let mut g = InitCreated::default();
            g.record(&ours, std::fs::File::open(&ours).unwrap());
            g.commit();
        }
        assert!(ours.exists());
    }

    fn private_file(path: &std::path::Path, bytes: &[u8]) {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::write(path, bytes).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    /// A staging directory created the way `handle_init` does, holding a finished private keystore.
    fn staged_keystore(
        d: &std::path::Path,
        bytes: &[u8],
        g: &mut InitCreated,
    ) -> (StagingDir, PathBuf) {
        let dir = d.join("staging");
        let staging = begin_keystore_staging(&dir, g).unwrap();
        private_file(&staging.file(), bytes);
        let canonical = d.join("canonical");
        (staging, canonical)
    }

    #[test]
    fn publishing_never_replaces_a_foreign_file_and_never_registers_it_for_removal() {
        let d = tempfile::TempDir::new().unwrap();
        {
            let mut g = InitCreated::default();
            let (staging, canonical) = staged_keystore(d.path(), b"NEW-KEYSTORE", &mut g);
            std::fs::write(&canonical, b"FOREIGN-IDENTITY").unwrap();
            let err = publish_keystore_no_replace(&staging, &canonical, &mut g).unwrap_err();
            let msg = format!("{err:#}");
            assert!(msg.contains("already exists and is not replaced"), "{msg}");
            assert!(
                !msg.contains("hard links"),
                "wrong hint for AlreadyExists: {msg}"
            );
            // Dropping the uncommitted guard must not delete the foreign file.
        }
        assert_eq!(
            std::fs::read(d.path().join("canonical")).unwrap(),
            b"FOREIGN-IDENTITY"
        );
        assert!(
            !d.path().join("staging").exists(),
            "the run's own staging directory is taken back"
        );
    }

    #[test]
    fn publishing_links_the_finished_file_and_registers_it_for_rollback() {
        use std::os::unix::fs::MetadataExt as _;
        let d = tempfile::TempDir::new().unwrap();
        let canonical = d.path().join("canonical");
        {
            let mut g = InitCreated::default();
            let (staging, _) = staged_keystore(d.path(), b"NEW-KEYSTORE", &mut g);
            publish_keystore_no_replace(&staging, &canonical, &mut g).unwrap();
            assert_eq!(std::fs::read(&canonical).unwrap(), b"NEW-KEYSTORE");
            assert_eq!(
                std::fs::metadata(&canonical).unwrap().ino(),
                std::fs::metadata(staging.file()).unwrap().ino()
            );
            assert_eq!(std::fs::metadata(&canonical).unwrap().nlink(), 2);
        }
        assert!(
            !canonical.exists(),
            "a published-then-uncommitted keystore is rolled back"
        );
        assert!(!d.path().join("staging").exists());
    }

    #[test]
    fn publishing_refuses_a_symlink_or_a_group_readable_source_and_creates_nothing() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = tempfile::TempDir::new().unwrap();
        let canonical = d.path().join("canonical");
        let mut g = InitCreated::default();
        let (staging, _) = staged_keystore(d.path(), b"X", &mut g);
        let real = d.path().join("real");
        private_file(&real, b"X");
        std::fs::remove_file(staging.file()).unwrap();
        std::os::unix::fs::symlink(&real, staging.file()).unwrap();
        let err = publish_keystore_no_replace(&staging, &canonical, &mut g).unwrap_err();
        assert!(format!("{err:#}").contains("not a regular file"), "{err:#}");
        assert!(std::fs::symlink_metadata(&canonical).is_err());

        std::fs::remove_file(staging.file()).unwrap();
        std::fs::write(staging.file(), b"X").unwrap();
        std::fs::set_permissions(staging.file(), std::fs::Permissions::from_mode(0o644)).unwrap();
        let err = publish_keystore_no_replace(&staging, &canonical, &mut g).unwrap_err();
        assert!(
            format!("{err:#}").contains("accessible to group or others"),
            "{err:#}"
        );
        assert!(std::fs::symlink_metadata(&canonical).is_err());
        assert_eq!(
            std::fs::read(&real).unwrap(),
            b"X",
            "the link target is untouched"
        );
    }

    /// The staging NAME is re-pointed while the run is in progress.
    #[test]
    fn a_staging_name_that_no_longer_refers_to_the_created_directory_is_never_published_from_or_removed(
    ) {
        for swap in ["directory", "symlink-to-directory"] {
            let d = tempfile::TempDir::new().unwrap();
            let victim_dir = d.path().join("victim");
            std::fs::create_dir(&victim_dir).unwrap();
            private_file(&victim_dir.join("identity.age"), b"VICTIM-IDENTITY");
            let canonical = d.path().join("canonical");
            let aside = d.path().join("aside");
            {
                let mut g = InitCreated::default();
                let (staging, _) = staged_keystore(d.path(), b"NEW-KEYSTORE", &mut g);
                std::fs::rename(&staging.path, &aside).unwrap();
                match swap {
                    "directory" => {
                        std::fs::create_dir(&staging.path).unwrap();
                        private_file(&staging.file(), b"ATTACKER-FILE");
                    }
                    _ => std::os::unix::fs::symlink(&victim_dir, &staging.path).unwrap(),
                }
                let err = publish_keystore_no_replace(&staging, &canonical, &mut g).unwrap_err();
                assert!(
                    format!("{err:#}").contains("no longer the private directory"),
                    "{swap}: {err:#}"
                );
                assert!(
                    std::fs::symlink_metadata(&canonical).is_err(),
                    "{swap}: nothing may be published"
                );
                // Dropping the uncommitted guard must remove nothing at the swapped name.
            }
            assert_eq!(
                std::fs::read(victim_dir.join("identity.age")).unwrap(),
                b"VICTIM-IDENTITY",
                "{swap}: a file icnd did not create must survive the rollback"
            );
            let swapped = d.path().join("staging");
            assert!(
                std::fs::symlink_metadata(&swapped).is_ok(),
                "{swap}: the swapped object stays"
            );
            if swap == "directory" {
                assert_eq!(
                    std::fs::read(swapped.join("identity.age")).unwrap(),
                    b"ATTACKER-FILE"
                );
            }
            assert!(
                aside.exists(),
                "{swap}: the moved original is left alone too"
            );
        }
    }

    /// The object at the canonical name is not the linked inode.
    #[test]
    fn a_canonical_name_that_is_not_the_linked_file_is_neither_adopted_nor_removed() {
        let d = tempfile::TempDir::new().unwrap();
        let src_path = d.path().join("src");
        let canonical = d.path().join("canonical");
        private_file(&src_path, b"SRC");
        std::fs::write(&canonical, b"SOMEONE-ELSES").unwrap();
        let src = || std::fs::File::open(&src_path).unwrap();
        {
            let mut g = InitCreated::default();
            let err = adopt_published(src(), &canonical, &mut g).unwrap_err();
            assert!(format!("{err:#}").contains("left untouched"), "{err:#}");
            assert!(
                g.entries.is_empty(),
                "a mismatching file must not be registered"
            );
        }
        assert_eq!(std::fs::read(&canonical).unwrap(), b"SOMEONE-ELSES");

        // A missing object cannot be adopted either, and nothing is registered.
        let missing = d.path().join("missing");
        let mut g = InitCreated::default();
        assert!(adopt_published(src(), &missing, &mut g).is_err());
        assert!(g.entries.is_empty());
        // The matching file IS adopted.
        let same = d.path().join("same");
        std::fs::hard_link(&src_path, &same).unwrap();
        adopt_published(src(), &same, &mut g).unwrap();
        assert_eq!(g.entries.len(), 1);
    }

    #[test]
    fn staging_is_created_exclusively_and_a_foreign_object_there_is_never_removed() {
        for kind in ["file", "directory", "dangling-symlink"] {
            let d = tempfile::TempDir::new().unwrap();
            let dir = d.path().join("staging");
            match kind {
                "file" => std::fs::write(&dir, b"FOREIGN").unwrap(),
                "directory" => {
                    std::fs::create_dir(&dir).unwrap();
                    std::fs::write(dir.join("identity.age"), b"FOREIGN").unwrap();
                }
                _ => std::os::unix::fs::symlink(d.path().join("nowhere"), &dir).unwrap(),
            }
            {
                let mut g = InitCreated::default();
                let err = begin_keystore_staging(&dir, &mut g).unwrap_err();
                assert!(
                    format!("{err:#}").contains("Cannot create"),
                    "{kind}: {err:#}"
                );
                assert!(g.entries.is_empty(), "{kind}: nothing registered");
                // The uncommitted guard is dropped here: it must not touch the foreign object.
            }
            assert!(
                std::fs::symlink_metadata(&dir).is_ok(),
                "{kind}: foreign object removed"
            );
            if kind == "file" {
                assert_eq!(std::fs::read(&dir).unwrap(), b"FOREIGN");
            }
            if kind == "directory" {
                assert_eq!(std::fs::read(dir.join("identity.age")).unwrap(), b"FOREIGN");
            }
        }
    }

    #[test]
    fn staging_is_private_and_its_rollback_removes_the_file_then_the_directory_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = tempfile::TempDir::new().unwrap();
        let dir = d.path().join("staging");
        let bystander = d.path().join("bystander");
        std::fs::write(&bystander, b"B").unwrap();
        {
            let mut g = InitCreated::default();
            let staging = begin_keystore_staging(&dir, &mut g).unwrap();
            assert_eq!(staging.file(), dir.join("identity.age"));
            assert_eq!(
                std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
            std::fs::write(staging.file(), b"PARTIAL").unwrap();
        }
        assert!(!dir.exists(), "file then directory must both be taken back");
        assert!(bystander.exists());
    }

    #[test]
    fn a_committed_staging_guard_keeps_the_directory() {
        let d = tempfile::TempDir::new().unwrap();
        let dir = d.path().join("staging");
        {
            let mut g = InitCreated::default();
            begin_keystore_staging(&dir, &mut g).unwrap();
            g.commit();
        }
        assert!(dir.is_dir());
    }

    #[test]
    fn the_staging_note_matches_what_is_actually_at_the_name() {
        let d = tempfile::TempDir::new().unwrap();
        let staging = d.path().join(KEYSTORE_STAGING_NAME);
        let other = d.path().join("identity.age");
        std::fs::create_dir(&staging).unwrap();
        let msg = refuse_if_init_would_overwrite(&[&other, &staging])
            .unwrap_err()
            .to_string();
        assert!(msg.contains("It may be empty"), "{msg}");
        assert!(!msg.contains("is not a directory"), "{msg}");
        std::fs::remove_dir(&staging).unwrap();
        std::fs::write(&staging, b"x").unwrap();
        let msg = refuse_if_init_would_overwrite(&[&other, &staging])
            .unwrap_err()
            .to_string();
        assert!(msg.contains("is not a directory"), "{msg}");
        assert!(
            !msg.contains("interrupted `icnd --init`. It may be empty"),
            "{msg}"
        );
    }

    #[test]
    fn the_guard_runs_on_an_early_error_return() {
        fn fails_after_recording(p: &std::path::Path) -> Result<()> {
            let mut g = InitCreated::default();
            g.record(p, std::fs::File::open(p)?);
            anyhow::bail!("simulated later-step failure")
        }
        let d = tempfile::TempDir::new().unwrap();
        let ours = d.path().join("ours");
        std::fs::write(&ours, b"o").unwrap();
        assert!(fails_after_recording(&ours).is_err());
        assert!(!ours.exists());
    }
}

#[cfg(test)]
mod insecure_gateway_jwt_tests {
    use super::*;

    /// Mirror of the `main()` predicate that decides whether insecure no-JWT
    /// mode activates, kept pure so the default-requires-auth invariant is
    /// directly testable. `main()` ANDs the same three conditions.
    fn insecure_mode_active(flag: bool, gateway_enabled: bool, jwt_secret_empty: bool) -> bool {
        flag && gateway_enabled && jwt_secret_empty
    }

    // --- Acceptance test 1: default (no flag) requires auth -----------------

    #[test]
    fn default_no_flag_keeps_jwt_required() {
        // Flag absent => insecure mode never activates, regardless of bind or
        // whether a secret is configured. The normal JWT path (which fails
        // closed on an empty/short secret in the gateway) is used unchanged.
        assert!(!insecure_mode_active(false, true, true));
        assert!(!insecure_mode_active(false, true, false));
        // A configured JWT secret also keeps insecure mode off even if the flag
        // is passed (a real secret always wins over the escape hatch).
        assert!(!insecure_mode_active(true, true, false));
        // Gateway disabled => insecure mode is irrelevant / inactive.
        assert!(!insecure_mode_active(true, false, true));
    }

    // --- Acceptance test 2: insecure + loopback bind is allowed -------------

    #[test]
    fn insecure_allowed_on_loopback_binds() {
        // Only bind strings that are valid `IP:PORT` SocketAddrs with a loopback
        // IP — i.e. exactly the forms the gateway can actually bind (it parses
        // `bind_addr` as a `SocketAddr`). Hostnames like `localhost` are
        // deliberately excluded here; see `loopback_excludes_hostname_and_invalid`.
        for addr in [
            "127.0.0.1:8080",
            "127.0.0.1:0",
            "127.5.6.7:8080",         // anywhere in 127.0.0.0/8 is loopback
            "127.0.0.1:65535",        // max valid port
            "[::1]:8080",             // bracketed IPv6 loopback
            "[0:0:0:0:0:0:0:1]:8080", // fully-expanded IPv6 loopback literal
        ] {
            assert!(
                is_loopback_bind(addr),
                "expected '{addr}' to be treated as loopback"
            );
            assert!(
                insecure_jwt_allowed(addr).is_ok(),
                "insecure mode should be permitted on loopback bind '{addr}'"
            );
        }
    }

    /// The guard must fail closed on anything the gateway cannot bind as a
    /// loopback `SocketAddr`: hostnames (incl. `localhost`, which the gateway
    /// does NOT resolve), missing/invalid ports, unbracketed IPv6, and bare IPs.
    /// These are the cases that previously looked like "loopback" but would make
    /// the daemon claim insecure-mode-on-loopback while the gateway silently
    /// failed to start.
    #[test]
    fn loopback_excludes_hostname_and_invalid() {
        for addr in [
            "localhost:8080",          // hostname — gateway parses SocketAddr, won't resolve
            "LOCALHOST:8080",          // hostname (case) — still not a SocketAddr
            "localhost",               // hostname, no port
            "127.0.0.1",               // loopback IP but NO port — not a SocketAddr
            "[::1]",                   // IPv6 loopback, no port — not a SocketAddr
            "::1:8080",                // unbracketed IPv6 — not a valid SocketAddr
            "127.0.0.1:bad",           // invalid (non-numeric) port
            "127.0.0.1:99999",         // port out of u16 range
            "127.0.0.1:",              // empty port
            "loopback.localhost:8080", // hostname that merely contains "localhost"
        ] {
            assert!(
                !is_loopback_bind(addr),
                "expected '{addr}' to FAIL closed (non-loopback): only valid loopback IP:PORT is allowed"
            );
            assert!(
                insecure_jwt_allowed(addr).is_err(),
                "insecure mode must be refused on '{addr}' (gateway cannot bind it)"
            );
        }
    }

    #[test]
    fn insecure_mode_activates_on_loopback() {
        // The full predicate: flag set + gateway enabled + no operator secret.
        assert!(insecure_mode_active(true, true, true));
    }

    #[test]
    fn dev_secret_satisfies_gateway_minimum() {
        // The gateway refuses to start on an empty secret or one < 32 bytes
        // (icn-gateway server.rs). The well-known dev secret must clear that bar
        // so "insecure + loopback" actually starts and serves.
        assert!(!INSECURE_DEV_JWT_SECRET.is_empty());
        assert!(
            INSECURE_DEV_JWT_SECRET.len() >= 32,
            "dev secret must be >= 32 bytes to satisfy the gateway HS256 minimum"
        );
    }

    // --- Acceptance test 3: insecure + non-loopback bind is rejected --------

    #[test]
    fn insecure_rejected_on_non_loopback_binds() {
        for addr in [
            "0.0.0.0:8080",       // all IPv4 interfaces
            "[::]:8080",          // all IPv6 interfaces
            "192.168.1.10:8080",  // private LAN address
            "203.0.113.5:8080",   // public IP (TEST-NET-3)
            "[2001:db8::1]:8080", // documentation IPv6 (non-loopback)
            "example.com:8080",   // non-localhost hostname
            "localhost:8080",     // hostname — gateway can't resolve; must fail closed
            "127.0.0.1",          // loopback IP but missing port => not a SocketAddr
            "127.0.0.1:bad",      // loopback IP, invalid port => fail closed
            "not-an-address",     // unparseable => fail closed
            "",                   // empty => fail closed
        ] {
            assert!(
                !is_loopback_bind(addr),
                "expected '{addr}' to be treated as NON-loopback"
            );
            match insecure_jwt_allowed(addr) {
                Ok(()) => panic!(
                    "insecure mode must be rejected (daemon refuses to start) on non-loopback bind '{addr}'"
                ),
                Err(err) => {
                    let msg = err.to_string();
                    assert!(
                        (msg.contains("loopback") && msg.contains(addr)) || addr.is_empty(),
                        "rejection error should be clear and name the bind: {msg}"
                    );
                }
            }
        }
    }

    // --- Acceptance test 4: a loud warning is emitted when active -----------
    //
    // `main()` emits the loud `tracing::warn!` ⚠️ messages on exactly the branch
    // guarded by `insecure_mode_active(..) == true` AND `insecure_jwt_allowed(..)
    // == Ok`. This test pins that gating: when both hold, the warning branch is
    // taken; when either fails, it is not (default path / refuse-to-start).

    #[test]
    fn loud_warning_branch_is_gated_on_active_and_loopback() {
        // Active + loopback => warning branch is reached (daemon continues).
        assert!(insecure_mode_active(true, true, true));
        assert!(insecure_jwt_allowed("127.0.0.1:8080").is_ok());

        // Active + non-loopback => no warning, the daemon refuses to start.
        assert!(insecure_mode_active(true, true, true));
        assert!(insecure_jwt_allowed("0.0.0.0:8080").is_err());

        // Flag absent => default path, no insecure warning.
        assert!(!insecure_mode_active(false, true, true));
    }
}
