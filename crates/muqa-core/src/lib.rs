//! `muqa-core` — Pure-Rust non-LLM autonomous cognitive engine core for KORTA-MUQA.
//!
//! Combines:
//! - 4096-bit Hyperdimensional Computing (`hdc`)
//! - Pei Wang NARS Truth Mode (`nars`)
//! - Persistent SQLite WAL Causal Hypergraph (`graph`)
//! - Active Inference Curiosity Scheduler (`curiosity`)
//! - Offline Dream Cycle Consolidation & Insight Discovery (`dream`)
//! - Grounded Causal & Associative Reasoner (`reasoner`)
//! - Plain-Russian Knowledge Digest (`digest`)
//! - Persistent Truth-Checked Agent Memory API (`agent_memory`)

pub mod agent_memory;
pub mod curiosity;
pub mod digest;
pub mod dream;
pub mod graph;
pub mod hdc;
pub mod nars;
pub mod reasoner;
pub mod types;

pub use agent_memory::{RecallHit, RecallResult, RememberInput, RememberResult};
pub use graph::MuqaMind;
pub use hdc::{composite_concept_vector, encode_relation, HyperVector};
pub use nars::{TruthStatus, TruthValue, CONFLICT_THRESHOLD};
pub use types::{
    domain_label_ru, normalize_concept_key, plural_ru, AnswerReport, ConceptNode, CuriosityTarget,
    DomainDigest, DreamReport, ExperimentRecord, FactAssertion, InsightItem, KnowledgeDigest,
    MindSnapshot, MindStats, ProofStep, RelationEdge, RelationPredicate, SourceKind, ThoughtEvent,
};
