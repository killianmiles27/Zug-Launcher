//! `cargo xtask spec <cmd>` — the feature spec lives in docs/spec/features/<ID>.md (YAML front matter + markdown).
//!
//!   spec check                      validate every feature file, dependencies, cycles, and the TOML spec files
//!   spec ready [--phase N] [--lane L] [--json]
//!                                   features whose dependencies are all done and that aren't started yet
//!   spec status <ID> <status>       set status (not-started | in-progress | in-review | blocked | done)
//!   spec show <ID>                  print one feature file
//!   spec index                      regenerate docs/spec/INDEX.md
//!
//!   check                           the gate: fmt, clippy, test, spec check, lab --selftest, perf --smoke, ui-lint
//!   lab --selftest                  real `zug.exe --lab` instances, isolated and focus-safe
//!   perf [--smoke] [--lab <name>]   budget probe (LAB-08): ephemeral instance, graded vs perf-budgets.toml
//!   ui-lint                         9-rule lint over a layout dump (LAB-04)
//!   golden [candidate]              perceptual golden-screenshot diff (LAB-06)
//!
//! The scenario runner arrives with LAB-05; golden screenshots ship here (LAB-06).

mod check;
mod golden;
mod lab;
mod perf;
mod ui_lint;

use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::{env, fs};

const STATUSES: &[&str] = &["not-started", "in-progress", "in-review", "blocked", "done"];
const PRIORITIES: &[&str] = &["P0", "P1", "P2", "P3"];
const LANES: &[&str] = &[
    "muse",
    "muse+sol-review",
    "hydrogen-design",
    "terra",
    "deepseek",
];
const VERIFY: &[&str] = &[
    "unit",
    "lab-scenario",
    "lab-dry-run",
    "lab-selftest",
    "ui-lint",
    "golden",
    "ranking-suite",
    "real-windows",
    "real-windows-admin",
];

#[derive(Deserialize)]
#[allow(dead_code)] // keywords & raycast_tier are validated by parsing; read by other tools
#[serde(deny_unknown_fields)]
struct Front {
    id: String,
    title: String,
    area: String,
    priority: String,
    phase: u8,
    status: String,
    #[serde(default)]
    depends_on: Vec<String>,
    #[serde(rename = "crate")]
    krate: String,
    lane: String,
    #[serde(default)]
    needs_admin: bool,
    #[serde(default)]
    verify: Vec<String>,
    #[serde(default)]
    keywords: Vec<String>,
    #[serde(default)]
    raycast_tier: Option<String>,
}

struct Feature {
    front: Front,
    path: PathBuf,
    body: String,
}

impl Feature {
    fn done_items(&self) -> (usize, usize) {
        let mut in_section = false;
        let (mut total, mut ticked) = (0, 0);
        for line in self.body.lines() {
            if line.starts_with("## ") {
                in_section = line.trim() == "## Done when";
                continue;
            }
            if in_section {
                let l = line.trim_start();
                if l.starts_with("- [ ]") {
                    total += 1;
                } else if l.starts_with("- [x]") || l.starts_with("- [X]") {
                    total += 1;
                    ticked += 1;
                }
            }
        }
        (ticked, total)
    }
}

fn root() -> PathBuf {
    // xtask lives in <root>/xtask
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn features_dir() -> PathBuf {
    root().join("docs/spec/features")
}

fn split_front(text: &str) -> Option<(&str, &str)> {
    let text = text.strip_prefix("---")?;
    let text = text
        .strip_prefix("\r\n")
        .or_else(|| text.strip_prefix('\n'))?;
    let end = text.find("\n---")?;
    let front = &text[..end];
    let rest = &text[end + 4..];
    Some((front, rest.trim_start_matches(['\r', '\n'])))
}

fn load() -> Result<Vec<Feature>, Vec<String>> {
    let mut errs = Vec::new();
    let mut out = Vec::new();
    let dir = features_dir();
    let mut entries: Vec<_> = match fs::read_dir(&dir) {
        Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| e.path()).collect(),
        Err(e) => return Err(vec![format!("cannot read {}: {e}", dir.display())]),
    };
    entries.sort();
    for path in entries {
        if path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let name = path.file_stem().unwrap().to_string_lossy().to_string();
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                errs.push(format!("{name}: unreadable: {e}"));
                continue;
            }
        };
        let Some((front, body)) = split_front(&text) else {
            errs.push(format!("{name}: missing --- front matter ---"));
            continue;
        };
        match serde_yaml::from_str::<Front>(front) {
            Ok(front) => out.push(Feature {
                front,
                path,
                body: body.to_string(),
            }),
            Err(e) => errs.push(format!("{name}: bad front matter: {e}")),
        }
    }
    if errs.is_empty() {
        Ok(out)
    } else {
        Err(errs)
    }
}

fn validate(feats: &[Feature]) -> Vec<String> {
    let mut errs = Vec::new();
    let ids: HashMap<&str, &Feature> = feats.iter().map(|f| (f.front.id.as_str(), f)).collect();
    if ids.len() != feats.len() {
        errs.push("duplicate feature ids".into());
    }
    for f in feats {
        let fr = &f.front;
        let stem = f.path.file_stem().unwrap().to_string_lossy();
        if stem != fr.id {
            errs.push(format!("{stem}: id '{}' does not match file name", fr.id));
        }
        if fr.title.trim().is_empty() || fr.area.trim().is_empty() || fr.krate.trim().is_empty() {
            errs.push(format!(
                "{}: title, area and crate must not be empty",
                fr.id
            ));
        }
        if !PRIORITIES.contains(&fr.priority.as_str()) {
            errs.push(format!(
                "{}: priority '{}' not in {PRIORITIES:?}",
                fr.id, fr.priority
            ));
        }
        if !(1..=5).contains(&fr.phase) {
            errs.push(format!("{}: phase {} not in 1..=5", fr.id, fr.phase));
        }
        if !STATUSES.contains(&fr.status.as_str()) {
            errs.push(format!(
                "{}: status '{}' not in {STATUSES:?}",
                fr.id, fr.status
            ));
        }
        if !LANES.contains(&fr.lane.as_str()) {
            errs.push(format!("{}: lane '{}' not in {LANES:?}", fr.id, fr.lane));
        }
        for v in &fr.verify {
            if !VERIFY.contains(&v.as_str()) {
                errs.push(format!("{}: verify '{v}' not in {VERIFY:?}", fr.id));
            }
        }
        for d in &fr.depends_on {
            match ids.get(d.as_str()) {
                None => errs.push(format!("{}: depends on unknown '{d}'", fr.id)),
                Some(dep) if fr.status == "done" && dep.front.status != "done" => {
                    errs.push(format!(
                        "{}: is done but dependency {d} is '{}'",
                        fr.id, dep.front.status
                    ))
                }
                _ => {}
            }
        }
        let (ticked, total) = f.done_items();
        if total == 0 {
            errs.push(format!("{}: '## Done when' has no checklist items", fr.id));
        }
        if fr.status == "done" && ticked != total {
            errs.push(format!(
                "{}: is done but only {ticked}/{total} Done-when items are ticked",
                fr.id
            ));
        }
    }
    // cycles (iterative DFS, colours: 0 white, 1 grey, 2 black)
    let mut colour: HashMap<&str, u8> = HashMap::new();
    for start in ids.keys() {
        if colour.get(start).copied().unwrap_or(0) != 0 {
            continue;
        }
        let mut stack: Vec<(&str, usize)> = vec![(start, 0)];
        let mut path: Vec<&str> = vec![start];
        colour.insert(start, 1);
        while let Some((node, i)) = stack.pop() {
            let deps = &ids[node].front.depends_on;
            if i < deps.len() {
                stack.push((node, i + 1));
                let next = deps[i].as_str();
                if !ids.contains_key(next) {
                    continue;
                }
                match colour.get(next).copied().unwrap_or(0) {
                    0 => {
                        colour.insert(next, 1);
                        stack.push((next, 0));
                        path.push(next);
                    }
                    1 => {
                        let from = path.iter().position(|p| *p == next).unwrap_or(0);
                        errs.push(format!(
                            "dependency cycle: {} -> {next}",
                            path[from..].join(" -> ")
                        ));
                    }
                    _ => {}
                }
            } else {
                colour.insert(node, 2);
                path.pop();
            }
        }
    }
    // structured spec files must parse
    for rel in [
        "docs/spec/design-tokens.toml",
        "docs/spec/perf-budgets.toml",
        "tests/ranking.toml",
    ] {
        let p = root().join(rel);
        match fs::read_to_string(&p) {
            Ok(t) => {
                if let Err(e) = t.parse::<toml::Table>() {
                    errs.push(format!("{rel}: invalid TOML: {e}"));
                }
            }
            Err(e) => errs.push(format!("{rel}: {e}")),
        }
    }
    errs.sort();
    errs.dedup();
    errs
}

fn ready<'a>(feats: &'a [Feature], phase: Option<u8>, lane: Option<&str>) -> Vec<&'a Feature> {
    let status: HashMap<&str, &str> = feats
        .iter()
        .map(|f| (f.front.id.as_str(), f.front.status.as_str()))
        .collect();
    let mut r: Vec<&Feature> = feats
        .iter()
        .filter(|f| f.front.status == "not-started")
        .filter(|f| {
            f.front
                .depends_on
                .iter()
                .all(|d| status.get(d.as_str()) == Some(&"done"))
        })
        .filter(|f| phase.is_none_or(|p| f.front.phase == p))
        .filter(|f| lane.is_none_or(|l| f.front.lane == l))
        .collect();
    r.sort_by(|a, b| {
        (
            a.front.phase,
            &a.front.priority,
            &a.front.krate,
            &a.front.id,
        )
            .cmp(&(
                b.front.phase,
                &b.front.priority,
                &b.front.krate,
                &b.front.id,
            ))
    });
    r
}

fn cmd_ready(feats: &[Feature], args: &[String]) -> ExitCode {
    let mut phase = None;
    let mut lane = None;
    let mut json = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--phase" => phase = it.next().and_then(|v| v.parse().ok()),
            "--lane" => lane = it.next().cloned(),
            "--json" => json = true,
            other => {
                eprintln!("unknown flag {other}");
                return ExitCode::from(2);
            }
        }
    }
    let r = ready(feats, phase, lane.as_deref());
    if json {
        let v: Vec<_> = r
            .iter()
            .map(|f| {
                serde_json::json!({
                    "id": f.front.id, "title": f.front.title, "priority": f.front.priority,
                    "phase": f.front.phase, "crate": f.front.krate, "lane": f.front.lane,
                    "needs_admin": f.front.needs_admin, "file": f.path.strip_prefix(root()).unwrap_or(&f.path),
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&v).unwrap());
    } else if r.is_empty() {
        println!("nothing ready (check `in-progress`/`blocked` items or run `spec check`)");
    } else {
        println!(
            "{:<9} {:<3} {:<2} {:<16} {:<26} TITLE",
            "ID", "P", "Ph", "LANE", "CRATE"
        );
        for f in r {
            let fr = &f.front;
            let admin = if fr.needs_admin { "  [admin]" } else { "" };
            println!(
                "{:<9} {:<3} {:<2} {:<16} {:<26} {}{admin}",
                fr.id, fr.priority, fr.phase, fr.lane, fr.krate, fr.title
            );
        }
    }
    ExitCode::SUCCESS
}

fn cmd_status(feats: &[Feature], args: &[String]) -> ExitCode {
    let (Some(id), Some(new)) = (args.first(), args.get(1)) else {
        eprintln!("usage: spec status <ID> <{}>", STATUSES.join("|"));
        return ExitCode::from(2);
    };
    if !STATUSES.contains(&new.as_str()) {
        eprintln!("status must be one of {STATUSES:?}");
        return ExitCode::from(2);
    }
    let Some(f) = feats.iter().find(|f| &f.front.id == id) else {
        eprintln!("no feature {id}");
        return ExitCode::from(1);
    };
    if new == "done" {
        let (t, n) = f.done_items();
        if t != n {
            eprintln!("{id}: only {t}/{n} Done-when items ticked — tick them (with evidence in Notes) first");
            return ExitCode::from(1);
        }
        let status: HashMap<&str, &str> = feats
            .iter()
            .map(|f| (f.front.id.as_str(), f.front.status.as_str()))
            .collect();
        let open: Vec<_> = f
            .front
            .depends_on
            .iter()
            .filter(|d| status.get(d.as_str()) != Some(&"done"))
            .collect();
        if !open.is_empty() {
            eprintln!("{id}: dependencies not done: {open:?}");
            return ExitCode::from(1);
        }
    }
    let text = fs::read_to_string(&f.path).unwrap();
    let mut replaced = false;
    let new_text: String = text
        .split_inclusive('\n')
        .map(|line| {
            if !replaced && line.starts_with("status:") {
                replaced = true;
                let eol = if line.ends_with("\r\n") { "\r\n" } else { "\n" };
                format!("status: {new}{eol}")
            } else {
                line.to_string()
            }
        })
        .collect();
    fs::write(&f.path, new_text).unwrap();
    println!("{id}: {} -> {new}", f.front.status);
    ExitCode::SUCCESS
}

fn cmd_index(feats: &[Feature]) -> ExitCode {
    let mut by_phase: BTreeMap<u8, Vec<&Feature>> = BTreeMap::new();
    for f in feats {
        by_phase.entry(f.front.phase).or_default().push(f);
    }
    let ready_ids: HashSet<&str> = ready(feats, None, None)
        .iter()
        .map(|f| f.front.id.as_str())
        .collect();
    let mut s = String::new();
    writeln!(
        s,
        "# Feature index\n\n_Generated by `cargo xtask spec index` — do not edit by hand._\n"
    )
    .unwrap();
    let count = |st: &str| feats.iter().filter(|f| f.front.status == st).count();
    writeln!(
        s,
        "**{} features** · done {} · in review {} · in progress {} · blocked {} · not started {} · ready now {}\n",
        feats.len(), count("done"), count("in-review"), count("in-progress"), count("blocked"), count("not-started"), ready_ids.len()
    )
    .unwrap();
    writeln!(s, "| Phase | Done | Total |\n|---|---|---|").unwrap();
    for (p, fs_) in &by_phase {
        let d = fs_.iter().filter(|f| f.front.status == "done").count();
        writeln!(s, "| {p} | {d} | {} |", fs_.len()).unwrap();
    }
    for (p, mut fs_) in by_phase {
        fs_.sort_by(|a, b| (&a.front.priority, &a.front.id).cmp(&(&b.front.priority, &b.front.id)));
        writeln!(s, "\n## Phase {p}\n\n| ID | Title | P | Status | Lane | Crate | Depends on |\n|---|---|---|---|---|---|---|").unwrap();
        for f in fs_ {
            let fr = &f.front;
            let st = if ready_ids.contains(fr.id.as_str()) {
                "ready".to_string()
            } else {
                fr.status.clone()
            };
            let (t, n) = f.done_items();
            let prog = if fr.status == "done" || n == 0 {
                String::new()
            } else {
                format!(" ({t}/{n})")
            };
            writeln!(
                s,
                "| [{id}](features/{id}.md) | {} | {} | {st}{prog} | {} | {} | {} |",
                fr.title.replace('|', "\\|"),
                fr.priority,
                fr.lane,
                fr.krate,
                if fr.depends_on.is_empty() {
                    "-".into()
                } else {
                    fr.depends_on.join(", ")
                },
                id = fr.id
            )
            .unwrap();
        }
    }
    let out = root().join("docs/spec/INDEX.md");
    fs::write(&out, s).unwrap();
    println!("wrote {}", out.strip_prefix(root()).unwrap().display());
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("spec") => spec_main(&args[1..]),
        Some("lab") => lab::main(&args[1..]),
        Some("perf") => perf::main(&args[1..]),
        Some("check") => check::main(),
        Some("ui-lint") => ui_lint::main(&args[1..]),
        Some("golden") => golden::main(&args[1..]),
        _ => {
            eprintln!("usage: cargo xtask <spec|check|lab|perf|ui-lint|golden> ...");
            eprintln!("  spec <check|ready|status|show|index> ...");
            eprintln!("  check                    fmt, clippy, test, spec check, lab --selftest, perf --smoke, ui-lint");
            eprintln!(
                "  lab --selftest           lab-mode self-test (real zug.exe --lab instances)"
            );
            eprintln!(
                "  perf [--smoke]           budget probe: ephemeral lab instance vs perf-budgets.toml (LAB-08)"
            );
            eprintln!(
                "  ui-lint [file] [--lab <name>]  layout lint over design-tokens.toml (LAB-04)"
            );
            eprintln!(
                "  golden [candidate]           golden-screenshot diffs, --bless accepts (LAB-06)"
            );
            ExitCode::from(2)
        }
    }
}

fn spec_main(args: &[String]) -> ExitCode {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let rest = &args[1..];
    let feats = match load() {
        Ok(f) => f,
        Err(errs) => {
            for e in errs {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    match sub {
        "check" => {
            let errs = validate(&feats);
            for e in &errs {
                eprintln!("error: {e}");
            }
            if errs.is_empty() {
                println!("spec ok: {} features", feats.len());
                ExitCode::SUCCESS
            } else {
                eprintln!("{} problem(s)", errs.len());
                ExitCode::from(1)
            }
        }
        "ready" => cmd_ready(&feats, rest),
        "status" => cmd_status(&feats, rest),
        "index" => cmd_index(&feats),
        "show" => match rest
            .first()
            .and_then(|id| feats.iter().find(|f| &f.front.id == id))
        {
            Some(f) => {
                print!("{}", fs::read_to_string(&f.path).unwrap());
                ExitCode::SUCCESS
            }
            None => {
                eprintln!("usage: spec show <ID> (unknown id)");
                ExitCode::from(1)
            }
        },
        _ => {
            eprintln!("usage: cargo xtask spec <check|ready|status|show|index> ...");
            ExitCode::from(2)
        }
    }
}
