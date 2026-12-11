# KORTA-MUQA — Shared Rust Architecture & API Contract

## Project Identity
- **Name:** `MUQA` (Full title: `KORTA-MUQA` — Ingush «кортамукъа», Free Mind)
- **Paradigm:** Non-LLM Autonomous Cognitive Engine in Pure Rust (0% GPU, <40 MB RAM)
- **Pillars:**
  1. **HDC (4096-bit Hyperdimensional Computing)** — `[u64; 64]` binary hypervectors, XOR bind, majority bundle, cyclic permute, POPCNT Hamming similarity, associative recall & analogies on CPU.
  2. **NARS (Non-Axiomatic Reasoning System Truth Mode)** — `TruthValue { frequency: f64, confidence: f64 }`, evidence revision, syllogistic deduction/induction/abduction, contradiction/conflict detection (`ContestedConflict`).
  3. **Causal Hypergraph + SQLite WAL** — persistent concepts, weighted causal/taxonomic relations, evidence ledger, live thought stream, dream consolidation reports.
  4. **Active Inference Curiosity + Dream Cycle** — epistemic uncertainty ranking (Phase 1: read-only local PC introspection -> Phase 2: polite open-web multi-source exploration -> periodic Dream Cycle consolidation).

## Strict File Ownership (4 Parallel Subagents)
1. **Subagent 1 (`crates/muqa-core/src/`)** owns:
   - `lib.rs`, `hdc.rs`, `nars.rs`, `types.rs`, `graph.rs`, `curiosity.rs`, `dream.rs`, `reasoner.rs`
2. **Subagent 2 (`crates/muqa-sensors/src/`)** owns:
   - `lib.rs`, `host_sensor.rs`, `web_explorer.rs`, `extractor.rs`
3. **Subagent 3 (`apps/muqa-server/src/`)** owns:
   - `main.rs`, `engine_loop.rs`, `ui.html` (embedded via `include_str!("ui.html")`)
4. **Subagent 4 (QA Auditor)** owns:
   - `crates/muqa-core/tests/` (only if adding external integration tests) OR runs full audit, `cargo build -j 4`, `cargo test -j 4`, `cargo clippy -j 4`, live E2E HTTP/API/UI verification, and files concrete bug reports.

## Exact Public API Contract of `muqa_core`

### `muqa_core::nars`
- `#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)] pub struct TruthValue { pub frequency: f64, pub confidence: f64 }`
  - `pub fn new(frequency: f64, confidence: f64) -> Self` (clamps `f` to `0.0..=1.0`, `c` to `0.0..=0.99`)
  - `pub fn expectation(&self) -> f64` (`c * (f - 0.5) + 0.5`)
  - `pub fn revision(self, other: Self) -> Self` (NARS evidence pooling via `w = c / (1 - c)`)
  - `pub fn deduction(ab: Self, bc: Self) -> Self`
  - `pub fn induction(mp: Self, ms: Self) -> Self`
  - `pub fn abduction(pm: Self, sm: Self) -> Self`
  - `pub fn conflict_score(self, other: Self) -> f64` (`|f1 - f2| * min(c1, c2)`)
- `#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] pub enum TruthStatus { VerifiedFact, StrongBelief, Hypothesis, ContestedConflict, Refuted }`
  - `pub fn classify(truth: TruthValue, evidence_count: u32, has_conflict: bool) -> TruthStatus`

### `muqa_core::hdc`
- `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub struct HyperVector { pub words: [u64; 64] }` (4096 bits)
  - `pub fn from_seed(label: &str) -> Self` (deterministic SplitMix64/FNV-1a seeded 4096-bit vector)
  - `pub fn bind(&self, other: &Self) -> Self` (XOR)
  - `pub fn permute(&self, shift: usize) -> Self` (cyclic bit shift across 4096 bits)
  - `pub fn bundle(vectors: &[Self]) -> Self` (bitwise majority vote with deterministic tie-breaking)
  - `pub fn similarity(&self, other: &Self) -> f64` (`1.0 - hamming_distance / 4096.0`, range `0.0..=1.0`; random orthogonal ≈ 0.50)
  - `pub fn to_bytes(&self) -> Vec<u8>` (512 bytes)
  - `pub fn from_bytes(bytes: &[u8]) -> Option<Self>`

### `muqa_core::types`
- `pub enum SourceKind { DirectHostSensor, WikipediaRu, WikipediaEn, RfcStandard, ArxivPaper, TechnicalDoc, InferenceNars, DreamAbstraction, UserClaim }`
- `pub enum RelationPredicate { IsA, PartOf, Uses, Causes, ConnectsTo, RunsOn, MeasuredAs, RelatedTo, Contradicts }` (with `as_str(&self) -> &'static str`, `from_str_lossy(&str) -> Self`, `display_ru(&self) -> &'static str`)
- `pub struct ConceptNode { pub id: i64, pub canonical: String, pub display_name: String, pub category: String, pub summary: String, pub truth: TruthValue, pub status: TruthStatus, pub observation_count: u32, pub salience: f64, pub explored_web: bool, pub created_at: String, pub updated_at: String }`
- `pub struct RelationEdge { pub id: i64, pub subject_id: i64, pub subject_name: String, pub predicate: RelationPredicate, pub object_id: i64, pub object_name: String, pub truth: TruthValue, pub status: TruthStatus, pub evidence_count: u32, pub hebbian_weight: f64, pub sources: Vec<String>, pub conflict_note: Option<String>, pub updated_at: String }`
- `pub struct FactAssertion { pub subject: String, pub subject_category: String, pub predicate: RelationPredicate, pub object: String, pub object_category: String, pub truth: TruthValue, pub source_kind: SourceKind, pub source_uri: String, pub excerpt: String }`
- `pub struct CuriosityTarget { pub concept_id: i64, pub canonical: String, pub display_name: String, pub category: String, pub priority_score: f64, pub reason: String, pub is_conflict: bool }`
- `pub struct ThoughtEvent { pub id: i64, pub phase: String, pub kind: String, pub message: String, pub concept: Option<String>, pub timestamp: String }`
- `pub struct DreamReport { pub id: i64, pub timestamp: String, pub pruned_noise: u32, pub strengthened_links: u32, pub deduced_relations: u32, pub abstractions_created: u32, pub open_conflicts: u32, pub summary: String }`
- `pub struct ProofStep { pub statement: String, pub truth: TruthValue, pub status: TruthStatus, pub sources: Vec<String> }`
- `pub struct AnswerReport { pub question: String, pub answer: String, pub confidence: f64, pub status: TruthStatus, pub proof_chain: Vec<ProofStep>, pub hdc_associations: Vec<(String, f64)>, pub unresolved_conflicts: Vec<String> }`
- `pub struct MindStats { pub concept_count: u32, pub relation_count: u32, pub verified_facts: u32, pub hypotheses: u32, pub contested_conflicts: u32, pub dream_cycles: u32, pub evidence_count: u32, pub avg_confidence: f64 }`
- `pub struct MindSnapshot { pub stats: MindStats, pub nodes: Vec<ConceptNode>, pub edges: Vec<RelationEdge>, pub curiosity_queue: Vec<CuriosityTarget>, pub recent_thoughts: Vec<ThoughtEvent>, pub dream_reports: Vec<DreamReport> }`

### `muqa_core::MuqaMind` (re-exported at crate root `muqa_core::MuqaMind`)
- `pub fn open_default() -> Result<Self, String>` (`%LOCALAPPDATA%\Muqa\muqa_mind.db`)
- `pub fn open_at(path: &std::path::Path) -> Result<Self, String>`
- `pub fn open_in_memory() -> Result<Self, String>`
- `pub fn reset_to_zero(&mut self) -> Result<(), String>` (wipes all tables back to 0 concepts, 0 relations, logs clean genesis thought)
- `pub fn upsert_concept(&mut self, name: &str, category: &str, summary: Option<&str>, truth_hint: Option<TruthValue>) -> Result<i64, String>`
- `pub fn mark_web_explored(&mut self, canonical_or_name: &str, summary: Option<&str>) -> Result<(), String>`
- `pub fn assert_fact(&mut self, fact: FactAssertion) -> Result<RelationEdge, String>` (updates HDC composite hypervectors, runs NARS revision, detects conflicts if `conflict_score >= 0.30` and logs a `conflict` thought!)
- `pub fn log_thought(&mut self, phase: &str, kind: &str, message: &str, concept: Option<&str>) -> Result<(), String>`
- `pub fn next_curiosity_targets(&self, limit: usize) -> Vec<CuriosityTarget>`
- `pub fn run_dream_cycle(&mut self) -> Result<DreamReport, String>`
- `pub fn answer_question(&self, question: &str) -> AnswerReport`
- `pub fn verify_claim(&mut self, claim: &str) -> AnswerReport` (parses or checks claim against graph + NARS truth)
- `pub fn hdc_nearest(&self, query: &str, limit: usize) -> Vec<(String, f64)>`
- `pub fn snapshot(&self, max_nodes: usize, max_edges: usize, max_thoughts: usize) -> MindSnapshot`
- `pub fn stats(&self) -> MindStats`
- `pub fn normalize_concept_key(raw: &str) -> String` (Unicode-aware lowercase canonical key, exported at `muqa_core::normalize_concept_key`)

## Exact Public API Contract of `muqa_sensors`
- `pub struct HostScanReport { pub facts_ingested: u32, pub concepts_discovered: u32, pub summary: String }`
- `pub struct WebExploreReport { pub topic: String, pub sources_checked: u32, pub facts_ingested: u32, pub new_concepts_queued: u32, pub conflict_detected: bool, pub summary: String }`
- `pub fn scan_local_host(mind: &mut muqa_core::MuqaMind) -> Result<HostScanReport, String>` (100% read-only PC introspection -> ingests direct measurements + initial curiosity concepts)
- `pub fn explore_topic_on_web(mind: &mut muqa_core::MuqaMind, topic: &str, category_hint: &str) -> Result<WebExploreReport, String>` (polite multi-source open-web exploration: RU Wiki + EN Wiki + RFC/arXiv/DDG cross-check -> extracts structured facts -> runs NARS Truth Mode!)
- `pub fn verify_claim_on_web(mind: &mut muqa_core::MuqaMind, claim: &str) -> Result<muqa_core::AnswerReport, String>` (checks user claim against local graph + independent web sources!)

## Hardware & Build Rules
- Always run `cargo build -j 4` and `cargo test -j 4` (never saturate all 12 threads on user's laptop).
- Zero GPU usage (`0 MiB` VRAM).
- Zero Python, zero LLM API calls required — 100% autonomous pure Rust!
- Strictly read-only on host PC; strictly polite open-web public knowledge APIs only (never intrusive, never self-replicating).
