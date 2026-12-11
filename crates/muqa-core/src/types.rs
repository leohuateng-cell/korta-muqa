//! Shared DTOs, epistemic enums, and concept normalization utilities for KORTA-MUQA.

use serde::{Deserialize, Serialize};

use crate::nars::{TruthStatus, TruthValue};

/// Origin class of a piece of evidence ingested into MUQA.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SourceKind {
    DirectHostSensor,
    WikipediaRu,
    WikipediaEn,
    Wikidata,
    OpenAlex,
    GitHubRepo,
    RfcStandard,
    ArxivPaper,
    TechnicalDoc,
    LiveExperiment,
    InferenceNars,
    DreamAbstraction,
    UserClaim,
}

impl SourceKind {
    /// Stable storage identifier.
    pub fn as_str(&self) -> &'static str {
        match self {
            SourceKind::DirectHostSensor => "DirectHostSensor",
            SourceKind::WikipediaRu => "WikipediaRu",
            SourceKind::WikipediaEn => "WikipediaEn",
            SourceKind::Wikidata => "Wikidata",
            SourceKind::OpenAlex => "OpenAlex",
            SourceKind::GitHubRepo => "GitHubRepo",
            SourceKind::RfcStandard => "RfcStandard",
            SourceKind::ArxivPaper => "ArxivPaper",
            SourceKind::TechnicalDoc => "TechnicalDoc",
            SourceKind::LiveExperiment => "LiveExperiment",
            SourceKind::InferenceNars => "InferenceNars",
            SourceKind::DreamAbstraction => "DreamAbstraction",
            SourceKind::UserClaim => "UserClaim",
        }
    }

    /// Parses a stored source kind string lossily.
    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim() {
            "DirectHostSensor" | "host_sensor" | "host" => SourceKind::DirectHostSensor,
            "WikipediaRu" | "wikipedia_ru" | "ruwiki" => SourceKind::WikipediaRu,
            "WikipediaEn" | "wikipedia_en" | "enwiki" => SourceKind::WikipediaEn,
            "Wikidata" | "wikidata" | "wd" => SourceKind::Wikidata,
            "OpenAlex" | "openalex" | "oa" => SourceKind::OpenAlex,
            "GitHubRepo" | "github_repo" | "github" => SourceKind::GitHubRepo,
            "RfcStandard" | "rfc" => SourceKind::RfcStandard,
            "ArxivPaper" | "arxiv" => SourceKind::ArxivPaper,
            "TechnicalDoc" | "tech_doc" | "doc" => SourceKind::TechnicalDoc,
            "LiveExperiment" | "live_experiment" | "experiment" => SourceKind::LiveExperiment,
            "InferenceNars" | "nars" | "inference" => SourceKind::InferenceNars,
            "DreamAbstraction" | "dream" => SourceKind::DreamAbstraction,
            _ => SourceKind::UserClaim,
        }
    }

    /// Human-readable Russian label.
    pub fn display_ru(&self) -> &'static str {
        match self {
            SourceKind::DirectHostSensor => "Прямой датчик ПК",
            SourceKind::WikipediaRu => "Википедия (RU)",
            SourceKind::WikipediaEn => "Wikipedia (EN)",
            SourceKind::Wikidata => "Викиданные (Wikidata)",
            SourceKind::OpenAlex => "OpenAlex (наука)",
            SourceKind::GitHubRepo => "GitHub (код)",
            SourceKind::RfcStandard => "Стандарт RFC",
            SourceKind::ArxivPaper => "Научная статья arXiv",
            SourceKind::TechnicalDoc => "Техническая документация",
            SourceKind::LiveExperiment => "Живой эксперимент",
            SourceKind::InferenceNars => "Логический вывод NARS",
            SourceKind::DreamAbstraction => "Абстракция сна",
            SourceKind::UserClaim => "Утверждение пользователя",
        }
    }

    /// Cognitive phase label associated with this source kind for thought logs.
    pub fn phase_label(&self) -> &'static str {
        match self {
            SourceKind::DirectHostSensor => "host_scan",
            SourceKind::WikipediaRu
            | SourceKind::WikipediaEn
            | SourceKind::Wikidata
            | SourceKind::OpenAlex
            | SourceKind::GitHubRepo
            | SourceKind::RfcStandard
            | SourceKind::ArxivPaper
            | SourceKind::TechnicalDoc => "web_explore",
            SourceKind::LiveExperiment => "experiment",
            SourceKind::InferenceNars | SourceKind::DreamAbstraction => "dream",
            SourceKind::UserClaim => "user",
        }
    }
}

/// Directed semantic relation predicates in the MUQA causal hypergraph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RelationPredicate {
    IsA,
    PartOf,
    Uses,
    Causes,
    ConnectsTo,
    RunsOn,
    MeasuredAs,
    RelatedTo,
    Contradicts,
}

impl RelationPredicate {
    /// Stable machine identifier stored in SQLite.
    pub fn as_str(&self) -> &'static str {
        match self {
            RelationPredicate::IsA => "IsA",
            RelationPredicate::PartOf => "PartOf",
            RelationPredicate::Uses => "Uses",
            RelationPredicate::Causes => "Causes",
            RelationPredicate::ConnectsTo => "ConnectsTo",
            RelationPredicate::RunsOn => "RunsOn",
            RelationPredicate::MeasuredAs => "MeasuredAs",
            RelationPredicate::RelatedTo => "RelatedTo",
            RelationPredicate::Contradicts => "Contradicts",
        }
    }

    /// Parses a predicate name lossily (supports Rust variant names, snake_case, and RU labels).
    pub fn from_str_lossy(s: &str) -> Self {
        let lower = s.trim().to_lowercase();
        match lower.as_str() {
            "isa" | "is_a" | "is a" | "является" | "это" => RelationPredicate::IsA,
            "partof" | "part_of" | "part of" | "часть" | "входит в" => RelationPredicate::PartOf,
            "uses" | "использует" | "применяет" => RelationPredicate::Uses,
            "causes" | "вызывает" | "приводит к" => RelationPredicate::Causes,
            "connectsto" | "connects_to" | "connects to" | "связан с" | "подключается к" => {
                RelationPredicate::ConnectsTo
            }
            "runson" | "runs_on" | "runs on" | "работает на" | "выполняется на" => {
                RelationPredicate::RunsOn
            }
            "measuredas" | "measured_as" | "measured as" | "измерено как" | "имеет значение" => {
                RelationPredicate::MeasuredAs
            }
            "contradicts" | "противоречит" => RelationPredicate::Contradicts,
            _ => RelationPredicate::RelatedTo,
        }
    }

    /// Clean Russian verb phrase for natural-language explanations and proofs.
    pub fn display_ru(&self) -> &'static str {
        match self {
            RelationPredicate::IsA => "является",
            RelationPredicate::PartOf => "является частью",
            RelationPredicate::Uses => "использует",
            RelationPredicate::Causes => "вызывает",
            RelationPredicate::ConnectsTo => "связан с",
            RelationPredicate::RunsOn => "работает на",
            RelationPredicate::MeasuredAs => "измерено как",
            RelationPredicate::RelatedTo => "относится к",
            RelationPredicate::Contradicts => "противоречит",
        }
    }
}

/// A concept vertex stored in the MUQA cognitive graph.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConceptNode {
    pub id: i64,
    pub canonical: String,
    pub display_name: String,
    pub category: String,
    pub summary: String,
    pub truth: TruthValue,
    pub status: TruthStatus,
    pub observation_count: u32,
    pub salience: f64,
    pub explored_web: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// A directed weighted relation edge with NARS truth and provenance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelationEdge {
    pub id: i64,
    pub subject_id: i64,
    pub subject_name: String,
    pub predicate: RelationPredicate,
    pub object_id: i64,
    pub object_name: String,
    pub truth: TruthValue,
    pub status: TruthStatus,
    pub evidence_count: u32,
    pub hebbian_weight: f64,
    pub sources: Vec<String>,
    pub conflict_note: Option<String>,
    pub updated_at: String,
}

/// Input fact assertion submitted by sensors, web explorer, dream cycle, or user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactAssertion {
    pub subject: String,
    pub subject_category: String,
    pub predicate: RelationPredicate,
    pub object: String,
    pub object_category: String,
    pub truth: TruthValue,
    pub source_kind: SourceKind,
    pub source_uri: String,
    pub excerpt: String,
}

/// A prioritized epistemic curiosity target chosen by Active Inference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CuriosityTarget {
    pub concept_id: i64,
    pub canonical: String,
    pub display_name: String,
    pub category: String,
    pub priority_score: f64,
    pub reason: String,
    pub is_conflict: bool,
}

/// A live introspective thought event logged by the cognitive engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThoughtEvent {
    pub id: i64,
    pub phase: String,
    pub kind: String,
    pub message: String,
    pub concept: Option<String>,
    pub timestamp: String,
}

/// Summary report emitted after a Dream Cycle consolidation pass.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DreamReport {
    pub id: i64,
    pub timestamp: String,
    pub pruned_noise: u32,
    pub strengthened_links: u32,
    pub deduced_relations: u32,
    pub abstractions_created: u32,
    pub open_conflicts: u32,
    pub summary: String,
}

/// One grounded evidential step inside a reasoning proof chain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProofStep {
    pub statement: String,
    pub truth: TruthValue,
    pub status: TruthStatus,
    pub sources: Vec<String>,
}

/// Structured non-LLM answer or claim verification report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnswerReport {
    pub question: String,
    pub answer: String,
    pub confidence: f64,
    pub status: TruthStatus,
    pub proof_chain: Vec<ProofStep>,
    pub hdc_associations: Vec<(String, f64)>,
    pub unresolved_conflicts: Vec<String>,
}

/// High-level epistemic and structural counters of the MUQA mind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MindStats {
    pub concept_count: u32,
    pub relation_count: u32,
    pub verified_facts: u32,
    pub hypotheses: u32,
    pub contested_conflicts: u32,
    pub dream_cycles: u32,
    pub evidence_count: u32,
    pub avg_confidence: f64,
}

/// Full serialized snapshot served to the live dashboard UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MindSnapshot {
    pub stats: MindStats,
    pub nodes: Vec<ConceptNode>,
    pub edges: Vec<RelationEdge>,
    pub curiosity_queue: Vec<CuriosityTarget>,
    pub recent_thoughts: Vec<ThoughtEvent>,
    pub dream_reports: Vec<DreamReport>,
}

/// An emergent cross-domain analogy or keystone-bridge insight discovered during Dream Cycle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InsightItem {
    pub id: i64,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub confidence: f64,
    pub concept_a: String,
    pub concept_b: String,
    pub timestamp: String,
}

/// Record of an autonomous live verification experiment (network/math/local probe).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperimentRecord {
    pub id: i64,
    pub kind: String,
    pub target: String,
    pub verdict: String,
    pub verified: bool,
    pub detail: String,
    pub timestamp: String,
}

/// Plain-Russian digest of all knowledge accumulated inside a semantic domain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DomainDigest {
    pub category: String,
    pub label_ru: String,
    pub concept_count: u32,
    pub verified_count: u32,
    pub top_concepts: Vec<String>,
    pub key_facts: Vec<String>,
    pub plain_summary: String,
}

/// Full plain-Russian human-readable digest of the entire KORTA-MUQA mind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeDigest {
    pub headline: String,
    pub total_concepts: u32,
    pub total_relations: u32,
    pub total_verified: u32,
    pub total_inferred: u32,
    pub total_insights: u32,
    pub total_experiments: u32,
    pub active_mission: Option<String>,
    pub domains: Vec<DomainDigest>,
    pub own_conclusions: Vec<String>,
    pub insights: Vec<InsightItem>,
    pub recent_experiments: Vec<ExperimentRecord>,
    pub open_disputes: Vec<String>,
    pub trusted_sources: Vec<(String, f64, u32)>,
}

/// Clean plain-Russian domain title for a concept category.
pub fn domain_label_ru(category: &str) -> &'static str {
    match category.trim().to_lowercase().as_str() {
        "hardware" => "Устройство компьютеров и железо",
        "network" => "Сети и интернет",
        "protocol" => "Протоколы и связь",
        "os" => "Операционные системы",
        "software" => "Программы и архитектура",
        "science" => "Физика и естественные науки",
        "math" | "algorithm" => "Математика и алгоритмы",
        "ai" => "Искусственный интеллект",
        "security" => "Кибербезопасность и шифрование",
        "host" | "system" => "Локальная система",
        "user_curiosity" => "Пользовательские темы",
        "concept" | "general" | "unknown" | "" => "Общие знания и термины",
        _ => "Прочие знания",
    }
}

/// Exact Slavic/Russian grammatical pluralization helper.
///
/// Examples:
/// - `plural_ru(1, "понятие", "понятия", "понятий")` => `"понятие"`
/// - `plural_ru(2, "понятие", "понятия", "понятий")` => `"понятия"`
/// - `plural_ru(5, "понятие", "понятия", "понятий")` => `"понятий"`
/// - `plural_ru(11, "понятие", "понятия", "понятий")` => `"понятий"`
/// - `plural_ru(21, "понятие", "понятия", "понятий")` => `"понятие"`
pub fn plural_ru<'a>(n: u32, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    let mod100 = n % 100;
    let mod10 = n % 10;
    if (11..=14).contains(&mod100) {
        many
    } else {
        match mod10 {
            1 => one,
            2..=4 => few,
            _ => many,
        }
    }
}

/// Normalizes a raw concept name into a stable Unicode-aware lowercase canonical key.
///
/// Strips Unicode combining diacritical/stress marks (`U+0300..=U+036F`, such as
/// Russian acute stress `U+0301`), trims outer whitespace and sentence/quote
/// punctuation, and preserves meaningful technical symbols inside identifiers
/// (e.g. `C++`, `TCP/IP`, `x86_64`, `HTTP/3`).
pub fn normalize_concept_key(raw: &str) -> String {
    let stripped_marks: String = raw
        .chars()
        .filter(|c| !('\u{0300}'..='\u{036F}').contains(c))
        .collect();

    let is_outer_punct = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '.' | ','
                    | ';'
                    | ':'
                    | '!'
                    | '?'
                    | '"'
                    | '\''
                    | '«'
                    | '»'
                    | '“'
                    | '”'
                    | '„'
                    | '—'
                    | '–'
                    | '-'
                    | '*'
                    | '`'
                    | '~'
            )
    };

    let mut trimmed = stripped_marks.trim_matches(is_outer_punct);

    // Strip symmetric outer wrapper brackets/parentheses like "(TCP)" or "[Rust]"
    loop {
        let is_wrapped = trimmed.len() >= 2
            && ((trimmed.starts_with('(') && trimmed.ends_with(')'))
                || (trimmed.starts_with('[') && trimmed.ends_with(']'))
                || (trimmed.starts_with('{') && trimmed.ends_with('}')));
        if is_wrapped {
            trimmed = trimmed[1..trimmed.len() - 1].trim_matches(is_outer_punct);
        } else {
            break;
        }
    }

    let lowered = trimmed.to_lowercase();
    let mut result = String::with_capacity(lowered.len());
    let mut prev_space = false;

    for ch in lowered.chars() {
        if ch.is_whitespace() {
            if !prev_space && !result.is_empty() {
                result.push(' ');
                prev_space = true;
            }
        } else {
            result.push(ch);
            prev_space = false;
        }
    }

    if result.ends_with(' ') {
        result.pop();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_concept_key_handles_unicode_and_technical_terms() {
        assert_eq!(normalize_concept_key("  TCP/IP! "), "tcp/ip");
        assert_eq!(normalize_concept_key("  C++ "), "c++");
        assert_eq!(
            normalize_concept_key("«Квантовая   механика»?!"),
            "квантовая механика"
        );
        assert_eq!(
            normalize_concept_key("(AMD Ryzen 5 5600H)"),
            "amd ryzen 5 5600h"
        );
        assert_eq!(
            normalize_concept_key("Нейро\u{0301}нная сеть"),
            "нейронная сеть"
        );
        assert_eq!(
            normalize_concept_key("Нейро\u{0301}нная сеть"),
            normalize_concept_key("Нейронная сеть")
        );
        assert_eq!(normalize_concept_key("   ---...  "), "");
    }

    #[test]
    fn plural_ru_handles_slavic_number_rules() {
        assert_eq!(plural_ru(1, "понятие", "понятия", "понятий"), "понятие");
        assert_eq!(plural_ru(2, "понятие", "понятия", "понятий"), "понятия");
        assert_eq!(plural_ru(4, "понятие", "понятия", "понятий"), "понятия");
        assert_eq!(plural_ru(5, "понятие", "понятия", "понятий"), "понятий");
        assert_eq!(plural_ru(11, "понятие", "понятия", "понятий"), "понятий");
        assert_eq!(plural_ru(12, "понятие", "понятия", "понятий"), "понятий");
        assert_eq!(plural_ru(21, "понятие", "понятия", "понятий"), "понятие");
        assert_eq!(plural_ru(181, "понятие", "понятия", "понятий"), "понятие");
        assert_eq!(plural_ru(2, "факт", "факта", "фактов"), "факта");
        assert_eq!(plural_ru(5, "факт", "факта", "фактов"), "фактов");
        assert_eq!(
            plural_ru(3, "разную область знаний", "разные области знаний", "разных областей знаний"),
            "разные области знаний"
        );
    }

    #[test]
    fn predicate_roundtrip_and_ru_labels() {
        let all = [
            RelationPredicate::IsA,
            RelationPredicate::PartOf,
            RelationPredicate::Uses,
            RelationPredicate::Causes,
            RelationPredicate::ConnectsTo,
            RelationPredicate::RunsOn,
            RelationPredicate::MeasuredAs,
            RelationPredicate::RelatedTo,
            RelationPredicate::Contradicts,
        ];
        for p in all {
            assert_eq!(RelationPredicate::from_str_lossy(p.as_str()), p);
            assert!(!p.display_ru().is_empty());
        }
    }

    #[test]
    fn source_kind_wikidata_and_openalex_roundtrip() {
        for (kind, expected_ru) in [
            (SourceKind::Wikidata, "Викиданные (Wikidata)"),
            (SourceKind::OpenAlex, "OpenAlex (наука)"),
        ] {
            assert_eq!(SourceKind::from_str_lossy(kind.as_str()), kind);
            assert_eq!(kind.display_ru(), expected_ru);
            assert_eq!(kind.phase_label(), "web_explore");
        }
        assert_eq!(SourceKind::from_str_lossy("wikidata"), SourceKind::Wikidata);
        assert_eq!(SourceKind::from_str_lossy("openalex"), SourceKind::OpenAlex);
    }

    #[test]
    fn source_kind_live_experiment_and_github_repo_roundtrip() {
        assert_eq!(SourceKind::LiveExperiment.as_str(), "LiveExperiment");
        assert_eq!(SourceKind::LiveExperiment.display_ru(), "Живой эксперимент");
        assert_eq!(SourceKind::LiveExperiment.phase_label(), "experiment");
        assert_eq!(
            SourceKind::from_str_lossy("LiveExperiment"),
            SourceKind::LiveExperiment
        );
        assert_eq!(
            SourceKind::from_str_lossy("experiment"),
            SourceKind::LiveExperiment
        );

        assert_eq!(SourceKind::GitHubRepo.as_str(), "GitHubRepo");
        assert_eq!(SourceKind::GitHubRepo.display_ru(), "GitHub (код)");
        assert_eq!(SourceKind::GitHubRepo.phase_label(), "web_explore");
        assert_eq!(
            SourceKind::from_str_lossy("GitHubRepo"),
            SourceKind::GitHubRepo
        );
        assert_eq!(
            SourceKind::from_str_lossy("github"),
            SourceKind::GitHubRepo
        );
    }
}
