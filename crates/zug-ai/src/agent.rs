//! Agent mode (AI-11): the multi-step tool-calling loop with an
//! approval gate for side-effect tools, retry on transient tool errors,
//! and a sandboxed code-runner abstraction.
//!
//! [`Agent`] runs [`AgentPlanner`] → (approval gate) → [`ToolRegistry`]
//! steps until the planner produces a final answer or the step budget
//! ([`StepBudget`]) runs out. Side-effect tools
//! ([`Tool::has_side_effects`](crate::tools::Tool::has_side_effects))
//! must pass an [`Approver`] first: [`Approval::Approve`] runs just
//! this call, [`Approval::Deny`] stops the run with the denial recorded,
//! and [`Approval::ApproveAll`] latches approval for the rest of the
//! run. A failed tool call ([`ToolOutcome::is_error`]) is retried up to
//! `max_retries` times, then offered to the planner as a visible step.
//!
//! The sandbox: [`CodeRunner`] runs generated code inside job-object
//! limits ([`SandboxLimits::job_object_descriptor`], a pure function
//! describing the `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` the runner
//! would apply). [`DryRunCodeRunner`] records the intent via
//! [`zug_platform::skip_if_dry_run`] and refuses under lab / dry-run,
//! so no code ever executes in tests; [`FakeCodeRunner`] is the offline
//! double. Nothing here touches the network or a live provider: the
//! planner is an injectable trait (tests use [`FakePlanner`]).

use std::sync::Mutex;

use crate::{
    tools::{ToolOutcome, ToolRegistry},
    AiError,
};

/// The planner's next move.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentAction {
    /// Call the tool `name` with `args`.
    CallTool {
        /// Tool name (must exist in the [`ToolRegistry`]).
        name: String,
        /// Tool arguments (JSON object).
        args: serde_json::Value,
    },
    /// The planner is done: produce the final answer text.
    FinalAnswer {
        /// The final answer.
        text: String,
    },
}

/// One completed step in the run (planner action + its outcome).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentStep {
    /// The action the planner asked for.
    pub action: AgentAction,
    /// What the tool returned (`None` for a final answer).
    pub outcome: Option<ToolOutcome>,
    /// How many attempts the tool call took (1 = first try succeeded).
    pub attempts: u32,
}

/// The loop's step budget: a hard cap on planner steps and a retry cap
/// per tool call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepBudget {
    /// Maximum number of tool steps before the run stops.
    pub max_steps: usize,
    /// Maximum attempts per tool call (1 = no retry).
    pub max_retries: u32,
}

impl Default for StepBudget {
    fn default() -> Self {
        Self {
            max_steps: 10,
            max_retries: 2,
        }
    }
}

impl StepBudget {
    /// Whether starting step number `step` (0-based) is still allowed.
    pub fn allows(&self, step: usize) -> bool {
        step < self.max_steps
    }
}

/// The approval verdict for one side-effect tool call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Approval {
    /// Run this call; ask again for the next side-effect call.
    Approve,
    /// Do not run this call; stop the run (denial recorded as a step).
    Deny,
    /// Run this call and every later side-effect call without asking.
    ApproveAll,
}

/// The approval gate: asks the human (or a scripted test double) before
/// a side-effect tool runs.
pub trait Approver: Send + Sync {
    /// Asks whether `tool_name` may run with `args`.
    fn approve(&self, tool_name: &str, args: &serde_json::Value) -> Approval;
}

/// Test approver: answers from a queue (`Approve` once it runs out).
pub struct FakeApprover {
    answers: Mutex<Vec<Approval>>,
    asked: Mutex<Vec<String>>,
}

impl FakeApprover {
    /// An approver answering `answers` in order.
    pub fn new(answers: Vec<Approval>) -> Self {
        Self {
            answers: Mutex::new(answers),
            asked: Mutex::new(Vec::new()),
        }
    }

    /// Tool names asked so far, in order.
    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().expect("fake approver asked").clone()
    }

    /// How many times approval was requested.
    pub fn ask_count(&self) -> usize {
        self.asked.lock().expect("fake approver asked").len()
    }
}

impl Approver for FakeApprover {
    fn approve(&self, tool_name: &str, _args: &serde_json::Value) -> Approval {
        self.asked
            .lock()
            .expect("fake approver asked")
            .push(tool_name.to_owned());
        let mut answers = self.answers.lock().expect("fake approver answers");
        if answers.is_empty() {
            Approval::Approve
        } else {
            answers.remove(0)
        }
    }
}

/// The loop's output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentResult {
    /// The final answer (the planner's last action, or the budget /
    /// denial notice).
    pub answer: String,
    /// Every step taken, in order.
    pub steps: Vec<AgentStep>,
    /// Whether the run ended by approval denial (vs. answer/budget).
    pub denied: bool,
}

/// The planning seam: given the steps so far, pick the next action.
/// Production renders these as provider tool calls; tests queue actions.
pub trait AgentPlanner: Send + Sync {
    /// Picks the next action after `steps` have run.
    fn next_action(&self, steps: &[AgentStep]) -> AgentAction;
}

/// Test planner: returns queued actions in order, then a final answer.
pub struct FakePlanner {
    actions: Mutex<Vec<AgentAction>>,
}

impl FakePlanner {
    /// A planner returning `actions` in order.
    pub fn new(actions: Vec<AgentAction>) -> Self {
        Self {
            actions: Mutex::new(actions),
        }
    }
}

impl AgentPlanner for FakePlanner {
    fn next_action(&self, _steps: &[AgentStep]) -> AgentAction {
        let mut actions = self.actions.lock().expect("fake planner");
        if actions.is_empty() {
            AgentAction::FinalAnswer {
                text: "Done (fake planner exhausted).".to_owned(),
            }
        } else {
            actions.remove(0)
        }
    }
}

/// The agent loop: planner → approval gate → tools, until the final
/// answer, a denial, or the step budget ends the run.
pub struct Agent<'a> {
    /// The tool registry the planner routes through.
    pub registry: &'a ToolRegistry,
    /// The planner.
    pub planner: &'a dyn AgentPlanner,
    /// The approval gate for side-effect tools.
    pub approver: &'a dyn Approver,
    /// Step / retry budget.
    pub budget: StepBudget,
}

impl<'a> Agent<'a> {
    /// A run with the registry, planner, approver and default budget.
    pub fn new(
        registry: &'a ToolRegistry,
        planner: &'a dyn AgentPlanner,
        approver: &'a dyn Approver,
    ) -> Self {
        Self {
            registry,
            planner,
            approver,
            budget: StepBudget::default(),
        }
    }

    /// Overrides the step / retry budget.
    pub fn with_budget(mut self, budget: StepBudget) -> Self {
        self.budget = budget;
        self
    }

    /// Runs the loop to completion (final answer, denial, or budget).
    pub fn run(&self) -> Result<AgentResult, AiError> {
        let mut steps: Vec<AgentStep> = Vec::new();
        let mut approve_all = false;
        let mut step = 0;
        loop {
            if !self.budget.allows(step) {
                return Ok(AgentResult {
                    answer: format!(
                        "Stopped: step budget of {} reached after {} step(s).",
                        self.budget.max_steps,
                        steps.len()
                    ),
                    steps,
                    denied: false,
                });
            }
            let action = self.planner.next_action(&steps);
            match action {
                AgentAction::FinalAnswer { text } => {
                    steps.push(AgentStep {
                        action: AgentAction::FinalAnswer { text: text.clone() },
                        outcome: None,
                        attempts: 0,
                    });
                    return Ok(AgentResult {
                        answer: text,
                        steps,
                        denied: false,
                    });
                }
                AgentAction::CallTool { name, args } => {
                    let side_effects = self
                        .registry
                        .descriptors()
                        .iter()
                        .find(|descriptor| descriptor.name == name)
                        .is_some_and(|descriptor| descriptor.side_effects);
                    if side_effects && !approve_all {
                        match self.approver.approve(&name, &args) {
                            Approval::Deny => {
                                steps.push(AgentStep {
                                    action: AgentAction::CallTool {
                                        name: name.clone(),
                                        args: args.clone(),
                                    },
                                    outcome: Some(ToolOutcome::error(
                                        "Denied by the user; tool not run.",
                                    )),
                                    attempts: 0,
                                });
                                return Ok(AgentResult {
                                    answer: format!(
                                        "Stopped: the user denied the `{name}` tool call."
                                    ),
                                    steps,
                                    denied: true,
                                });
                            }
                            Approval::Approve => {}
                            Approval::ApproveAll => {
                                approve_all = true;
                            }
                        }
                    }
                    let (outcome, attempts) = self.call_with_retry(&name, &args);
                    steps.push(AgentStep {
                        action: AgentAction::CallTool { name, args },
                        outcome: Some(outcome),
                        attempts,
                    });
                    step += 1;
                }
            }
        }
    }

    /// Calls `name` with `args`, retrying while the outcome is an error
    /// and attempts remain. Returns the last outcome and its attempt count.
    fn call_with_retry(&self, name: &str, args: &serde_json::Value) -> (ToolOutcome, u32) {
        let mut attempts = 0;
        loop {
            attempts += 1;
            let outcome = match self.registry.call(name, args) {
                Ok(outcome) => outcome,
                Err(err) => ToolOutcome::error(err.to_string()),
            };
            if !outcome.is_error || attempts >= self.budget.max_retries.max(1) {
                return (outcome, attempts);
            }
        }
    }
}

// ---- sandboxed code runner -------------------------------------------------

/// Limits a code run is confined to (the job-object descriptor below).
/// A pure data contract: the runner enforces it, tests assert on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SandboxLimits {
    /// Wall-clock budget for the run.
    pub wall_ms: u64,
    /// Maximum working-set in bytes (0 = the runner's default cap).
    pub memory_bytes: u64,
    /// Whether the process may be killed when a limit is hit.
    pub kill_on_close: bool,
    /// Whether the process must run with no UI and no network.
    pub no_network: bool,
    /// Whether the process gets only read-only file access.
    pub read_only_fs: bool,
}

impl Default for SandboxLimits {
    fn default() -> Self {
        Self {
            wall_ms: 10_000,
            memory_bytes: 512 * 1024 * 1024,
            kill_on_close: true,
            no_network: true,
            read_only_fs: true,
        }
    }
}

impl SandboxLimits {
    /// The `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` descriptor (as plain
    /// fields, so the struct is testable without Windows): user-time
    /// cap, per-process memory cap, and the kill-on-close flag.
    pub fn job_object_descriptor(&self) -> JobObjectDescriptor {
        JobObjectDescriptor {
            user_time_limit_100ns: self.wall_ms * 10_000,
            per_process_memory_bytes: self.memory_bytes,
            kill_on_close: self.kill_on_close,
            no_network: self.no_network,
            read_only_fs: self.read_only_fs,
        }
    }
}

/// The job-object limits a runner would apply (plain fields for tests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JobObjectDescriptor {
    /// CPU user-time cap (100 ns units, like `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`).
    pub user_time_limit_100ns: u64,
    /// Per-process memory cap in bytes.
    pub per_process_memory_bytes: u64,
    /// Kill the process when the job handle closes.
    pub kill_on_close: bool,
    /// No network access allowed.
    pub no_network: bool,
    /// Read-only filesystem.
    pub read_only_fs: bool,
}

/// The output of one code run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeOutput {
    /// Everything the code printed (stdout).
    pub stdout: String,
    /// Whether the run reported an error (non-zero exit / crash).
    pub is_error: bool,
    /// The exit code, when the runner reports one.
    pub exit_code: Option<i32>,
}

/// The code-execution seam: runs generated code inside [`SandboxLimits`].
/// Production spawns a job-object-limited process; tests use
/// [`FakeCodeRunner`], and lab never executes anything
/// ([`DryRunCodeRunner`]).
pub trait CodeRunner: Send + Sync {
    /// Runs `code` (language-tagged, e.g. `"python"`) under `limits`.
    fn run_code(
        &self,
        language: &str,
        code: &str,
        limits: &SandboxLimits,
    ) -> Result<CodeOutput, AiError>;
}

/// Test runner: records every run and answers from a queue.
pub struct FakeCodeRunner {
    runs: Mutex<Vec<(String, String, SandboxLimits)>>,
    outputs: Mutex<Vec<CodeOutput>>,
}

impl FakeCodeRunner {
    /// A runner answering with `outputs` in order.
    pub fn new(outputs: Vec<CodeOutput>) -> Self {
        Self {
            runs: Mutex::new(Vec::new()),
            outputs: Mutex::new(outputs),
        }
    }

    /// Every run request recorded, in order.
    pub fn runs(&self) -> Vec<(String, String, SandboxLimits)> {
        self.runs.lock().expect("fake code runner").clone()
    }
}

impl CodeRunner for FakeCodeRunner {
    fn run_code(
        &self,
        language: &str,
        code: &str,
        limits: &SandboxLimits,
    ) -> Result<CodeOutput, AiError> {
        self.runs.lock().expect("fake code runner").push((
            language.to_owned(),
            code.to_owned(),
            *limits,
        ));
        let mut outputs = self.outputs.lock().expect("fake code runner");
        if outputs.is_empty() {
            Ok(CodeOutput {
                stdout: "ok".to_owned(),
                is_error: false,
                exit_code: Some(0),
            })
        } else {
            Ok(outputs.remove(0))
        }
    }
}

/// Production-shape runner: records the job-object spawn through
/// [`zug_platform::skip_if_dry_run`] ("CreateProcessW" + the job limits)
/// and refuses under lab / dry-run — generated code never executes in
/// tests. The real spawn lands with the process runner; the dry-run
/// record is the assertion surface today.
#[derive(Debug, Default)]
pub struct DryRunCodeRunner;

impl DryRunCodeRunner {
    /// The dry-run runner (stateless).
    pub fn new() -> Self {
        Self
    }
}

impl CodeRunner for DryRunCodeRunner {
    fn run_code(
        &self,
        language: &str,
        code: &str,
        limits: &SandboxLimits,
    ) -> Result<CodeOutput, AiError> {
        let descriptor = limits.job_object_descriptor();
        // Dry-run detail names the language and the limits — never the
        // generated code itself (it may embed user data).
        let detail = format!(
            "language={language} code_len={} wall_ms={} mem={} kill={} nonet={} ro_fs={}",
            code.len(),
            limits.wall_ms,
            descriptor.per_process_memory_bytes,
            descriptor.kill_on_close,
            descriptor.no_network,
            descriptor.read_only_fs,
        );
        if zug_platform::skip_if_dry_run("CreateProcessW", detail) {
            return Err(AiError::offline("code execution blocked in dry-run/lab"));
        }
        Err(AiError::unsupported(
            "job-object process runner lands with the process launcher",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::FakeTool;

    fn registry_with(tools: Vec<std::sync::Arc<dyn crate::tools::Tool>>) -> ToolRegistry {
        let registry = ToolRegistry::new();
        for tool in tools {
            registry.register(tool);
        }
        registry
    }

    fn quiet_tool(name: &str, answers: Vec<ToolOutcome>) -> std::sync::Arc<FakeTool> {
        std::sync::Arc::new(FakeTool::new(name, false, answers))
    }

    fn side_effect_tool(name: &str, answers: Vec<ToolOutcome>) -> std::sync::Arc<FakeTool> {
        std::sync::Arc::new(FakeTool::new(name, true, answers))
    }

    #[test]
    fn multi_step_loop_runs_tools_until_final_answer() {
        let tool = quiet_tool("echo", vec![ToolOutcome::ok("one"), ToolOutcome::ok("two")]);
        let registry = registry_with(vec![tool.clone()]);
        let planner = FakePlanner::new(vec![
            AgentAction::CallTool {
                name: "echo".to_owned(),
                args: serde_json::json!({"n": 1}),
            },
            AgentAction::CallTool {
                name: "echo".to_owned(),
                args: serde_json::json!({"n": 2}),
            },
            AgentAction::FinalAnswer {
                text: "All done.".to_owned(),
            },
        ]);
        let approver = FakeApprover::new(vec![]);
        let result = Agent::new(&registry, &planner, &approver).run().unwrap();
        assert_eq!(result.answer, "All done.");
        assert_eq!(result.steps.len(), 3);
        assert_eq!(result.steps[0].outcome, Some(ToolOutcome::ok("one")));
        assert_eq!(result.steps[1].attempts, 1);
        assert_eq!(tool.call_count(), 2);
        // No side-effect tools → approval never asked.
        assert_eq!(approver.ask_count(), 0);
        assert!(!result.denied);
    }

    #[test]
    fn side_effect_tool_asks_approval_and_approve_runs_it() {
        let tool = side_effect_tool("delete", vec![ToolOutcome::ok("deleted")]);
        let registry = registry_with(vec![tool.clone()]);
        let planner = FakePlanner::new(vec![
            AgentAction::CallTool {
                name: "delete".to_owned(),
                args: serde_json::json!({}),
            },
            AgentAction::FinalAnswer {
                text: "gone".to_owned(),
            },
        ]);
        let approver = FakeApprover::new(vec![Approval::Approve]);
        let result = Agent::new(&registry, &planner, &approver).run().unwrap();
        assert_eq!(result.answer, "gone");
        assert_eq!(approver.asked(), vec!["delete"]);
        assert_eq!(tool.call_count(), 1);
    }

    #[test]
    fn denial_stops_the_run_without_calling_the_tool() {
        let tool = side_effect_tool("delete", vec![ToolOutcome::ok("deleted")]);
        let registry = registry_with(vec![tool.clone()]);
        let planner = FakePlanner::new(vec![
            AgentAction::CallTool {
                name: "delete".to_owned(),
                args: serde_json::json!({}),
            },
            AgentAction::FinalAnswer {
                text: "should never happen".to_owned(),
            },
        ]);
        let approver = FakeApprover::new(vec![Approval::Deny]);
        let result = Agent::new(&registry, &planner, &approver).run().unwrap();
        assert!(result.denied);
        assert!(result.answer.contains("denied"));
        assert_eq!(tool.call_count(), 0, "denied calls never run");
        assert_eq!(result.steps.len(), 1);
        assert_eq!(result.steps[0].attempts, 0);
    }

    #[test]
    fn approve_all_skips_later_gates() {
        let tool = side_effect_tool("delete", vec![ToolOutcome::ok("a"), ToolOutcome::ok("b")]);
        let registry = registry_with(vec![tool.clone()]);
        let planner = FakePlanner::new(vec![
            AgentAction::CallTool {
                name: "delete".to_owned(),
                args: serde_json::json!({"n": 1}),
            },
            AgentAction::CallTool {
                name: "delete".to_owned(),
                args: serde_json::json!({"n": 2}),
            },
            AgentAction::FinalAnswer {
                text: "both".to_owned(),
            },
        ]);
        let approver = FakeApprover::new(vec![Approval::ApproveAll]);
        let result = Agent::new(&registry, &planner, &approver).run().unwrap();
        assert_eq!(result.answer, "both");
        assert_eq!(
            approver.ask_count(),
            1,
            "ApproveAll asks once, then latches"
        );
        assert_eq!(tool.call_count(), 2);
    }

    #[test]
    fn transient_tool_errors_retry_up_to_the_cap() {
        let tool = quiet_tool(
            "flaky",
            vec![ToolOutcome::error("timeout"), ToolOutcome::ok("second try")],
        );
        let registry = registry_with(vec![tool.clone()]);
        let planner = FakePlanner::new(vec![
            AgentAction::CallTool {
                name: "flaky".to_owned(),
                args: serde_json::json!({}),
            },
            AgentAction::FinalAnswer {
                text: "ok".to_owned(),
            },
        ]);
        let approver = FakeApprover::new(vec![]);
        let result = Agent::new(&registry, &planner, &approver).run().unwrap();
        assert_eq!(result.steps[0].attempts, 2, "one retry happened");
        assert_eq!(result.steps[0].outcome, Some(ToolOutcome::ok("second try")));
        assert_eq!(tool.call_count(), 2);
    }

    #[test]
    fn exhausted_retries_surface_the_error_as_the_step() {
        let tool = quiet_tool(
            "down",
            vec![ToolOutcome::error("boom"), ToolOutcome::error("boom again")],
        );
        let registry = registry_with(vec![tool.clone()]);
        let planner = FakePlanner::new(vec![
            AgentAction::CallTool {
                name: "down".to_owned(),
                args: serde_json::json!({}),
            },
            AgentAction::FinalAnswer {
                text: "handled".to_owned(),
            },
        ]);
        let approver = FakeApprover::new(vec![]);
        let budget = StepBudget {
            max_steps: 5,
            max_retries: 2,
        };
        let result = Agent::new(&registry, &planner, &approver)
            .with_budget(budget)
            .run()
            .unwrap();
        assert_eq!(result.steps[0].attempts, 2, "capped at max_retries");
        assert_eq!(
            result.answer, "handled",
            "the planner saw the failure and answered"
        );
    }

    #[test]
    fn step_budget_stops_long_loops() {
        let tool = quiet_tool("spin", vec![]);
        let registry = registry_with(vec![tool.clone()]);
        let planner = FakePlanner::new(vec![
            AgentAction::CallTool {
                name: "spin".to_owned(),
                args: serde_json::json!({}),
            },
            AgentAction::CallTool {
                name: "spin".to_owned(),
                args: serde_json::json!({}),
            },
            AgentAction::FinalAnswer {
                text: "too late".to_owned(),
            },
        ]);
        let approver = FakeApprover::new(vec![]);
        let budget = StepBudget {
            max_steps: 1,
            max_retries: 1,
        };
        let result = Agent::new(&registry, &planner, &approver)
            .with_budget(budget)
            .run()
            .unwrap();
        assert!(result.answer.contains("budget"));
        assert_eq!(result.steps.len(), 1);
    }

    #[test]
    fn sandbox_limits_describe_the_job_object() {
        let limits = SandboxLimits::default();
        let descriptor = limits.job_object_descriptor();
        assert_eq!(descriptor.user_time_limit_100ns, 10_000 * 10_000);
        assert_eq!(descriptor.per_process_memory_bytes, 512 * 1024 * 1024);
        assert!(descriptor.kill_on_close);
        assert!(descriptor.no_network);
        assert!(descriptor.read_only_fs);
    }

    #[test]
    fn fake_runner_records_runs_and_answers_in_order() {
        let runner = FakeCodeRunner::new(vec![CodeOutput {
            stdout: "42".to_owned(),
            is_error: false,
            exit_code: Some(0),
        }]);
        let limits = SandboxLimits::default();
        let output = runner.run_code("python", "print(42)", &limits).unwrap();
        assert_eq!(output.stdout, "42");
        let runs = runner.runs();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].0, "python");
        assert_eq!(runs[0].1, "print(42)");
        assert_eq!(runs[0].2, limits);
    }

    #[test]
    fn dry_run_runner_records_intent_and_never_executes() {
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap();
        let prior = std::env::var_os("ZUG_DRY_RUN");
        let _ = zug_platform::log().take();
        std::env::set_var("ZUG_DRY_RUN", "1");
        let runner = DryRunCodeRunner::new();
        let err = runner
            .run_code(
                "python",
                "print('secret prompt data')",
                &SandboxLimits::default(),
            )
            .expect_err("dry-run must refuse to execute code");
        assert!(matches!(err, AiError::Offline(_)), "got: {err}");
        let log = zug_platform::log().take();
        match prior {
            Some(value) => std::env::set_var("ZUG_DRY_RUN", value),
            None => std::env::remove_var("ZUG_DRY_RUN"),
        }
        assert!(
            log.iter().any(|entry| entry.api == "CreateProcessW"),
            "dry-run must record the spawn intent: {log:?}"
        );
        assert!(
            !log.iter()
                .any(|entry| entry.detail.contains("secret prompt")),
            "the generated code must never land in the log"
        );
    }
}
