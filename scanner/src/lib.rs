//! Offline static analysis. This crate never executes input code.
mod artifacts;
mod deobfuscate;
mod dex;
mod grants;
mod inu_assets;
mod native;
mod pyc;
mod rules;
mod scan;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const RULESET_VERSION: &str = "1.2.0";
pub const MAX_BYTES: usize = 8 * 1024 * 1024;

/// Flow the model cannot follow. A plugin whose grants keep it inside the sandbox cannot act through it.
const FLOW_LIMITS: [&str; 15] = [
    "branch_body_not_resolved",
    "callback_budget_or_recursion",
    "callback_flow_approximate",
    "callback_flow_not_resolved",
    "callback_parameters_not_resolved",
    "control_flow_join_approximate",
    "control_flow_join_not_resolved",
    "destructuring_not_resolved",
    "expression_or_scope_not_modeled",
    "interprocedural_flow_not_resolved",
    "local_call_arguments_not_resolved",
    "local_call_budget_or_recursion",
    "nonlocal_assignment_not_resolved",
    "unmodeled_argument_data_flow",
    "unresolved_call_target",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
    Extera,
    Inu,
}

impl Engine {
    pub fn from_filename(filename: &str) -> Option<Self> {
        let s = filename.to_ascii_lowercase();
        if s.ends_with(".plugin") || s.ends_with(".py") {
            Some(Self::Extera)
        } else if s.ends_with(".inu.js") || s.ends_with(".js") {
            Some(Self::Inu)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Caution,
    Danger,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    #[default]
    None,
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Heuristic,
    Direct,
    LocalFlow,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub line: usize,
    pub column: usize,
    pub byte_start: usize,
    pub byte_end: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Finding {
    pub rule: String,
    pub severity: Severity,
    pub confidence: Confidence,
    pub category: String,
    pub symbol: String,
    pub message: String,
    pub location: Location,
    pub origins: Vec<Location>,
    pub artifact: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Block,
    Incomplete,
    Review,
    NoFindings,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Coverage {
    pub artifacts_total: usize,
    pub artifacts_incomplete: usize,
    pub functions_modeled: usize,
    pub callbacks_modeled: usize,
    pub dex_methods_decoded: usize,
    pub pyc_codes_decoded: usize,
    pub deobfuscated_layers: usize,
    pub unsupported_constructs: Vec<String>,
    pub unresolved: Vec<Unresolved>,
}

/// First root source line that raised a limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unresolved {
    pub reason: String,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub schema: u32,
    pub ruleset_version: String,
    pub sha256: String,
    pub engine: Option<Engine>,
    pub traversal_complete: bool,
    pub limits: Vec<String>,
    pub max_severity: Option<Severity>,
    #[serde(default)]
    pub risk_level: RiskLevel,
    pub decision: Decision,
    pub nodes_visited: usize,
    #[serde(default)]
    pub coverage: Coverage,
    pub findings: Vec<Finding>,
    pub artifacts: Vec<Artifact>,
    #[serde(skip)]
    pub(crate) contained: bool,
    #[serde(skip)]
    pub(crate) line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact {
    pub path: String,
    pub format: String,
    pub sha256: String,
    pub size: usize,
}

impl Report {
    pub fn cache_key(&self) -> String {
        format!(
            "{}:{:?}:{}:{}",
            self.ruleset_version,
            self.engine,
            self.artifacts
                .first()
                .map(|a| a.format.as_str())
                .unwrap_or("none"),
            self.sha256
        )
    }

    pub(crate) fn limit(&mut self, why: &str) {
        self.traversal_complete = false;
        if !self.limits.iter().any(|x| x == why) {
            self.limits.push(why.into());
        }
        if !self
            .coverage
            .unsupported_constructs
            .iter()
            .any(|x| x == why)
        {
            self.coverage.unsupported_constructs.push(why.into());
            if self.line > 0 {
                self.coverage.unresolved.push(Unresolved {
                    reason: why.into(),
                    line: self.line,
                });
            }
        }
    }

    pub(crate) fn add(&mut self, f: Finding) {
        if self.findings.len() >= 512 {
            self.limit("finding_limit");
        } else {
            self.findings.push(f);
        }
    }

    /// Structural consistency check, not an authenticity or safety proof.
    pub fn is_consistent(&self) -> bool {
        let digest_ok = |s: &str| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        if self.schema != 1
            || self.ruleset_version.is_empty()
            || !digest_ok(&self.sha256)
            || self.artifacts.is_empty()
            || self.artifacts.len() > 96
            || self.findings.len() > 512
            || self.artifacts[0].sha256 != self.sha256
            || self.artifacts[0].size > MAX_BYTES
            || self.traversal_complete != self.limits.is_empty()
        {
            return false;
        }
        let mut paths = BTreeSet::new();
        if self
            .artifacts
            .iter()
            .any(|a| !digest_ok(&a.sha256) || a.size > MAX_BYTES || !paths.insert(a.path.as_str()))
        {
            return false;
        }
        if self.findings.iter().any(|f| {
            !self.artifacts.iter().any(|a| {
                a.path == f.artifact
                    && f.location.byte_start <= f.location.byte_end
                    && f.location.byte_end <= a.size
            })
        }) {
            return false;
        }
        let max = self.findings.iter().map(|f| f.severity).max();
        let expected = if max == Some(Severity::Critical) {
            Decision::Block
        } else if !self.traversal_complete {
            Decision::Incomplete
        } else if max.is_some() {
            Decision::Review
        } else {
            Decision::NoFindings
        };
        self.max_severity == max && self.decision == expected
    }

    fn finish(&mut self) {
        if self.contained {
            self.limits.retain(|x| !FLOW_LIMITS.contains(&x.as_str()));
            self.traversal_complete = self.limits.is_empty();
        }
        self.findings.sort_by(|a, b| {
            (a.location.byte_start, &a.rule).cmp(&(b.location.byte_start, &b.rule))
        });
        self.max_severity = self.findings.iter().map(|f| f.severity).max();
        self.decision = if self.max_severity == Some(Severity::Critical) {
            Decision::Block
        } else if !self.traversal_complete {
            Decision::Incomplete
        } else if !self.findings.is_empty() {
            Decision::Review
        } else {
            Decision::NoFindings
        };
        self.risk_level = match self.max_severity {
            Some(Severity::Critical) => RiskLevel::Critical,
            Some(Severity::Danger) => RiskLevel::High,
            Some(Severity::Caution) => RiskLevel::Medium,
            Some(Severity::Info) => RiskLevel::Low,
            None => {
                if self.traversal_complete {
                    RiskLevel::None
                } else {
                    RiskLevel::Medium
                }
            }
        };
        self.coverage.artifacts_total = self.artifacts.len();
        self.coverage.artifacts_incomplete = self
            .artifacts
            .iter()
            .filter(|a| matches!(a.format.as_str(), "dex" | "pyc" | "elf" | "opaque"))
            .count();
        if !self.traversal_complete
            && self.coverage.artifacts_incomplete == 0
            && !self.artifacts.is_empty()
        {
            self.coverage.artifacts_incomplete = 1;
        }
    }
}

pub fn analyze(filename: &str, bytes: &[u8]) -> Report {
    analyze_inner(Engine::from_filename(filename), bytes, filename)
}

pub fn analyze_as(engine: Option<Engine>, bytes: &[u8]) -> Report {
    analyze_inner(engine, bytes, "root")
}

/// Produce a readable static Dalvik disassembly and structured summary for a DEX buffer.
/// Never executes input bytecode.
pub fn disassemble_dex(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_BYTES {
        return Err("input exceeds MAX_BYTES".into());
    }
    dex::disassemble(bytes)
}

/// Produce a readable static CPython bytecode disassembly for a `.pyc` buffer.
/// Never executes input bytecode.
pub fn disassemble_pyc(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_BYTES {
        return Err("input exceeds MAX_BYTES".into());
    }
    pyc::disassemble(bytes)
}

fn analyze_inner(engine: Option<Engine>, bytes: &[u8], filename: &str) -> Report {
    let mut r = Report {
        schema: 1,
        ruleset_version: RULESET_VERSION.into(),
        sha256: String::new(),
        engine,
        traversal_complete: true,
        limits: vec![],
        max_severity: None,
        risk_level: RiskLevel::None,
        decision: Decision::Incomplete,
        nodes_visited: 0,
        coverage: Coverage::default(),
        findings: vec![],
        artifacts: vec![],
        contained: false,
        line: 0,
    };
    if bytes.len() > MAX_BYTES {
        r.limit("source_size_limit");
        r.finish();
        return r;
    }
    r.sha256 = format!("{:x}", Sha256::digest(bytes));
    artifacts::run(engine, bytes, filename, &mut r);
    r.finish();
    r
}

#[derive(Debug, Serialize)]
pub struct Change {
    pub rule: String,
    pub symbol: String,
    pub severity: Severity,
    pub count: usize,
}

#[derive(Debug, Serialize)]
pub struct Diff {
    pub comparable: bool,
    pub added: Vec<Change>,
    pub removed: Vec<Change>,
    pub new_decision: Decision,
}

/// Line movement alone does not create a new finding. Counts preserve multiplicity.
pub fn diff(old: &Report, new: &Report) -> Diff {
    let counts = |r: &Report| {
        let mut m = BTreeMap::new();
        for f in &r.findings {
            *m.entry((
                f.rule.clone(),
                format!("{}:{}", f.artifact, f.symbol),
                f.severity,
            ))
            .or_insert(0usize) += 1;
        }
        m
    };
    let a = counts(old);
    let b = counts(new);
    let delta = |x: &BTreeMap<(String, String, Severity), usize>,
                 y: &BTreeMap<(String, String, Severity), usize>| {
        x.iter()
            .filter_map(|((rule, symbol, severity), count)| {
                let key = (rule.clone(), symbol.clone(), *severity);
                let n = count.saturating_sub(*y.get(&key).unwrap_or(&0));
                (n > 0).then(|| Change {
                    rule: rule.clone(),
                    symbol: symbol.clone(),
                    severity: *severity,
                    count: n,
                })
            })
            .collect::<Vec<_>>()
    };
    let comparable = old.is_consistent()
        && new.is_consistent()
        && old.schema == new.schema
        && old.ruleset_version == new.ruleset_version
        && old.engine == new.engine
        && old.traversal_complete
        && new.traversal_complete;
    Diff {
        comparable,
        added: delta(&b, &a),
        removed: delta(&a, &b),
        new_decision: new.decision,
    }
}
