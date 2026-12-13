//! Native WASM runtime (EXT-01).
//!
//! Real [`wasmtime`] execution from inline WAT/WASM bytes: core modules
//! ([`ExtensionRuntime::compile_module`]) and component-model
//! descriptors ([`ExtensionRuntime::compile_component`], validated by
//! `Component::new` before anything is instantiated).
//!
//! Capabilities are host functions in `zug::host` (`net_fetch`,
//! `fs_read`, `clipboard_read`, `shell_exec`): the guest passes
//! `(ptr, len)` string args through its exported `memory`, the host
//! checks the [`CapabilityManifest`] and returns `0` (allowed) or `1`
//! (denied — fail-closed, never a trap for a mere missing declaration).
//! Every check is recorded in [`HostState::calls`] for the dry-run log.
//! Host functions perform no real I/O; they are pure gates + recorders.
//!
//! Execution is deterministically bounded: fuel
//! ([`RuntimeLimits::fuel`], `Config::consume_fuel`) and an epoch
//! deadline ([`RuntimeLimits::epoch_deadline_ticks`],
//! `Config::epoch_interruption` + [`ExtensionRuntime::tick_epoch`]). In
//! the launcher the host ticks the epoch once per `FakeClock` frame, so
//! a runaway extension traps instead of hanging the launcher.

use std::fmt;

use wasmtime::component::Component;
use wasmtime::{
    Caller, Config, Engine, FuncType, Instance, Linker, Memory, Module, Store, Val, ValType,
};

use crate::manifest::CapabilityManifest;

/// Deterministic execution bounds for one extension call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeLimits {
    /// Fuel consumed by one call before a trap (per-operation, fixed).
    pub fuel: u64,
    /// Epoch ticks beyond the current epoch before a trap.
    pub epoch_deadline_ticks: u64,
}

impl Default for RuntimeLimits {
    fn default() -> Self {
        Self {
            fuel: 1_000_000,
            epoch_deadline_ticks: 100,
        }
    }
}

impl RuntimeLimits {
    /// Bounds with an explicit fuel allowance.
    pub fn with_fuel(fuel: u64) -> Self {
        Self {
            fuel,
            ..Self::default()
        }
    }

    /// Bounds with an explicit epoch deadline.
    pub fn with_epoch_deadline(ticks: u64) -> Self {
        Self {
            epoch_deadline_ticks: ticks,
            ..Self::default()
        }
    }
}

/// One capability check seen inside the guest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostCall {
    /// Capability kind (`net`, `fs`, `clipboard`, `shell`).
    pub capability: String,
    /// The argument that was checked (host, path, or label).
    pub detail: String,
    /// Whether the manifest allowed it.
    pub allowed: bool,
}

/// Per-store host state: the manifest plus the dry-run call log.
#[derive(Clone, Debug)]
pub struct HostState {
    manifest: CapabilityManifest,
    calls: Vec<HostCall>,
    dropped: u64,
}

impl HostState {
    /// Builds a store state from a manifest.
    pub fn new(manifest: CapabilityManifest) -> Self {
        Self {
            manifest,
            calls: Vec::new(),
            dropped: 0,
        }
    }

    /// The manifest this store enforces.
    pub fn manifest(&self) -> &CapabilityManifest {
        &self.manifest
    }

    /// Recorded capability checks, in order. Bounded by
    /// [`MAX_HOST_CALLS`]; see [`HostState::dropped_calls`].
    pub fn calls(&self) -> &[HostCall] {
        &self.calls
    }

    /// How many checks were refused a log slot after the cap was hit.
    /// The guest controls the call rate, so the log is bounded on
    /// purpose; a non-zero count means the guest was noisy.
    pub fn dropped_calls(&self) -> u64 {
        self.dropped
    }

    /// Recorded checks filtered to one capability kind.
    pub fn calls_for(&self, capability: &str) -> Vec<&HostCall> {
        self.calls
            .iter()
            .filter(|call| call.capability == capability)
            .collect()
    }
}

/// Runtime error (compile, instantiate, trap, or host failure).
#[derive(Debug)]
pub struct RuntimeError(pub wasmtime::Error);

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Join the whole anyhow cause chain so trap reasons ("out of
        // fuel", "epoch deadline exceeded", "unknown import") survive
        // the backtrace context wasmtime wraps them in.
        let mut messages = self.chain_messages().into_iter();
        match messages.next() {
            Some(first) => write!(f, "runtime error: {first}"),
            None => f.write_str("runtime error"),
        }?;
        for message in messages {
            write!(f, ": {message}")?;
        }
        Ok(())
    }
}

impl std::error::Error for RuntimeError {}

impl From<wasmtime::Error> for RuntimeError {
    fn from(err: wasmtime::Error) -> Self {
        Self(err)
    }
}

impl RuntimeError {
    /// Cause-chain rendering used by [`fmt::Display`], top-down.
    fn chain_messages(&self) -> Vec<String> {
        let mut seen = Vec::new();
        for err in self.0.chain() {
            let message = err.to_string();
            if !seen.contains(&message) {
                seen.push(message);
            }
        }
        seen
    }

    fn chain_text(&self) -> String {
        self.chain_messages().join(": ").to_ascii_lowercase()
    }

    /// Whether this was a deterministic fuel trap.
    pub fn is_fuel_trap(&self) -> bool {
        self.chain_text().contains("fuel")
    }

    /// Whether this was an epoch-deadline trap. Wasmtime surfaces an
    /// exceeded epoch deadline as an `interrupt` trap (there is no
    /// async-cancellation path in this runtime), so either wording
    /// counts; the fuel test proves the interrupt is not exhaustion.
    pub fn is_epoch_trap(&self) -> bool {
        let text = self.chain_text();
        text.contains("interrupt") || text.contains("epoch")
    }
}

/// The `wasmtime` runtime bound to one extension's manifest.
pub struct ExtensionRuntime {
    engine: Engine,
    manifest: CapabilityManifest,
    limits: RuntimeLimits,
}

impl ExtensionRuntime {
    /// Builds a runtime (fuel + epoch enabled, component model on).
    pub fn new(manifest: CapabilityManifest, limits: RuntimeLimits) -> Result<Self, RuntimeError> {
        let mut config = Config::new();
        config.consume_fuel(true);
        config.epoch_interruption(true);
        config.wasm_component_model(true);
        let engine = Engine::new(&config).map_err(RuntimeError::from)?;
        Ok(Self {
            engine,
            manifest,
            limits,
        })
    }

    /// The manifest enforced for every instance from this runtime.
    pub fn manifest(&self) -> &CapabilityManifest {
        &self.manifest
    }

    /// The execution bounds applied to every instance.
    pub fn limits(&self) -> RuntimeLimits {
        self.limits
    }

    /// The engine behind this runtime (for [`ExtensionRuntime::tick_epoch`]).
    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Advances the epoch clock by one tick. The launcher calls this once
    /// per `FakeClock` frame; tests call it to trip the deadline
    /// deterministically without sleeping.
    pub fn tick_epoch(&self) {
        self.engine.increment_epoch();
    }

    /// Compiles a core module from WAT text or WASM binary. WAT is
    /// accepted because the `wat` feature is wired (`Module::new`
    /// sniffs the magic bytes).
    pub fn compile_module(&self, bytes: &[u8]) -> Result<Module, RuntimeError> {
        Module::new(&self.engine, bytes).map_err(RuntimeError::from)
    }

    /// Validates a component-model descriptor (WAT or binary). A core
    /// module, a half-written component, or garbage all fail here —
    /// before any instantiation — so a malformed descriptor never
    /// reaches the linker.
    pub fn compile_component(&self, bytes: &[u8]) -> Result<Component, RuntimeError> {
        Component::new(&self.engine, bytes).map_err(RuntimeError::from)
    }

    /// Instantiates a compiled module with the `zug::host` functions
    /// defined. Unknown imports are defined as traps so instantiation
    /// succeeds and the *call* traps loudly, instead of a silent
    /// substitute leaking through.
    pub fn instantiate(&self, module: &Module) -> Result<ExtensionInstance, RuntimeError> {
        let mut store = Store::new(&self.engine, HostState::new(self.manifest.clone()));
        store
            .set_fuel(self.limits.fuel)
            .map_err(RuntimeError::from)?;
        store.set_epoch_deadline(self.limits.epoch_deadline_ticks);
        store.epoch_deadline_trap();

        let mut linker = Linker::new(&self.engine);
        define_host_functions(&self.engine, &mut linker).map_err(RuntimeError::from)?;
        linker
            .define_unknown_imports_as_traps(module)
            .map_err(RuntimeError::from)?;
        let instance = linker
            .instantiate(&mut store, module)
            .map_err(RuntimeError::from)?;
        Ok(ExtensionInstance {
            engine: self.engine.clone(),
            store,
            instance,
            fuel: self.limits.fuel,
        })
    }

    /// Compiles and instantiates in one step (the common test path).
    pub fn compile_and_instantiate(&self, bytes: &[u8]) -> Result<ExtensionInstance, RuntimeError> {
        let module = self.compile_module(bytes)?;
        self.instantiate(&module)
    }
}

/// A live module instance plus its store/host state.
pub struct ExtensionInstance {
    engine: Engine,
    store: Store<HostState>,
    instance: Instance,
    /// Per-call fuel budget, re-armed before every [`ExtensionInstance::call`].
    fuel: u64,
}

impl ExtensionInstance {
    /// The engine behind this instance.
    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Fuel left in the current call's budget. `None` only when fuel
    /// metering is off, which this runtime never does.
    pub fn fuel_remaining(&mut self) -> Option<u64> {
        self.store.get_fuel().ok()
    }

    /// Read-only host state (manifest + recorded calls).
    pub fn state(&self) -> &HostState {
        self.store.data()
    }

    /// Mutable host state (tests seed capabilities here).
    pub fn state_mut(&mut self) -> &mut HostState {
        self.store.data_mut()
    }

    /// The exported `memory`, if the guest exported one.
    pub fn memory(&mut self) -> Option<Memory> {
        self.instance
            .get_export(&mut self.store, "memory")?
            .into_memory()
    }

    /// Writes a string into guest memory (test/data-segment helper).
    pub fn write_string(&mut self, ptr: usize, text: &str) -> Result<(), RuntimeError> {
        let memory = self
            .memory()
            .ok_or_else(|| RuntimeError(wasmtime::Error::msg("guest exports no memory")))?;
        memory
            .write(&mut self.store, ptr, text.as_bytes())
            .map_err(|err| RuntimeError(wasmtime::Error::msg(err.to_string())))?;
        Ok(())
    }

    /// Calls an exported function with `params`, returning raw results.
    /// `result_tys` must match the export's result types (I32/I64/F32/
    /// F64/V128/refs supported); pass `&[ValType::I32]` for `() -> i32`.
    pub fn call(
        &mut self,
        func: &str,
        params: &[Val],
        result_tys: &[ValType],
    ) -> Result<Vec<Val>, RuntimeError> {
        // `RuntimeLimits::fuel` is a per-call budget, so re-arm it before
        // every call: fuel set once at instantiation is a lifetime budget,
        // and a guest `start`/first command that burns it would leave every
        // later command on the same instance trapping "out of fuel" with no
        // error the user can act on.
        self.store.set_fuel(self.fuel).map_err(RuntimeError::from)?;
        let func = self
            .instance
            .get_func(&mut self.store, func)
            .ok_or_else(|| {
                RuntimeError(wasmtime::Error::msg(format!("unknown export {func:?}")))
            })?;
        let mut results: Vec<Val> = result_tys
            .iter()
            .map(|ty| default_val(ty.clone()))
            .collect::<Result<Vec<Val>, RuntimeError>>()?;
        func.call(&mut self.store, params, &mut results)
            .map_err(RuntimeError::from)?;
        Ok(results)
    }

    /// Calls an export of shape `() -> i32` (or `(i32, i32) -> i32` with
    /// [`Val::I32`] params) and unwraps the single `I32` result.
    pub fn call_i32(&mut self, func: &str, params: &[Val]) -> Result<i32, RuntimeError> {
        let results = self.call(func, params, &[ValType::I32])?;
        results
            .first()
            .and_then(Val::i32)
            .ok_or_else(|| RuntimeError(wasmtime::Error::msg("export did not return i32")))
    }

    /// Calls a `run`-style export that takes no parameters.
    pub fn run_i32(&mut self) -> Result<i32, RuntimeError> {
        self.call_i32("run", &[])
    }
}

fn default_val(ty: ValType) -> Result<Val, RuntimeError> {
    match ty {
        ValType::I32 => Ok(Val::I32(0)),
        ValType::I64 => Ok(Val::I64(0)),
        ValType::F32 => Ok(Val::F32(0)),
        ValType::F64 => Ok(Val::F64(0)),
        ValType::V128 => Ok(Val::V128(0u128.into())),
        other => Err(RuntimeError(wasmtime::Error::msg(format!(
            "unsupported result type {other:?}"
        )))),
    }
}

/// Host function module name (guest imports `zug::host::…`).
pub const HOST_MODULE: &str = "zug::host";
/// Text cap for a single guest string argument (fail-closed above).
const MAX_STRING_LEN: usize = 1024 * 1024;
/// Most capability checks kept per store. The guest controls the call
/// rate, so an unbounded log lets it allocate without limit (each entry
/// copies up to [`MAX_STRING_LEN`] bytes) inside one fuel budget.
pub const MAX_HOST_CALLS: usize = 4096;
/// Most `char`s of a guest argument kept in one log entry.
pub const MAX_HOST_CALL_DETAIL_CHARS: usize = 256;

fn define_host_functions(
    engine: &Engine,
    linker: &mut Linker<HostState>,
) -> Result<(), wasmtime::Error> {
    let ptr_len = FuncType::new(engine, [ValType::I32, ValType::I32], [ValType::I32]);
    linker.func_new(
        HOST_MODULE,
        "net_fetch",
        ptr_len.clone(),
        |mut caller, params, results| {
            gated_call(&mut caller, "net", params, results, |state, text| {
                state.manifest.allows_net(text)
            });
            Ok(())
        },
    )?;
    linker.func_new(
        HOST_MODULE,
        "fs_read",
        ptr_len.clone(),
        |mut caller, params, results| {
            gated_call(&mut caller, "fs", params, results, |state, text| {
                state.manifest.allows_fs(text)
            });
            Ok(())
        },
    )?;
    linker.func_new(
        HOST_MODULE,
        "shell_exec",
        ptr_len.clone(),
        |mut caller, params, results| {
            gated_call(&mut caller, "shell", params, results, |state, text| {
                state.manifest.allows_shell() && !text.is_empty()
            });
            Ok(())
        },
    )?;
    let no_args = FuncType::new(engine, [] as [ValType; 0], [ValType::I32]);
    linker.func_new(
        HOST_MODULE,
        "clipboard_read",
        no_args,
        |mut caller, _params, results| {
            let allowed = caller.data().manifest.allows_clipboard();
            record(&mut caller, "clipboard", "clipboard", allowed);
            results[0] = Val::I32(if allowed { 0 } else { 1 });
            Ok(())
        },
    )?;
    Ok(())
}

/// Shared body for `(ptr, len) -> i32` host functions: read the guest
/// string (invalid pointer/length fails closed to "denied"), check the
/// manifest, record the call, and return `0`/`1`.
fn gated_call(
    caller: &mut Caller<'_, HostState>,
    capability: &str,
    params: &[Val],
    results: &mut [Val],
    allowed_by: impl Fn(&HostState, &str) -> bool,
) {
    let text = read_string_arg(caller, params);
    let allowed = match &text {
        Some(text) => allowed_by(caller.data(), text),
        None => false,
    };
    record(
        caller,
        capability,
        text.as_deref().unwrap_or("<invalid pointer>"),
        allowed,
    );
    results[0] = Val::I32(if allowed { 0 } else { 1 });
}

fn record(caller: &mut Caller<'_, HostState>, capability: &str, detail: &str, allowed: bool) {
    let state = caller.data_mut();
    if state.calls.len() >= MAX_HOST_CALLS {
        state.dropped = state.dropped.saturating_add(1);
        return;
    }
    state.calls.push(HostCall {
        capability: capability.to_owned(),
        detail: truncate_detail(detail),
        allowed,
    });
}

/// Bounds one log entry to [`MAX_HOST_CALL_DETAIL_CHARS`] `char`s (never
/// splitting a UTF-8 sequence, so the record stays printable).
fn truncate_detail(detail: &str) -> String {
    match detail.char_indices().nth(MAX_HOST_CALL_DETAIL_CHARS) {
        Some((cut, _)) => detail[..cut].to_owned(),
        None => detail.to_owned(),
    }
}

fn read_string_arg(caller: &mut Caller<'_, HostState>, params: &[Val]) -> Option<String> {
    if params.len() < 2 {
        return None;
    }
    let ptr = params[0].i32()?;
    let len = params[1].i32()?;
    if ptr < 0 || len < 0 || len as usize > MAX_STRING_LEN {
        return None;
    }
    let memory = caller.get_export("memory")?.into_memory()?;
    let mut buf = vec![0u8; len as usize];
    memory.read(&*caller, ptr as usize, &mut buf).ok()?;
    String::from_utf8(buf).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NET_GUEST: &str = concat!(
        "(module ",
        "(import \"zug::host\" \"net_fetch\" (func $net (param i32 i32) (result i32))) ",
        "(memory (export \"memory\") 1) ",
        "(data (i32.const 0) \"https://api.github.com/repos\") ",
        "(func (export \"run\") (result i32) ",
        "(call $net (i32.const 0) (i32.const 28))) ",
        "(func (export \"addr\") (result i32) (i32.const 0)))",
    );

    const LOOP_GUEST: &str = concat!(
        "(module ",
        "(func (export \"run\") (result i32) ",
        "(loop $top (br $top)) ",
        "(i32.const 0)))",
    );

    const CORE_GUEST: &str = concat!(
        "(module ",
        "(func (export \"run\") (result i32) (i32.const 42)) ",
        "(func (export \"add\") (param i32 i32) (result i32) ",
        "(i32.add (local.get 0) (local.get 1))))",
    );

    fn plain_runtime() -> ExtensionRuntime {
        ExtensionRuntime::new(CapabilityManifest::default(), RuntimeLimits::default())
            .expect("runtime")
    }

    #[test]
    fn core_wat_executes_and_returns_expected_values() {
        let runtime = plain_runtime();
        let mut instance = runtime
            .compile_and_instantiate(CORE_GUEST.as_bytes())
            .expect("instantiate");
        assert_eq!(instance.run_i32().expect("call"), 42);
        let sum = instance
            .call_i32("add", &[Val::I32(20), Val::I32(22)])
            .expect("call");
        assert_eq!(sum, 42);
    }

    #[test]
    fn wasm_binary_module_executes_too() {
        let runtime = plain_runtime();
        let module = runtime
            .compile_module(CORE_GUEST.as_bytes())
            .expect("compile");
        // `serialize` emits a wasmtime precompile artifact (an ELF-native
        // code blob), so it round-trips through `deserialize`, not the
        // raw wasm path. Raw WASM/WAT both go through
        // `ExtensionRuntime::compile_module` (`Module::new` sniffs the
        // magic); this proves the artifact path instantiates identically.
        let binary = module.serialize().expect("serialize");
        // SAFETY: `binary` is the unmodified output of `Module::serialize`
        // on this very engine/process, exactly the input contract
        // `Module::deserialize` documents as safe.
        let module =
            unsafe { Module::deserialize(runtime.engine(), &binary) }.expect("deserialize");
        let mut instance = runtime
            .instantiate(&module)
            .expect("instantiate from binary");
        assert_eq!(instance.run_i32().expect("call"), 42);
    }

    #[test]
    fn undeclared_net_is_denied_fail_closed() {
        let runtime = plain_runtime();
        let mut instance = runtime
            .compile_and_instantiate(NET_GUEST.as_bytes())
            .expect("instantiate");
        assert_eq!(instance.run_i32().expect("call"), 1, "denied returns 1");
        let calls = instance.state().calls_for("net");
        assert_eq!(calls.len(), 1);
        assert!(!calls[0].allowed);
        assert_eq!(calls[0].detail, "https://api.github.com/repos");
    }

    #[test]
    fn declared_net_is_allowed() {
        let manifest = CapabilityManifest {
            id: "gh".to_owned(),
            version: "1.0.0".to_owned(),
            net_domains: vec!["api.github.com".to_owned()],
            ..CapabilityManifest::default()
        };
        let runtime = ExtensionRuntime::new(manifest, RuntimeLimits::default()).expect("runtime");
        let mut instance = runtime
            .compile_and_instantiate(NET_GUEST.as_bytes())
            .expect("instantiate");
        assert_eq!(instance.run_i32().expect("call"), 0, "allowed returns 0");
        let calls = instance.state().calls_for("net");
        assert_eq!(calls.len(), 1);
        assert!(calls[0].allowed);
    }

    #[test]
    fn fs_clipboard_and_shell_follow_their_flags() {
        const FLAGS_GUEST: &str = concat!(
            "(module ",
            "(import \"zug::host\" \"fs_read\" (func $fs (param i32 i32) (result i32))) ",
            "(import \"zug::host\" \"clipboard_read\" (func $clip (result i32))) ",
            "(import \"zug::host\" \"shell_exec\" (func $sh (param i32 i32) (result i32))) ",
            "(memory (export \"memory\") 1) ",
            "(data (i32.const 0) \"C:\\\\Users\\\\Sam\\\\notes\\\\a.md\") ",
            "(data (i32.const 128) \"echo hi\") ",
            "(func (export \"check_fs\") (result i32) ",
            "(call $fs (i32.const 0) (i32.const 23))) ",
            "(func (export \"check_clip\") (result i32) (call $clip)) ",
            "(func (export \"check_sh\") (result i32) ",
            "(call $sh (i32.const 128) (i32.const 7))))",
        );
        // Fully sandboxed: everything denied.
        let runtime = plain_runtime();
        let mut instance = runtime
            .compile_and_instantiate(FLAGS_GUEST.as_bytes())
            .expect("instantiate");
        assert_eq!(instance.call_i32("check_fs", &[]).expect("fs"), 1);
        assert_eq!(instance.call_i32("check_clip", &[]).expect("clip"), 1);
        assert_eq!(instance.call_i32("check_sh", &[]).expect("shell"), 1);
        assert_eq!(instance.state().calls().len(), 3);

        // Fully declared: everything allowed.
        let manifest = CapabilityManifest {
            id: "all".to_owned(),
            version: "1.0.0".to_owned(),
            fs_paths: vec![r"C:\Users\Sam\notes".to_owned()],
            clipboard: true,
            shell: true,
            ..CapabilityManifest::default()
        };
        let runtime = ExtensionRuntime::new(manifest, RuntimeLimits::default()).expect("runtime");
        let mut instance = runtime
            .compile_and_instantiate(FLAGS_GUEST.as_bytes())
            .expect("instantiate");
        assert_eq!(instance.call_i32("check_fs", &[]).expect("fs"), 0);
        assert_eq!(instance.call_i32("check_clip", &[]).expect("clip"), 0);
        assert_eq!(instance.call_i32("check_sh", &[]).expect("shell"), 0);
        assert!(instance.state().calls().iter().all(|call| call.allowed));
    }

    #[test]
    fn invalid_pointer_fails_closed_to_denied() {
        const BAD_GUEST: &str = concat!(
            "(module ",
            "(import \"zug::host\" \"net_fetch\" (func $net (param i32 i32) (result i32))) ",
            "(memory (export \"memory\") 1) ",
            "(func (export \"run\") (result i32) ",
            "(call $net (i32.const 65000) (i32.const 5000))))",
        );
        let mut manifest = CapabilityManifest::default();
        manifest.net_domains.push("api.github.com".to_owned());
        let runtime = ExtensionRuntime::new(manifest, RuntimeLimits::default()).expect("runtime");
        let mut instance = runtime
            .compile_and_instantiate(BAD_GUEST.as_bytes())
            .expect("instantiate");
        assert_eq!(
            instance.run_i32().expect("call"),
            1,
            "out-of-bounds is denied"
        );
        assert_eq!(instance.state().calls().len(), 1);
        assert!(!instance.state().calls()[0].allowed);
    }

    #[test]
    fn fuel_bounds_the_infinite_loop() {
        let runtime = ExtensionRuntime::new(
            CapabilityManifest::default(),
            RuntimeLimits::with_fuel(1000),
        )
        .expect("runtime");
        let mut instance = runtime
            .compile_and_instantiate(LOOP_GUEST.as_bytes())
            .expect("instantiate");
        let err = instance.run_i32().expect_err("loop must trap");
        assert!(err.is_fuel_trap(), "expected a fuel trap, got: {err}");
    }

    #[test]
    fn epoch_deadline_traps_the_loop_with_plenty_of_fuel() {
        let runtime = ExtensionRuntime::new(
            CapabilityManifest::default(),
            RuntimeLimits {
                fuel: 50_000_000,
                epoch_deadline_ticks: 1,
            },
        )
        .expect("runtime");
        let mut instance = runtime
            .compile_and_instantiate(LOOP_GUEST.as_bytes())
            .expect("instantiate");
        runtime.tick_epoch();
        let err = instance
            .run_i32()
            .expect_err("loop must trap at the epoch deadline");
        assert!(err.is_epoch_trap(), "expected an epoch trap, got: {err}");
    }

    /// Burns an arbitrary amount of fuel, then returns its iteration count.
    const SPIN_GUEST: &str = concat!(
        "(module ",
        "(func (export \"spin\") (param $n i32) (result i32) ",
        "(local $i i32) ",
        "(block $done (loop $l ",
        "(br_if $done (i32.ge_s (local.get $i) (local.get $n))) ",
        "(local.set $i (i32.add (local.get $i) (i32.const 1))) ",
        "(br $l))) ",
        "(local.get $i)))",
    );

    /// Calls `net_fetch("https://api.github.com")` `n` times.
    const SPAM_GUEST: &str = concat!(
        "(module ",
        "(import \"zug::host\" \"net_fetch\" (func $net (param i32 i32) (result i32))) ",
        "(memory (export \"memory\") 1) ",
        "(data (i32.const 0) \"https://api.github.com\") ",
        "(func (export \"spam\") (param $n i32) (result i32) ",
        "(local $i i32) ",
        "(block $done (loop $l ",
        "(br_if $done (i32.ge_s (local.get $i) (local.get $n))) ",
        "(drop (call $net (i32.const 0) (i32.const 22))) ",
        "(local.set $i (i32.add (local.get $i) (i32.const 1))) ",
        "(br $l))) ",
        "(local.get $i)))",
    );

    #[test]
    fn fuel_is_rearmed_for_every_call_on_the_same_instance() {
        // Regression (EXT audit F5/F35): fuel used to be a *lifetime*
        // budget, so one heavy call poisoned every later command.
        let budget = 50_000u64;
        let runtime = ExtensionRuntime::new(
            CapabilityManifest::default(),
            RuntimeLimits::with_fuel(budget),
        )
        .expect("runtime");
        let mut instance = runtime
            .compile_and_instantiate(SPIN_GUEST.as_bytes())
            .expect("instantiate");
        assert_eq!(
            instance
                .call_i32("spin", &[Val::I32(100)])
                .expect("first call"),
            100
        );
        let remaining = instance.fuel_remaining().expect("fuel metering is on");
        let used = budget.saturating_sub(remaining);
        assert!(used > 0, "the guest must consume fuel ({remaining} left)");
        // Enough calls that a cumulative budget would run dry.
        let calls = budget / used + 5;
        for round in 1..=calls {
            let result = instance.call_i32("spin", &[Val::I32(100)]);
            assert_eq!(
                result.unwrap_or_else(|err| panic!("call {round}/{calls} trapped: {err}")),
                100,
                "every call gets its own fuel budget"
            );
        }
        assert_eq!(instance.state().dropped_calls(), 0);
    }

    #[test]
    fn host_call_log_is_capped_and_details_truncated() {
        // Regression (EXT audit F19): the guest controls the call rate, so
        // the dry-run log must not grow without bound.
        let runtime = plain_runtime();
        let mut instance = runtime
            .compile_and_instantiate(SPAM_GUEST.as_bytes())
            .expect("instantiate");
        let total = MAX_HOST_CALLS + 64;
        assert_eq!(
            instance
                .call_i32("spam", &[Val::I32(total as i32)])
                .expect("spam call"),
            total as i32
        );
        let state = instance.state();
        assert_eq!(state.calls().len(), MAX_HOST_CALLS, "log stops at the cap");
        assert_eq!(state.dropped_calls(), 64, "overflow is counted, not stored");
        assert!(
            state
                .calls()
                .iter()
                .all(|call| call.detail == "https://api.github.com"),
            "short details are stored verbatim"
        );
        // A guest argument longer than the cap keeps only the prefix.
        let long_path = format!("c:/{}/", "n".repeat(MAX_HOST_CALL_DETAIL_CHARS * 2));
        let mut wide = runtime
            .compile_and_instantiate(
                format!(
                    "(module (import \"zug::host\" \"fs_read\" (func $fs (param i32 i32) (result i32))) \
                     (memory (export \"memory\") 2) \
                     (data (i32.const 0) \"{long_path}\") \
                     (func (export \"run\") (result i32) (call $fs (i32.const 0) (i32.const {}))))",
                    long_path.len()
                )
                .as_bytes(),
            )
            .expect("instantiate wide guest");
        assert_eq!(
            wide.run_i32().expect("call"),
            1,
            "undeclared path is denied"
        );
        let detail = &wide.state().calls()[0].detail;
        assert_eq!(detail.chars().count(), MAX_HOST_CALL_DETAIL_CHARS);
        assert!(
            long_path.starts_with(detail.as_str()),
            "the truncation keeps the guest's prefix"
        );
    }

    #[test]
    fn component_descriptors_validate_before_instantiation() {
        let runtime = plain_runtime();
        let component = runtime
            .compile_component(b"(component)")
            .expect("empty component validates");
        let _ = component;

        let core_as_component = runtime.compile_component(CORE_GUEST.as_bytes());
        assert!(core_as_component.is_err(), "core module is not a component");

        let garbage = runtime.compile_component(b"this is not wat");
        assert!(garbage.is_err(), "garbage must fail validation");
    }

    #[test]
    fn missing_import_traps_loudly_at_call_time() {
        const MISSING_GUEST: &str = concat!(
            "(module ",
            "(import \"env\" \"missing\" (func $missing (result i32))) ",
            "(func (export \"run\") (result i32) (call $missing)))",
        );
        let runtime = plain_runtime();
        let mut instance = runtime
            .compile_and_instantiate(MISSING_GUEST.as_bytes())
            .expect("unknown imports are trapped, not instantiated");
        let err = instance.run_i32().expect_err("call must trap");
        assert!(
            err.to_string()
                .to_ascii_lowercase()
                .contains("unknown import"),
            "got: {err}"
        );
    }

    #[test]
    fn unknown_export_fails_with_named_error() {
        let runtime = plain_runtime();
        let mut instance = runtime
            .compile_and_instantiate(CORE_GUEST.as_bytes())
            .expect("instantiate");
        let err = instance.call_i32("nope", &[]).expect_err("unknown export");
        assert!(
            err.to_string().contains("nope"),
            "error names the export: {err}"
        );
    }

    #[test]
    fn engine_handles_both_module_and_component_kinds() {
        let runtime = plain_runtime();
        assert!(runtime.compile_module(CORE_GUEST.as_bytes()).is_ok());
        assert!(runtime.compile_component(b"(component)").is_ok());
    }
}
