//! Native WASM extension subsystem (`zug-ext`).
//!
//! Five features in one crate (AGENTS.md §1):
//!
//! * **EXT-01** — capability manifest ([`manifest`]) + real
//!   [`wasmtime`] core runtime with component-model descriptors
//!   ([`runtime`]). Every capability (`net` domains, `fs` paths,
//!   `clipboard`, `shell`) is declared in the manifest and enforced
//!   fail-closed by host checks; execution is bounded by deterministic
//!   fuel + epoch deadlines so extensions can never hang the launcher.
//! * **EXT-03** — pure declarative UI tree ([`ui`]): `List`, `Grid`,
//!   `Detail`, `Form`, `ActionPanel`, `MenuBarExtra`, `Table`, `Chart`,
//!   `KanbanLite`, plus inline result providers. The tree is UI-free
//!   (colours/sizes live in `zug-ui` tokens) and JSON-round-trippable.
//! * **EXT-04** — root search providers ([`search_provider`]): extension
//!   items map to [`zug_search::SearchItem`]s and rank through the
//!   blended `zug-search` pipeline with per-item fuzzy keywords and a
//!   ranking prior.
//! * **EXT-05** — extension events/hooks ([`events`]): clipboard change,
//!   foreground-app change, file-scope change, cron schedule (parsed and
//!   validated by [`cron::Schedule`], driven by [`zug_lab::FakeClock`]),
//!   hotkey, `zug://ext/…` deeplinks, and a subscription dispatcher.
//! * **EXT-06** — extension store & dev reload ([`store`]): install /
//!   update by tag from a local folder or a git-repo descriptor through
//!   the injectable [`store::RepoTransport`] trait (mocked offline in
//!   tests, zero network calls), SHA-256 manifest-signature verification
//!   (pure-Rust SHA-256, no extra crate), and dev-mode change detection.
//! * **EXT-07** — OAuth helper ([`oauth`]): PKCE (S256) + `state`
//!   validation, loopback HTTP callback on `127.0.0.1` (random port),
//!   `zug://oauth` deep-link parsing, and token refresh with tokens in
//!   Windows Credential Manager (`CredWriteW`/`CredReadW` behind
//!   `skip_if_dry_run`; secrets never logged).
//!
//! * **EXT-02** — Raycast `@raycast/api` compat ([`raycast_compat`]):
//!   NDJSON JSON-RPC stdio bridge + JS shim source, React-like UI
//!   nodes mapped onto [`ui`] views, and `Clipboard`/`LocalStorage`/
//!   `Cache`/`Toast`/`showHUD`/`Environment`/`getPreferenceValues`/
//!   `LaunchCommand`/`getFrontmostApplication`/`OAuth` host services.
//!
//! Git access uses the `RepoTransport` trait seam rather than a `gix`
//! dependency: a production transport can shell out to `git` or embed
//! `gix` behind the trait without the crate touching the network in
//! tests.

pub mod events;
pub mod manifest;
pub mod oauth;
pub mod raycast_compat;
pub mod runtime;
pub mod search_provider;
pub mod store;
pub mod ui;

pub use events::{
    parse_deeplink, parse_hotkey, CronTrigger, DeepLinkTarget, EventBus, EventKind, ExtensionEvent,
    HotkeyCombo, Subscription, TriggerOutcome,
};
pub use manifest::{normalize_host, normalize_path, CapabilityManifest, ManifestError};
pub use oauth::{
    base64url_decode, base64url_encode, exchange_code, generate_code_verifier, generate_state,
    is_valid_verifier, new_http_client, now_secs, oauth_credential_target, parse_callback_query,
    parse_oauth_deeplink, parse_query, percent_decode, percent_encode, pkce_challenge,
    refresh_tokens, validate_state, zeroize_bytes, CallbackParams, CredentialManagerTokenStore,
    DeterministicRandom, LoopbackReceiver, MemoryTokenStore, OAuthClient, OAuthConfig,
    OAuthDeepLink, PendingAuthorization, RandomBytes, SecretString, SystemRandom, TokenBundle,
    TokenError, TokenStore, PKCE_BYTES,
};
pub use raycast_compat::{
    extension_view_from_raycast_json, memory_pipe_pair, pipe_host,
    raycast_json_from_extension_view, CompatClipboard, CompatEnvironment, CompatError, CompatHost,
    CompatHud, CompatLauncher, CompatPreferences, CompatResult, CompatSession, CompatStore,
    CompatToastManager, FakeNode, FrontmostApp, HandshakeState, LaunchOutcome, NodeSpawnConfig,
    PipeClient, PipeHost, RpcNotification, RpcRequest, RpcResponse, StoreKind, Toast, ToastStyle,
    TransportMessage, DEFAULT_TIMEOUT_MS, IDLE_KILL_AFTER_SECS, JSONRPC_VERSION, PROTOCOL_VERSION,
    RAYCAST_SHIM_JS, SHIM_CAPABILITIES, SHIM_NAME, SPAWN_OPT_IN_ENV,
};
pub use runtime::{
    ExtensionInstance, ExtensionRuntime, HostCall, HostState, RuntimeError, RuntimeLimits,
};
pub use search_provider::{ExtensionItem, RootSearchProvider};
pub use store::{
    dev_reload_changes, manifest_signature, resolve_tag, sha256_hex, verify_signature,
    ExtensionStore, FetchedExtension, InstalledExtension, LocalFolderTransport, ManifestDiff,
    MockTransport, RepoTransport, StoreError,
};
pub use ui::{
    validate_form, Accessory, AccessoryKind, ActionPanel, ChartKind, ChartView, DetailView,
    ExtensionView, FormField, FormFieldKind, FormView, GridItem, GridView, InlineResult,
    InlineResultProvider, KanbanColumn, KanbanLite, ListItem, ListSection, ListView, MenuBarExtra,
    SearchListView, TableView, UiAction,
};
