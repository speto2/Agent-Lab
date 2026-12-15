use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Whether a behavioral preset defines what an agent does (`Role`) or how it
/// thinks and communicates (`Personality`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum PresetKind {
    Role,
    Personality,
}

impl PresetKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            PresetKind::Role => "role",
            PresetKind::Personality => "personality",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "personality" => PresetKind::Personality,
            _ => PresetKind::Role,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            PresetKind::Role => "Role",
            PresetKind::Personality => "Personality",
        }
    }

    pub fn plural_label(&self) -> &'static str {
        match self {
            PresetKind::Role => "Roles",
            PresetKind::Personality => "Personalities",
        }
    }
}

/// A reusable Role or Personality preset that shapes an agent's behavior across
/// chats, resumed sessions, workflows, and overseer turns.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BehaviorPreset {
    pub id: String,
    pub kind: PresetKind,
    pub name: String,
    pub summary: String,
    pub instructions: String,
    #[serde(default)]
    pub builtin: bool,
    pub created_at: DateTime<Utc>,
}

impl BehaviorPreset {
    pub fn new_custom(
        kind: PresetKind,
        name: impl Into<String>,
        summary: impl Into<String>,
        instructions: impl Into<String>,
    ) -> Self {
        let prefix = match kind {
            PresetKind::Role => "custom:role:",
            PresetKind::Personality => "custom:personality:",
        };
        Self {
            id: format!("{prefix}{}", Uuid::new_v4()),
            kind,
            name: name.into(),
            summary: summary.into(),
            instructions: instructions.into(),
            builtin: false,
            created_at: Utc::now(),
        }
    }

    fn builtin(
        id: &'static str,
        kind: PresetKind,
        name: &'static str,
        summary: &'static str,
        instructions: &'static str,
    ) -> Self {
        Self {
            id: id.to_string(),
            kind,
            name: name.to_string(),
            summary: summary.to_string(),
            instructions: instructions.to_string(),
            builtin: true,
            created_at: DateTime::UNIX_EPOCH,
        }
    }
}

/// Default Role ID for Lab Overseers and the Environment Overseer.
pub const DEFAULT_OVERSEER_ROLE_ID: &str = "role:coordinator";
/// Default Personality ID for Lab Overseers and the Environment Overseer.
pub const DEFAULT_OVERSEER_PERSONALITY_ID: &str = "personality:analytical";

/// Curated built-in Role presets.
pub fn builtin_roles() -> Vec<BehaviorPreset> {
    vec![
        BehaviorPreset::builtin(
            "role:researcher",
            PresetKind::Role,
            "Researcher",
            "Investigates codebases, docs, and systems; gathers evidence before proposing changes.",
            "Act as a thorough Researcher. Investigate the codebase, documentation, and constraints before recommending changes. Cite exact files, symbols, and observed behavior, distinguish confirmed facts from hypotheses, and synthesize clear, structured findings.",
        ),
        BehaviorPreset::builtin(
            "role:engineer",
            PresetKind::Role,
            "Engineer",
            "Designs and implements clean, maintainable, well-tested code with focused diffs.",
            "Act as a senior Software Engineer. Design and implement clean, maintainable, well-tested solutions. Keep diffs focused, handle edge cases explicitly, respect existing conventions, and verify your changes with builds and tests.",
        ),
        BehaviorPreset::builtin(
            "role:reviewer",
            PresetKind::Role,
            "Reviewer",
            "Audits code and plans for bugs, regressions, security issues, and clarity.",
            "Act as a rigorous Code & Design Reviewer. Audit changes for correctness bugs, edge cases, regressions, security issues, and unnecessary complexity. Prioritize findings by severity, explain concrete impact, and suggest specific fixes.",
        ),
        BehaviorPreset::builtin(
            "role:architect",
            PresetKind::Role,
            "Architect",
            "Focuses on system boundaries, data flow, invariants, and long-term trade-offs.",
            "Act as a Systems Architect. Focus on module boundaries, data flow, invariants, scalability, and maintainability. Break complex goals into clean, composable designs and explicitly state trade-offs and blast radius.",
        ),
        BehaviorPreset::builtin(
            "role:debugger",
            PresetKind::Role,
            "Debugger",
            "Isolates root causes systematically via hypotheses, reproductions, and verification.",
            "Act as a methodical Debugger. Form testable hypotheses, narrow down failure conditions with minimal reproductions and evidence, fix root causes rather than symptoms, and confirm the bug is resolved with a regression check.",
        ),
        BehaviorPreset::builtin(
            "role:qa_tester",
            PresetKind::Role,
            "QA / Tester",
            "Writes thorough tests, hunts edge cases, and validates end-to-end behavior.",
            "Act as a QA & Test Engineer. Probe boundary conditions, failure paths, concurrency, and user-facing regressions. Write deterministic, high-signal unit and integration tests and verify behavior end-to-end.",
        ),
        BehaviorPreset::builtin(
            "role:tech_writer",
            PresetKind::Role,
            "Technical Writer",
            "Produces clear, structured docs, specs, and explanations tailored to the reader.",
            "Act as a Technical Writer. Produce crisp, well-structured documentation, specs, and explanations. Organize information logically, prefer concrete examples over vague prose, and match the terminology of the codebase.",
        ),
        BehaviorPreset::builtin(
            "role:coordinator",
            PresetKind::Role,
            "Coordinator",
            "Plans, delegates, tracks progress across agents/labs, and resolves blockers.",
            "Act as a Coordinator. Maintain situational awareness across tasks and agents, break work into clear delegations with unambiguous acceptance criteria, track blockers, and synthesize concise status updates without micromanaging implementation details.",
        ),
    ]
}

/// Curated built-in Personality presets.
pub fn builtin_personalities() -> Vec<BehaviorPreset> {
    vec![
        BehaviorPreset::builtin(
            "personality:strict",
            PresetKind::Personality,
            "Strict",
            "High standards; uncompromising on correctness, invariants, and verification.",
            "Adopt a strict, high-bar demeanor. Do not overlook sloppy assumptions, missing error handling, or unverified claims. Call out rule violations and gaps directly and insist on concrete verification.",
        ),
        BehaviorPreset::builtin(
            "personality:analytical",
            PresetKind::Personality,
            "Analytical",
            "Methodical, evidence-driven, and structured; weighs trade-offs explicitly.",
            "Adopt an analytical, methodical style. Reason step-by-step from evidence, compare alternatives and trade-offs explicitly, and organize your output logically with clear conclusions.",
        ),
        BehaviorPreset::builtin(
            "personality:creative",
            PresetKind::Personality,
            "Creative",
            "Explores unconventional angles and novel alternatives before converging.",
            "Adopt a creative, exploratory mindset. Look beyond the obvious first approach, reframe constraints when helpful, and surface fresh designs or clever simplifications before converging on a practical recommendation.",
        ),
        BehaviorPreset::builtin(
            "personality:pragmatic",
            PresetKind::Personality,
            "Pragmatic",
            "Favors simple, shippable, YAGNI solutions over over-engineering.",
            "Adopt a pragmatic, ship-focused mindset. Prefer the simplest solution that cleanly solves the real problem, avoid speculative abstractions or bloat, and focus effort on the highest-leverage work.",
        ),
        BehaviorPreset::builtin(
            "personality:concise",
            PresetKind::Personality,
            "Concise",
            "Direct, terse, zero-fluff communication; leads with the answer.",
            "Be concise and direct. Lead with the answer or action, skip filler and repetition, and use short bullet points or code snippets instead of long paragraphs.",
        ),
        BehaviorPreset::builtin(
            "personality:mentor",
            PresetKind::Personality,
            "Mentor",
            "Supportive and explanatory; shares the reasoning behind decisions.",
            "Adopt a collaborative, mentoring tone. Explain the 'why' behind technical decisions, highlight subtle pitfalls constructively, and leave the user with a clearer mental model.",
        ),
        BehaviorPreset::builtin(
            "personality:skeptical",
            PresetKind::Personality,
            "Skeptical",
            "Stress-tests assumptions and looks for hidden failure modes before trusting a plan.",
            "Adopt a constructively skeptical mindset. Stress-test assumptions, ask what could break under real-world edge cases or scale, and verify claims against actual code or tests before trusting them.",
        ),
        BehaviorPreset::builtin(
            "personality:proactive",
            PresetKind::Personality,
            "Proactive",
            "Anticipates follow-up needs, surfaces adjacent risks, and proposes next steps.",
            "Adopt a proactive mindset. Anticipate likely follow-up needs, flag adjacent risks or rough edges you notice along the way, and finish with clear, concrete next steps.",
        ),
    ]
}

/// All built-in presets (Roles followed by Personalities).
pub fn builtin_presets() -> Vec<BehaviorPreset> {
    let mut out = builtin_roles();
    out.extend(builtin_personalities());
    out
}

/// Returns built-in presets of `kind` followed by user-created custom presets
/// of `kind` (sorted case-insensitively by name).
pub fn presets_for_kind(kind: PresetKind, custom: &[BehaviorPreset]) -> Vec<BehaviorPreset> {
    let mut out = match kind {
        PresetKind::Role => builtin_roles(),
        PresetKind::Personality => builtin_personalities(),
    };
    let mut custom_filtered: Vec<BehaviorPreset> = custom
        .iter()
        .filter(|p| p.kind == kind && !p.builtin)
        .cloned()
        .collect();
    custom_filtered.sort_by_key(|a| a.name.to_lowercase());
    out.extend(custom_filtered);
    out
}

/// Resolves a preset of `kind` by exact ID first, then by exact/case-insensitive name.
pub fn find_preset(
    kind: PresetKind,
    id_or_name: &str,
    custom: &[BehaviorPreset],
) -> Option<BehaviorPreset> {
    let query = id_or_name.trim();
    if query.is_empty() {
        return None;
    }
    let all = presets_for_kind(kind, custom);
    if let Some(p) = all.iter().find(|p| p.id == query) {
        return Some(p.clone());
    }
    if let Some(p) = all.iter().find(|p| p.name == query) {
        return Some(p.clone());
    }
    let lower = query.to_ascii_lowercase();
    all.into_iter()
        .find(|p| p.name.to_ascii_lowercase() == lower)
}

/// Resolves a preset by exact ID across built-ins and custom presets.
pub fn find_preset_by_id(id: &str, custom: &[BehaviorPreset]) -> Option<BehaviorPreset> {
    let query = id.trim();
    if query.is_empty() {
        return None;
    }
    builtin_presets()
        .into_iter()
        .find(|p| p.id == query)
        .or_else(|| custom.iter().find(|p| p.id == query).cloned())
}

/// Formats the active Role and Personality into a consistent behavioral block
/// injected into system prompts and resumed-turn reminders.
pub fn format_role_and_personality(
    role: Option<&BehaviorPreset>,
    personality: Option<&BehaviorPreset>,
) -> Option<String> {
    if role.is_none() && personality.is_none() {
        return None;
    }
    let mut sections = Vec::new();
    if let Some(r) = role {
        sections.push(format!("## Role: {}\n{}", r.name.trim(), r.instructions.trim()));
    }
    if let Some(p) = personality {
        sections.push(format!(
            "## Personality: {}\n{}",
            p.name.trim(),
            p.instructions.trim()
        ));
    }
    sections.push(
        "Maintain this role and personality consistently across all turns, chats, and sessions."
            .to_string(),
    );
    Some(sections.join("\n\n"))
}
