//! Persistent Causal Hypergraph & SQLite WAL cognitive memory (`MuqaMind`).
//!
//! Stores concepts (with 4096-bit base + composite HDC hypervectors), weighted
//! directed relations with NARS truth values, deduplicated independent evidence
//! records, live introspective thoughts, and Dream Cycle consolidation reports.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use chrono::{SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension};

use crate::hdc::{composite_concept_vector, HyperVector};
use crate::nars::{TruthStatus, TruthValue, CONFLICT_THRESHOLD};
use crate::types::{
    normalize_concept_key, ConceptNode, DreamReport, FactAssertion, MindSnapshot, MindStats,
    RelationEdge, RelationPredicate, ThoughtEvent,
};

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS concepts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    canonical TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
    category TEXT NOT NULL DEFAULT 'general',
    summary TEXT NOT NULL DEFAULT '',
    frequency REAL NOT NULL DEFAULT 0.75,
    confidence REAL NOT NULL DEFAULT 0.35,
    status TEXT NOT NULL DEFAULT 'Hypothesis',
    observation_count INTEGER NOT NULL DEFAULT 1,
    salience REAL NOT NULL DEFAULT 0.5,
    explored_web INTEGER NOT NULL DEFAULT 0,
    hdc_base BLOB NOT NULL,
    hdc_composite BLOB NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_concepts_canonical ON concepts(canonical);
CREATE INDEX IF NOT EXISTS idx_concepts_category ON concepts(category);
CREATE INDEX IF NOT EXISTS idx_concepts_explored ON concepts(explored_web);
CREATE INDEX IF NOT EXISTS idx_concepts_rank ON concepts(salience DESC, confidence DESC);

CREATE TABLE IF NOT EXISTS relations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    subject_id INTEGER NOT NULL REFERENCES concepts(id) ON DELETE CASCADE,
    predicate TEXT NOT NULL,
    object_id INTEGER NOT NULL REFERENCES concepts(id) ON DELETE CASCADE,
    frequency REAL NOT NULL,
    confidence REAL NOT NULL,
    status TEXT NOT NULL,
    evidence_count INTEGER NOT NULL DEFAULT 1,
    hebbian_weight REAL NOT NULL DEFAULT 0.5,
    has_conflict INTEGER NOT NULL DEFAULT 0,
    conflict_note TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE(subject_id, predicate, object_id)
);

CREATE INDEX IF NOT EXISTS idx_relations_subject ON relations(subject_id);
CREATE INDEX IF NOT EXISTS idx_relations_object ON relations(object_id);
CREATE INDEX IF NOT EXISTS idx_relations_status ON relations(status);

CREATE TABLE IF NOT EXISTS evidence_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    relation_id INTEGER NOT NULL REFERENCES relations(id) ON DELETE CASCADE,
    source_kind TEXT NOT NULL,
    source_uri TEXT NOT NULL,
    excerpt TEXT NOT NULL DEFAULT '',
    frequency REAL NOT NULL,
    confidence REAL NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE(relation_id, source_uri)
);

CREATE INDEX IF NOT EXISTS idx_evidence_relation ON evidence_log(relation_id);

CREATE TABLE IF NOT EXISTS thought_stream (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    phase TEXT NOT NULL,
    kind TEXT NOT NULL,
    message TEXT NOT NULL,
    concept TEXT,
    timestamp TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_thoughts_id ON thought_stream(id DESC);

CREATE TABLE IF NOT EXISTS dream_reports (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    timestamp TEXT NOT NULL,
    pruned_noise INTEGER NOT NULL,
    strengthened_links INTEGER NOT NULL,
    deduced_relations INTEGER NOT NULL,
    abstractions_created INTEGER NOT NULL,
    open_conflicts INTEGER NOT NULL,
    summary TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS source_trust (
    domain TEXT PRIMARY KEY,
    verified_hits INTEGER NOT NULL DEFAULT 0,
    conflict_hits INTEGER NOT NULL DEFAULT 0,
    trust_score REAL NOT NULL DEFAULT 0.5,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS insights (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL,
    title TEXT NOT NULL UNIQUE,
    body TEXT NOT NULL,
    confidence REAL NOT NULL,
    concept_a TEXT NOT NULL,
    concept_b TEXT NOT NULL,
    timestamp TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS experiments_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL,
    target TEXT NOT NULL,
    verdict TEXT NOT NULL,
    verified INTEGER NOT NULL,
    detail TEXT NOT NULL,
    timestamp TEXT NOT NULL,
    UNIQUE(kind, target)
);

CREATE TABLE IF NOT EXISTS concept_scopes (
    concept_id INTEGER NOT NULL REFERENCES concepts(id) ON DELETE CASCADE,
    scope TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (concept_id, scope)
);

CREATE INDEX IF NOT EXISTS idx_concept_scopes_scope ON concept_scopes(scope);
"#;

struct ExistingConceptRow {
    id: i64,
    display_name: String,
    category: String,
    summary: String,
    frequency: f64,
    confidence: f64,
    status: String,
    observation_count: u32,
    salience: f64,
}

struct ExistingRelationRow {
    id: i64,
    frequency: f64,
    confidence: f64,
    status: String,
    hebbian_weight: f64,
    has_conflict: bool,
    conflict_note: Option<String>,
}

struct PendingThought {
    kind: &'static str,
    message: String,
    concept: Option<String>,
}

/// Core cognitive state of KORTA-MUQA backed by SQLite WAL.
///
/// `MuqaMind` is `Send` and is designed to be shared behind `Arc<Mutex<MuqaMind>>`.
pub struct MuqaMind {
    pub(crate) conn: Connection,
}

impl MuqaMind {
    /// Opens the default persistent mind database at `%LOCALAPPDATA%\Muqa\muqa_mind.db`.
    pub fn open_default() -> Result<Self, String> {
        let base_dir = dirs::data_local_dir()
            .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("."));
        let db_path = base_dir.join("Muqa").join("muqa_mind.db");
        Self::open_at(&db_path)
    }

    /// Opens or creates a persistent mind database at the given file path.
    pub fn open_at(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    format!(
                        "Failed to create database directory '{}': {e}",
                        parent.display()
                    )
                })?;
            }
        }
        let conn = Connection::open(path)
            .map_err(|e| format!("Failed to open SQLite database '{}': {e}", path.display()))?;
        Self::initialize(conn)
    }

    /// Opens an ephemeral in-memory mind database (ideal for tests and sandboxes).
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory()
            .map_err(|e| format!("Failed to open in-memory SQLite database: {e}"))?;
        Self::initialize(conn)
    }

    fn initialize(conn: Connection) -> Result<Self, String> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )
        .map_err(|e| format!("Failed to configure SQLite PRAGMAs: {e}"))?;

        conn.execute_batch(SCHEMA_SQL)
            .map_err(|e| format!("Failed to initialize MUQA schema: {e}"))?;

        Ok(Self { conn })
    }

    pub(crate) fn now_iso() -> String {
        Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
    }

    /// Wipes all learned knowledge, evidence, thoughts, and dream reports back to zero
    /// (Tabula Rasa) and records a single clean genesis thought.
    pub fn reset_to_zero(&mut self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "BEGIN IMMEDIATE;
                 DELETE FROM evidence_log;
                 DELETE FROM relations;
                 DELETE FROM concepts;
                 DELETE FROM thought_stream;
                 DELETE FROM dream_reports;
                 DELETE FROM source_trust;
                 DELETE FROM insights;
                 DELETE FROM experiments_log;
                 DELETE FROM concept_scopes;
                 COMMIT;",
            )
            .map_err(|e| format!("Failed to reset MUQA mind: {e}"))?;

        // Reset autoincrement counters cleanly if sqlite_sequence exists.
        let _ = self.conn.execute_batch(
            "DELETE FROM sqlite_sequence WHERE name IN ('concepts','relations','evidence_log','thought_stream','dream_reports','insights','experiments_log');",
        );

        self.log_thought(
            "genesis",
            "reset",
            "Сознание KORTA-MUQA сброшено в нулевое состояние (Tabula Rasa). Готово к самостоятельному познанию.",
            None,
        )?;
        Ok(())
    }

    /// Inserts a new concept or updates an existing one by normalized canonical key.
    pub fn upsert_concept(
        &mut self,
        name: &str,
        category: &str,
        summary: Option<&str>,
        truth_hint: Option<TruthValue>,
    ) -> Result<i64, String> {
        let canonical = normalize_concept_key(name);
        if canonical.is_empty() {
            return Err("Concept name cannot be empty after normalization".to_string());
        }

        let display_clean = name.trim();
        let display_name = if display_clean.is_empty() {
            canonical.as_str()
        } else {
            display_clean
        };
        let cat_clean = category.trim();
        let cat = if cat_clean.is_empty() {
            "general"
        } else {
            cat_clean
        };
        let summary_clean = summary.map(str::trim).filter(|s| !s.is_empty());
        let now = Self::now_iso();

        let existing = self
            .conn
            .query_row(
                "SELECT id, display_name, category, summary, frequency, confidence, status, observation_count, salience
                 FROM concepts WHERE canonical = ?1",
                params![canonical],
                |row| {
                    Ok(ExistingConceptRow {
                        id: row.get(0)?,
                        display_name: row.get(1)?,
                        category: row.get(2)?,
                        summary: row.get(3)?,
                        frequency: row.get(4)?,
                        confidence: row.get(5)?,
                        status: row.get(6)?,
                        observation_count: row.get(7)?,
                        salience: row.get(8)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("Failed to query concept '{canonical}': {e}"))?;

        if let Some(ExistingConceptRow {
            id,
            display_name: cur_display,
            category: cur_cat,
            summary: cur_summary,
            frequency: cur_f,
            confidence: cur_c,
            status: cur_status_str,
            observation_count: cur_obs,
            salience: cur_salience,
        }) = existing
        {
            // Prefer display names with intentional capitalization over all-lowercase forms.
            let new_display = if has_uppercase(display_name) && !has_uppercase(&cur_display) {
                display_name
            } else {
                cur_display.as_str()
            };

            let new_cat = if (cur_cat == "general" || cur_cat == "unknown" || cur_cat.is_empty())
                && cat != "general"
            {
                cat
            } else {
                cur_cat.as_str()
            };

            let new_summary = match summary_clean {
                Some(s) if cur_summary.is_empty() || s.len() > cur_summary.len() => s,
                _ => cur_summary.as_str(),
            };

            let (new_f, new_c, new_status) = if let Some(hint) = truth_hint {
                let h = TruthValue::new(hint.frequency, hint.confidence);
                if h.confidence > cur_c {
                    let blended = TruthValue::new(
                        if cur_obs <= 1 {
                            h.frequency
                        } else {
                            0.5 * cur_f + 0.5 * h.frequency
                        },
                        h.confidence,
                    );
                    let has_conflict =
                        TruthStatus::from_str_lossy(&cur_status_str) == TruthStatus::ContestedConflict;
                    let st = TruthStatus::classify(blended, cur_obs.min(2), has_conflict);
                    (blended.frequency, blended.confidence, st.as_str().to_string())
                } else {
                    (cur_f, cur_c, cur_status_str)
                }
            } else {
                (cur_f, cur_c, cur_status_str)
            };

            let new_obs = cur_obs.saturating_add(1);
            let new_salience = (cur_salience + 0.04).clamp(0.1, 1.0);

            self.conn
                .execute(
                    "UPDATE concepts
                     SET display_name = ?1, category = ?2, summary = ?3,
                         frequency = ?4, confidence = ?5, status = ?6,
                         observation_count = ?7, salience = ?8, updated_at = ?9
                     WHERE id = ?10",
                    params![
                        new_display,
                        new_cat,
                        new_summary,
                        new_f,
                        new_c,
                        new_status,
                        new_obs,
                        new_salience,
                        now,
                        id
                    ],
                )
                .map_err(|e| format!("Failed to update concept '{canonical}': {e}"))?;

            return Ok(id);
        }

        let truth = truth_hint
            .map(|t| TruthValue::new(t.frequency, t.confidence))
            .unwrap_or_else(TruthValue::default_hypothesis);
        let status = TruthStatus::classify(truth, 1, false);
        let hv = HyperVector::from_seed(&canonical);
        let hv_bytes = hv.to_bytes();

        self.conn
            .execute(
                "INSERT INTO concepts (
                    canonical, display_name, category, summary,
                    frequency, confidence, status, observation_count,
                    salience, explored_web, hdc_base, hdc_composite,
                    created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, 0.5, 0, ?8, ?9, ?10, ?11)",
                params![
                    canonical,
                    display_name,
                    cat,
                    summary_clean.unwrap_or(""),
                    truth.frequency,
                    truth.confidence,
                    status.as_str(),
                    hv_bytes,
                    hv_bytes,
                    now,
                    now
                ],
            )
            .map_err(|e| format!("Failed to insert concept '{canonical}': {e}"))?;

        Ok(self.conn.last_insert_rowid())
    }

    /// Marks a concept as explored on the open web and optionally enriches its summary.
    pub fn mark_web_explored(
        &mut self,
        canonical_or_name: &str,
        summary: Option<&str>,
    ) -> Result<(), String> {
        let canonical = normalize_concept_key(canonical_or_name);
        if canonical.is_empty() {
            return Err("Concept key cannot be empty".to_string());
        }

        let now = Self::now_iso();
        let summary_clean = summary.map(str::trim).filter(|s| !s.is_empty());

        let exists: Option<(i64, String)> = self
            .conn
            .query_row(
                "SELECT id, summary FROM concepts WHERE canonical = ?1",
                params![canonical],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("Failed to look up concept '{canonical}': {e}"))?;

        if let Some((id, cur_summary)) = exists {
            let next_summary = match summary_clean {
                Some(s) if cur_summary.is_empty() || s.len() >= cur_summary.len() => s,
                _ => cur_summary.as_str(),
            };
            self.conn
                .execute(
                    "UPDATE concepts SET explored_web = 1, summary = ?1, updated_at = ?2 WHERE id = ?3",
                    params![next_summary, now, id],
                )
                .map_err(|e| format!("Failed to mark concept '{canonical}' explored: {e}"))?;
        } else {
            let id = self.upsert_concept(canonical_or_name, "general", summary_clean, None)?;
            self.conn
                .execute(
                    "UPDATE concepts SET explored_web = 1, updated_at = ?1 WHERE id = ?2",
                    params![now, id],
                )
                .map_err(|e| format!("Failed to set explored_web on '{canonical}': {e}"))?;
        }

        Ok(())
    }

    /// Asserts a structured fact `(subject, predicate, object)` with NARS Truth Mode.
    ///
    /// - Deduplicates repeated evidence from the same `(relation, source_uri)` so
    ///   confidence is NEVER artificially inflated by seeing the same source twice.
    /// - Pools independent evidence via Pei Wang NARS `revision`.
    /// - Detects contradictions whenever `conflict_score >= 0.30` and logs a `conflict` thought.
    /// - Updates Hebbian weights and 4096-bit HDC composite hypervectors for both endpoints.
    pub fn assert_fact(&mut self, fact: FactAssertion) -> Result<RelationEdge, String> {
        let subj_key = normalize_concept_key(&fact.subject);
        let obj_key = normalize_concept_key(&fact.object);
        if subj_key.is_empty() || obj_key.is_empty() {
            return Err("Fact subject and object must be non-empty".to_string());
        }
        if subj_key == obj_key {
            return Err(format!(
                "Self-referential relation ignored for concept '{subj_key}'"
            ));
        }

        let incoming_truth = TruthValue::new(fact.truth.frequency, fact.truth.confidence);
        let object_truth_hint = TruthValue::new(
            0.75,
            (incoming_truth.confidence * 0.70).clamp(0.30, 0.80),
        );

        let subject_id = self.upsert_concept(
            &fact.subject,
            &fact.subject_category,
            None,
            Some(incoming_truth),
        )?;
        let object_id = self.upsert_concept(
            &fact.object,
            &fact.object_category,
            None,
            Some(object_truth_hint),
        )?;

        let pred_str = fact.predicate.as_str();
        let source_uri = {
            let trimmed = fact.source_uri.trim();
            if trimmed.is_empty() {
                format!("source://{}", fact.source_kind.as_str().to_lowercase())
            } else {
                trimmed.to_string()
            }
        };
        let excerpt = fact.excerpt.trim().to_string();
        let now = Self::now_iso();
        let phase = fact.source_kind.phase_label();

        let existing_rel = self
            .conn
            .query_row(
                "SELECT id, frequency, confidence, status, hebbian_weight, has_conflict, conflict_note
                 FROM relations
                 WHERE subject_id = ?1 AND predicate = ?2 AND object_id = ?3",
                params![subject_id, pred_str, object_id],
                |row| {
                    let hc: i64 = row.get(5)?;
                    Ok(ExistingRelationRow {
                        id: row.get(0)?,
                        frequency: row.get(1)?,
                        confidence: row.get(2)?,
                        status: row.get(3)?,
                        hebbian_weight: row.get(4)?,
                        has_conflict: hc != 0,
                        conflict_note: row.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("Failed to look up relation: {e}"))?;

        let (relation_id, thought_to_log): (i64, Option<PendingThought>) =
            if let Some(ExistingRelationRow {
                id: rel_id,
                frequency: cur_f,
                confidence: cur_c,
                status: cur_status_str,
                hebbian_weight: cur_hebbian,
                has_conflict: cur_has_conflict,
                conflict_note: cur_conflict_note,
            }) = existing_rel
            {
                // Check for exact (relation_id, source_uri) deduplication first.
                let dup_row: Option<(i64, String)> = self
                    .conn
                    .query_row(
                        "SELECT id, excerpt FROM evidence_log WHERE relation_id = ?1 AND source_uri = ?2",
                        params![rel_id, source_uri],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()
                    .map_err(|e| format!("Failed to check evidence deduplication: {e}"))?;

                if let Some((ev_id, old_excerpt)) = dup_row {
                    if old_excerpt.is_empty() && !excerpt.is_empty() {
                        let _ = self.conn.execute(
                            "UPDATE evidence_log SET excerpt = ?1 WHERE id = ?2",
                            params![excerpt, ev_id],
                        );
                    }
                    let _ = self.conn.execute(
                        "UPDATE relations SET updated_at = ?1 WHERE id = ?2",
                        params![now, rel_id],
                    );
                    return self.load_relation_edge_by_id(rel_id);
                }

                // Gather existing independent evidence BEFORE inserting the new source
                // to check pairwise + pooled contradiction accurately.
                let prior_evidence = self.load_evidence_truths(rel_id)?;
                let existing_truth = TruthValue::new(cur_f, cur_c);

                let mut max_conflict = existing_truth.conflict_score(incoming_truth);
                let mut opposing_desc = format!(
                    "текущая оценка (f={:.2}, c={:.2})",
                    existing_truth.frequency, existing_truth.confidence
                );

                for (ev_uri, ev_truth) in &prior_evidence {
                    let score = ev_truth.conflict_score(incoming_truth);
                    if score >= max_conflict {
                        max_conflict = score;
                        opposing_desc = format!(
                            "{ev_uri} (f={:.2}, c={:.2})",
                            ev_truth.frequency, ev_truth.confidence
                        );
                    }
                }

                let newly_conflicted = max_conflict >= CONFLICT_THRESHOLD;
                let explicit_contradiction = fact.predicate == RelationPredicate::Contradicts
                    && incoming_truth.frequency >= 0.5
                    && incoming_truth.confidence >= 0.4;
                let has_conflict =
                    cur_has_conflict || newly_conflicted || explicit_contradiction;

                self.conn
                    .execute(
                        "INSERT INTO evidence_log (relation_id, source_kind, source_uri, excerpt, frequency, confidence, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![
                            rel_id,
                            fact.source_kind.as_str(),
                            source_uri,
                            excerpt,
                            incoming_truth.frequency,
                            incoming_truth.confidence,
                            now
                        ],
                    )
                    .map_err(|e| format!("Failed to insert evidence record: {e}"))?;

                // Pool all distinct independent evidence via associative NARS revision.
                let all_evidence = self.load_evidence_truths(rel_id)?;
                let mut pooled = all_evidence
                    .first()
                    .map(|(_, t)| *t)
                    .unwrap_or(incoming_truth);
                for (_, t) in all_evidence.iter().skip(1) {
                    pooled = pooled.revision(*t);
                }
                let new_ev_count = all_evidence.len() as u32;

                let new_status = TruthStatus::classify(pooled, new_ev_count, has_conflict);
                let prev_status = TruthStatus::from_str_lossy(&cur_status_str);
                let new_hebbian = if newly_conflicted {
                    (cur_hebbian + 0.05).min(2.0)
                } else {
                    (cur_hebbian + 0.18).min(2.0)
                };

                let new_conflict_note = if newly_conflicted {
                    Some(format!(
                        "Расхождение источников (индекс {:.2}): {} против {} (f={:.2}, c={:.2}).",
                        max_conflict,
                        opposing_desc,
                        source_uri,
                        incoming_truth.frequency,
                        incoming_truth.confidence
                    ))
                } else {
                    cur_conflict_note
                };

                self.conn
                    .execute(
                        "UPDATE relations
                         SET frequency = ?1, confidence = ?2, status = ?3,
                             evidence_count = ?4, hebbian_weight = ?5,
                             has_conflict = ?6, conflict_note = ?7, updated_at = ?8
                         WHERE id = ?9",
                        params![
                            pooled.frequency,
                            pooled.confidence,
                            new_status.as_str(),
                            new_ev_count,
                            new_hebbian,
                            if has_conflict { 1i64 } else { 0i64 },
                            new_conflict_note,
                            now,
                            rel_id
                        ],
                    )
                    .map_err(|e| format!("Failed to update relation after revision: {e}"))?;

                let subj_disp = self.concept_display_name(subject_id).unwrap_or_else(|| fact.subject.clone());
                let obj_disp = self.concept_display_name(object_id).unwrap_or_else(|| fact.object.clone());

                let thought = if newly_conflicted {
                    Some(PendingThought {
                        kind: "conflict",
                        message: format!(
                            "Конфликт источников по связи «{}» {} «{}»: расхождение с {} (индекс {:.2}) — помечено для перепроверки.",
                            subj_disp,
                            fact.predicate.display_ru(),
                            obj_disp,
                            source_uri,
                            max_conflict
                        ),
                        concept: Some(subj_disp),
                    })
                } else if prev_status != TruthStatus::VerifiedFact
                    && new_status == TruthStatus::VerifiedFact
                {
                    Some(PendingThought {
                        kind: "verified",
                        message: format!(
                            "Независимое подтверждение ({} ист.): «{}» {} «{}» → Подтверждённый факт (f={:.2}, c={:.2}).",
                            new_ev_count,
                            subj_disp,
                            fact.predicate.display_ru(),
                            obj_disp,
                            pooled.frequency,
                            pooled.confidence
                        ),
                        concept: Some(subj_disp),
                    })
                } else {
                    Some(PendingThought {
                        kind: "revision",
                        message: format!(
                            "Пересмотр NARS ({} ист.): «{}» {} «{}» → f={:.2}, c={:.2} ({}).",
                            new_ev_count,
                            subj_disp,
                            fact.predicate.display_ru(),
                            obj_disp,
                            pooled.frequency,
                            pooled.confidence,
                            new_status.display_ru()
                        ),
                        concept: Some(subj_disp),
                    })
                };

                (rel_id, thought)
            } else {
                let explicit_contradiction = fact.predicate == RelationPredicate::Contradicts
                    && incoming_truth.frequency >= 0.5
                    && incoming_truth.confidence >= 0.4;
                let has_conflict = explicit_contradiction;
                let status = TruthStatus::classify(incoming_truth, 1, has_conflict);
                let hebbian_weight = (0.42 + 0.38 * incoming_truth.confidence).clamp(0.15, 1.5);

                let subj_disp = self
                    .concept_display_name(subject_id)
                    .unwrap_or_else(|| fact.subject.trim().to_string());
                let obj_disp = self
                    .concept_display_name(object_id)
                    .unwrap_or_else(|| fact.object.trim().to_string());

                let conflict_note = if has_conflict {
                    Some(format!(
                        "Зафиксировано прямое противоречие: «{}» противоречит «{}» (источник: {}).",
                        subj_disp, obj_disp, source_uri
                    ))
                } else {
                    None
                };

                self.conn
                    .execute(
                        "INSERT INTO relations (
                            subject_id, predicate, object_id,
                            frequency, confidence, status, evidence_count,
                            hebbian_weight, has_conflict, conflict_note,
                            created_at, updated_at
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, ?9, ?10, ?11)",
                        params![
                            subject_id,
                            pred_str,
                            object_id,
                            incoming_truth.frequency,
                            incoming_truth.confidence,
                            status.as_str(),
                            hebbian_weight,
                            if has_conflict { 1i64 } else { 0i64 },
                            conflict_note,
                            now,
                            now
                        ],
                    )
                    .map_err(|e| format!("Failed to insert relation: {e}"))?;

                let rel_id = self.conn.last_insert_rowid();

                self.conn
                    .execute(
                        "INSERT INTO evidence_log (relation_id, source_kind, source_uri, excerpt, frequency, confidence, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![
                            rel_id,
                            fact.source_kind.as_str(),
                            source_uri,
                            excerpt,
                            incoming_truth.frequency,
                            incoming_truth.confidence,
                            now
                        ],
                    )
                    .map_err(|e| format!("Failed to insert initial evidence: {e}"))?;

                let thought = if has_conflict {
                    Some(PendingThought {
                        kind: "conflict",
                        message: format!(
                            "Зафиксировано противоречие: «{}» противоречит «{}» (f={:.2}, c={:.2}, {}).",
                            subj_disp,
                            obj_disp,
                            incoming_truth.frequency,
                            incoming_truth.confidence,
                            fact.source_kind.display_ru()
                        ),
                        concept: Some(subj_disp),
                    })
                } else if status == TruthStatus::VerifiedFact {
                    Some(PendingThought {
                        kind: "verified",
                        message: format!(
                            "Подтверждённый факт: «{}» {} «{}» (f={:.2}, c={:.2}, {}).",
                            subj_disp,
                            fact.predicate.display_ru(),
                            obj_disp,
                            incoming_truth.frequency,
                            incoming_truth.confidence,
                            fact.source_kind.display_ru()
                        ),
                        concept: Some(subj_disp),
                    })
                } else {
                    Some(PendingThought {
                        kind: "fact",
                        message: format!(
                            "Усвоена связь: «{}» {} «{}» (f={:.2}, c={:.2}, {}).",
                            subj_disp,
                            fact.predicate.display_ru(),
                            obj_disp,
                            incoming_truth.frequency,
                            incoming_truth.confidence,
                            status.display_ru()
                        ),
                        concept: Some(subj_disp),
                    })
                };

                (rel_id, thought)
            };

        // Recompute concept epistemic status and 4096-bit HDC composite vectors for both endpoints.
        self.refresh_concept_epistemic_state(subject_id)?;
        self.refresh_concept_epistemic_state(object_id)?;
        self.recompute_concept_hdc(subject_id)?;
        self.recompute_concept_hdc(object_id)?;

        if let Some(PendingThought {
            kind,
            message,
            concept,
        }) = thought_to_log
        {
            self.log_thought(phase, kind, &message, concept.as_deref())?;
        }

        self.load_relation_edge_by_id(relation_id)
    }

    /// Logs an introspective thought event into `thought_stream`.
    pub fn log_thought(
        &mut self,
        phase: &str,
        kind: &str,
        message: &str,
        concept: Option<&str>,
    ) -> Result<(), String> {
        let now = Self::now_iso();
        self.conn
            .execute(
                "INSERT INTO thought_stream (phase, kind, message, concept, timestamp)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![phase, kind, message, concept, now],
            )
            .map_err(|e| format!("Failed to log thought: {e}"))?;
        Ok(())
    }

    /// Upserts a live autonomous verification experiment into `experiments_log`
    /// and records a concise Russian thought in phase `"experiment"`.
    pub fn record_experiment(
        &mut self,
        kind: &str,
        target: &str,
        verdict: &str,
        verified: bool,
        detail: &str,
    ) -> Result<(), String> {
        let kind_clean = kind.trim();
        let target_clean = target.trim();
        if kind_clean.is_empty() || target_clean.is_empty() {
            return Err("Experiment kind and target must be non-empty".to_string());
        }
        let verdict_clean = verdict.trim();
        let detail_clean = detail.trim();
        let now = Self::now_iso();

        self.conn
            .execute(
                "INSERT INTO experiments_log (kind, target, verdict, verified, detail, timestamp)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(kind, target) DO UPDATE SET
                    verdict = excluded.verdict,
                    verified = excluded.verified,
                    detail = excluded.detail,
                    timestamp = excluded.timestamp",
                params![
                    kind_clean,
                    target_clean,
                    verdict_clean,
                    if verified { 1i64 } else { 0i64 },
                    detail_clean,
                    now
                ],
            )
            .map_err(|e| format!("Failed to record experiment ({kind_clean}, {target_clean}): {e}"))?;

        let status_word = if verified {
            "подтверждено"
        } else {
            "не подтверждено"
        };
        let detail_suffix = if detail_clean.is_empty() {
            String::new()
        } else {
            format!(" — {detail_clean}")
        };
        let msg = format!(
            "Эксперимент [{kind_clean}] для «{target_clean}»: {verdict_clean} ({status_word}){detail_suffix}."
        );
        self.log_thought("experiment", "experiment", &msg, Some(target_clean))?;
        Ok(())
    }

    /// Searches concepts across the entire SQLite database using Unicode
    /// case-insensitive substring matching over `canonical`, `display_name`,
    /// and `summary`, ordered by `salience DESC, confidence DESC`.
    pub fn search_concepts(&self, query: &str, limit: usize) -> Vec<ConceptNode> {
        if limit == 0 {
            return Vec::new();
        }
        let q_lower = query.trim().to_lowercase();

        let mut stmt = match self.conn.prepare(
            "SELECT id, canonical, display_name, category, summary,
                    frequency, confidence, status, observation_count,
                    salience, explored_web, created_at, updated_at
             FROM concepts
             ORDER BY salience DESC, confidence DESC, id ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let rows = match stmt.query_map([], map_concept_row) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };

        let mut results = Vec::with_capacity(limit.min(64));
        for node in rows.flatten() {
            if q_lower.is_empty()
                || node.canonical.contains(&q_lower)
                || node.display_name.to_lowercase().contains(&q_lower)
                || node.summary.to_lowercase().contains(&q_lower)
            {
                results.push(node);
                if results.len() >= limit {
                    break;
                }
            }
        }
        results
    }

    /// Computes global epistemic and graph statistics.
    pub fn stats(&self) -> MindStats {
        let concept_count: u32 = self
            .conn
            .query_row("SELECT COUNT(*) FROM concepts", [], |r| r.get(0))
            .unwrap_or(0);
        let relation_count: u32 = self
            .conn
            .query_row("SELECT COUNT(*) FROM relations", [], |r| r.get(0))
            .unwrap_or(0);
        let verified_facts: u32 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM relations WHERE status = 'VerifiedFact'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let hypotheses: u32 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM relations WHERE status = 'Hypothesis'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let contested_conflicts: u32 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM relations WHERE has_conflict = 1 OR status = 'ContestedConflict'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let dream_cycles: u32 = self
            .conn
            .query_row("SELECT COUNT(*) FROM dream_reports", [], |r| r.get(0))
            .unwrap_or(0);
        let evidence_count: u32 = self
            .conn
            .query_row("SELECT COUNT(*) FROM evidence_log", [], |r| r.get(0))
            .unwrap_or(0);

        let avg_confidence: f64 = if relation_count > 0 {
            self.conn
                .query_row("SELECT COALESCE(AVG(confidence), 0.0) FROM relations", [], |r| {
                    r.get(0)
                })
                .unwrap_or(0.0)
        } else if concept_count > 0 {
            self.conn
                .query_row("SELECT COALESCE(AVG(confidence), 0.0) FROM concepts", [], |r| {
                    r.get(0)
                })
                .unwrap_or(0.0)
        } else {
            0.0
        };

        MindStats {
            concept_count,
            relation_count,
            verified_facts,
            hypotheses,
            contested_conflicts,
            dream_cycles,
            evidence_count,
            avg_confidence,
        }
    }

    /// Captures a bounded UI-ready snapshot of the entire mind state.
    pub fn snapshot(
        &self,
        max_nodes: usize,
        max_edges: usize,
        max_thoughts: usize,
    ) -> MindSnapshot {
        self.snapshot_with_mission(max_nodes, max_edges, max_thoughts, &[])
    }

    /// Captures a bounded UI-ready snapshot whose `curiosity_queue` reflects active
    /// user mission focus keywords (`mission_keywords`).
    pub fn snapshot_with_mission(
        &self,
        max_nodes: usize,
        max_edges: usize,
        max_thoughts: usize,
        mission_keywords: &[String],
    ) -> MindSnapshot {
        let stats = self.stats();

        let nodes = self.load_top_concepts(max_nodes);
        let node_ids: HashSet<i64> = nodes.iter().map(|n| n.id).collect();
        let edges = self.load_top_edges(max_edges, &node_ids);
        let curiosity_queue =
            self.next_diverse_curiosity_targets_with_mission(12, &HashSet::new(), mission_keywords);
        let recent_thoughts = self.load_recent_thoughts(max_thoughts);
        let dream_reports = self.load_recent_dream_reports(20);

        MindSnapshot {
            stats,
            nodes,
            edges,
            curiosity_queue,
            recent_thoughts,
            dream_reports,
        }
    }

    // -------------------------------------------------------------------------
    // Internal crate-level helpers used by curiosity, dream, and reasoner
    // -------------------------------------------------------------------------

    pub(crate) fn concept_display_name(&self, id: i64) -> Option<String> {
        self.conn
            .query_row(
                "SELECT display_name FROM concepts WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    pub(crate) fn load_evidence_truths(
        &self,
        relation_id: i64,
    ) -> Result<Vec<(String, TruthValue)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT source_uri, frequency, confidence
                 FROM evidence_log
                 WHERE relation_id = ?1
                 ORDER BY id ASC",
            )
            .map_err(|e| format!("Failed to prepare evidence query: {e}"))?;

        let rows = stmt
            .query_map(params![relation_id], |row| {
                let uri: String = row.get(0)?;
                let f: f64 = row.get(1)?;
                let c: f64 = row.get(2)?;
                Ok((uri, TruthValue::new(f, c)))
            })
            .map_err(|e| format!("Failed to read evidence rows: {e}"))?;

        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|e| format!("Failed to decode evidence row: {e}"))?);
        }
        Ok(out)
    }

    pub(crate) fn load_sources_for_relation(&self, relation_id: i64) -> Vec<String> {
        let mut stmt = match self.conn.prepare(
            "SELECT source_kind, source_uri FROM evidence_log WHERE relation_id = ?1 ORDER BY id ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let rows = match stmt.query_map(params![relation_id], |row| {
            let kind: String = row.get(0)?;
            let uri: String = row.get(1)?;
            Ok((kind, uri))
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };

        let mut out = Vec::new();
        for item in rows.flatten() {
            let (kind, uri) = item;
            if uri.starts_with("http://") || uri.starts_with("https://") || uri.contains("://") {
                out.push(uri);
            } else {
                out.push(format!("{kind}:{uri}"));
            }
        }
        out
    }

    pub(crate) fn load_relation_edge_by_id(&self, relation_id: i64) -> Result<RelationEdge, String> {
        let row = self
            .conn
            .query_row(
                "SELECT r.id, r.subject_id, s.display_name, r.predicate,
                        r.object_id, o.display_name, r.frequency, r.confidence,
                        r.status, r.evidence_count, r.hebbian_weight,
                        r.conflict_note, r.updated_at
                 FROM relations r
                 JOIN concepts s ON s.id = r.subject_id
                 JOIN concepts o ON o.id = r.object_id
                 WHERE r.id = ?1",
                params![relation_id],
                |row| {
                    let f: f64 = row.get(6)?;
                    let c: f64 = row.get(7)?;
                    let pred_str: String = row.get(3)?;
                    let status_str: String = row.get(8)?;
                    Ok(RelationEdge {
                        id: row.get(0)?,
                        subject_id: row.get(1)?,
                        subject_name: row.get(2)?,
                        predicate: RelationPredicate::from_str_lossy(&pred_str),
                        object_id: row.get(4)?,
                        object_name: row.get(5)?,
                        truth: TruthValue::new(f, c),
                        status: TruthStatus::from_str_lossy(&status_str),
                        evidence_count: row.get(9)?,
                        hebbian_weight: row.get(10)?,
                        sources: Vec::new(),
                        conflict_note: row.get(11)?,
                        updated_at: row.get(12)?,
                    })
                },
            )
            .map_err(|e| format!("Failed to load relation edge {relation_id}: {e}"))?;

        let mut edge = row;
        edge.sources = self.load_sources_for_relation(relation_id);
        Ok(edge)
    }

    pub(crate) fn load_concept_by_id(&self, id: i64) -> Option<ConceptNode> {
        self.conn
            .query_row(
                "SELECT id, canonical, display_name, category, summary,
                        frequency, confidence, status, observation_count,
                        salience, explored_web, created_at, updated_at
                 FROM concepts WHERE id = ?1",
                params![id],
                map_concept_row,
            )
            .optional()
            .ok()
            .flatten()
    }

    pub(crate) fn load_concept_by_canonical(&self, canonical: &str) -> Option<ConceptNode> {
        self.conn
            .query_row(
                "SELECT id, canonical, display_name, category, summary,
                        frequency, confidence, status, observation_count,
                        salience, explored_web, created_at, updated_at
                 FROM concepts WHERE canonical = ?1",
                params![canonical],
                map_concept_row,
            )
            .optional()
            .ok()
            .flatten()
    }

    pub(crate) fn load_all_concepts_with_hdc(&self) -> Vec<(ConceptNode, HyperVector, HyperVector)> {
        let mut stmt = match self.conn.prepare(
            "SELECT id, canonical, display_name, category, summary,
                    frequency, confidence, status, observation_count,
                    salience, explored_web, created_at, updated_at,
                    hdc_base, hdc_composite
             FROM concepts
             ORDER BY id ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let rows = match stmt.query_map([], |row| {
            let node = map_concept_row(row)?;
            let base_bytes: Vec<u8> = row.get(13)?;
            let comp_bytes: Vec<u8> = row.get(14)?;
            let base = HyperVector::from_bytes(&base_bytes)
                .unwrap_or_else(|| HyperVector::from_seed(&node.canonical));
            let comp = HyperVector::from_bytes(&comp_bytes).unwrap_or(base);
            Ok((node, base, comp))
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };

        rows.flatten().collect()
    }

    pub(crate) fn load_edges_for_concept(&self, concept_id: i64) -> Vec<RelationEdge> {
        let mut stmt = match self.conn.prepare(
            "SELECT r.id, r.subject_id, s.display_name, r.predicate,
                    r.object_id, o.display_name, r.frequency, r.confidence,
                    r.status, r.evidence_count, r.hebbian_weight,
                    r.conflict_note, r.updated_at
             FROM relations r
             JOIN concepts s ON s.id = r.subject_id
             JOIN concepts o ON o.id = r.object_id
             WHERE r.subject_id = ?1 OR r.object_id = ?1
             ORDER BY r.has_conflict DESC, r.confidence DESC, r.evidence_count DESC, r.id ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let rows = match stmt.query_map(params![concept_id], map_edge_row) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };

        let mut edges: Vec<RelationEdge> = rows.flatten().collect();
        for edge in &mut edges {
            edge.sources = self.load_sources_for_relation(edge.id);
        }
        edges
    }

    pub(crate) fn load_host_sensor_edges(&self, limit: usize) -> Vec<RelationEdge> {
        if limit == 0 {
            return Vec::new();
        }
        let mut stmt = match self.conn.prepare(
            "SELECT r.id, r.subject_id, s.display_name, r.predicate,
                    r.object_id, o.display_name, r.frequency, r.confidence,
                    r.status, r.evidence_count, r.hebbian_weight,
                    r.conflict_note, r.updated_at
             FROM relations r
             JOIN concepts s ON s.id = r.subject_id
             JOIN concepts o ON o.id = r.object_id
             WHERE EXISTS (
                 SELECT 1 FROM evidence_log el
                 WHERE el.relation_id = r.id
                   AND (
                       el.source_kind = 'DirectHostSensor'
                       OR el.source_uri LIKE 'host://%'
                       OR el.source_uri LIKE 'local://%'
                   )
             )
             ORDER BY r.has_conflict DESC, r.confidence DESC, r.evidence_count DESC, r.id ASC
             LIMIT ?1",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let rows = match stmt.query_map(params![limit as i64], map_edge_row) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };

        let mut edges: Vec<RelationEdge> = rows.flatten().collect();
        for edge in &mut edges {
            edge.sources = self.load_sources_for_relation(edge.id);
        }
        edges
    }

    pub(crate) fn load_all_edges(&self) -> Vec<RelationEdge> {
        let mut stmt = match self.conn.prepare(
            "SELECT r.id, r.subject_id, s.display_name, r.predicate,
                    r.object_id, o.display_name, r.frequency, r.confidence,
                    r.status, r.evidence_count, r.hebbian_weight,
                    r.conflict_note, r.updated_at
             FROM relations r
             JOIN concepts s ON s.id = r.subject_id
             JOIN concepts o ON o.id = r.object_id
             ORDER BY r.has_conflict DESC, r.confidence DESC, r.id ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let rows = match stmt.query_map([], map_edge_row) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };

        let mut edges: Vec<RelationEdge> = rows.flatten().collect();
        let source_map = self.load_all_sources_grouped();
        for edge in &mut edges {
            if let Some(srcs) = source_map.get(&edge.id) {
                edge.sources = srcs.clone();
            }
        }
        edges
    }

    fn load_all_sources_grouped(&self) -> HashMap<i64, Vec<String>> {
        let mut map: HashMap<i64, Vec<String>> = HashMap::new();
        let mut stmt = match self.conn.prepare(
            "SELECT relation_id, source_kind, source_uri FROM evidence_log ORDER BY id ASC",
        ) {
            Ok(s) => s,
            Err(_) => return map,
        };
        if let Ok(rows) = stmt.query_map([], |row| {
            let rel_id: i64 = row.get(0)?;
            let kind: String = row.get(1)?;
            let uri: String = row.get(2)?;
            Ok((rel_id, kind, uri))
        }) {
            for (rel_id, kind, uri) in rows.flatten() {
                let entry = if uri.contains("://") {
                    uri
                } else {
                    format!("{kind}:{uri}")
                };
                map.entry(rel_id).or_default().push(entry);
            }
        }
        map
    }

    /// Recomputes a concept's 4096-bit composite hypervector from its immutable base
    /// vector and its top relational neighborhood (encoding both structural role-bindings
    /// and direct associative neighbor vectors).
    pub(crate) fn recompute_concept_hdc(&self, concept_id: i64) -> Result<(), String> {
        let base_row: Option<(String, Vec<u8>)> = self
            .conn
            .query_row(
                "SELECT canonical, hdc_base FROM concepts WHERE id = ?1",
                params![concept_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("Failed to read hdc_base for concept {concept_id}: {e}"))?;

        let Some((canonical, base_bytes)) = base_row else {
            return Ok(());
        };
        let base_hv = HyperVector::from_bytes(&base_bytes)
            .unwrap_or_else(|| HyperVector::from_seed(&canonical));

        let mut stmt = self
            .conn
            .prepare(
                "SELECT r.subject_id, r.predicate, r.object_id,
                        s.canonical, s.hdc_base, o.canonical, o.hdc_base
                 FROM relations r
                 JOIN concepts s ON s.id = r.subject_id
                 JOIN concepts o ON o.id = r.object_id
                 WHERE (r.subject_id = ?1 OR r.object_id = ?1)
                   AND r.frequency >= 0.40
                 ORDER BY r.hebbian_weight DESC, r.confidence DESC
                 LIMIT 16",
            )
            .map_err(|e| format!("Failed to query neighborhood for HDC: {e}"))?;

        let mut neighbor_vecs = Vec::new();
        let rows = stmt
            .query_map(params![concept_id], |row| {
                let subj_id: i64 = row.get(0)?;
                let pred_str: String = row.get(1)?;
                let subj_canon: String = row.get(3)?;
                let subj_bytes: Vec<u8> = row.get(4)?;
                let obj_canon: String = row.get(5)?;
                let obj_bytes: Vec<u8> = row.get(6)?;
                Ok((subj_id, pred_str, subj_canon, subj_bytes, obj_canon, obj_bytes))
            })
            .map_err(|e| format!("Failed to iterate HDC neighbors: {e}"))?;

        for row in rows.flatten() {
            let (subj_id, pred_str, subj_canon, subj_bytes, obj_canon, obj_bytes) = row;
            let pred = RelationPredicate::from_str_lossy(&pred_str);
            let pred_hv = HyperVector::from_seed(&format!("pred:{}", pred.as_str()));

            if subj_id == concept_id {
                let obj_hv = HyperVector::from_bytes(&obj_bytes)
                    .unwrap_or_else(|| HyperVector::from_seed(&obj_canon));
                // Structural role binding (draws sibling concepts sharing (pred, obj) together)
                neighbor_vecs.push(pred_hv.permute(1).bind(&obj_hv));
                // Direct associative anchor (draws connected concepts closer)
                neighbor_vecs.push(obj_hv);
            } else {
                let subj_hv = HyperVector::from_bytes(&subj_bytes)
                    .unwrap_or_else(|| HyperVector::from_seed(&subj_canon));
                neighbor_vecs.push(pred_hv.permute(2).bind(&subj_hv));
                neighbor_vecs.push(subj_hv);
            }
        }

        let composite = composite_concept_vector(&base_hv, &neighbor_vecs);
        self.conn
            .execute(
                "UPDATE concepts SET hdc_composite = ?1 WHERE id = ?2",
                params![composite.to_bytes(), concept_id],
            )
            .map_err(|e| format!("Failed to persist hdc_composite for concept {concept_id}: {e}"))?;
        Ok(())
    }

    /// Updates a concept's epistemic status, truth summary, and salience from its incident relations.
    pub(crate) fn refresh_concept_epistemic_state(&self, concept_id: i64) -> Result<(), String> {
        let Some(concept) = self.load_concept_by_id(concept_id) else {
            return Ok(());
        };

        let mut stmt = self
            .conn
            .prepare(
                "SELECT predicate, frequency, confidence, evidence_count, has_conflict
                 FROM relations
                 WHERE subject_id = ?1 OR object_id = ?1",
            )
            .map_err(|e| format!("Failed to query incident relations: {e}"))?;

        let rows = stmt
            .query_map(params![concept_id], |row| {
                let pred: String = row.get(0)?;
                let f: f64 = row.get(1)?;
                let c: f64 = row.get(2)?;
                let ev: u32 = row.get(3)?;
                let hc: i64 = row.get(4)?;
                Ok((pred, f, c, ev, hc != 0))
            })
            .map_err(|e| format!("Failed to iterate incident relations: {e}"))?;

        let mut degree = 0u32;
        let mut any_conflict = false;
        let mut best_conf = concept.truth.confidence;
        let mut best_freq = concept.truth.frequency;
        let mut best_ev_count = 1u32;

        for (pred, f, c, ev, hc) in rows.flatten() {
            degree += 1;
            if hc {
                any_conflict = true;
            }
            if pred != RelationPredicate::Contradicts.as_str() {
                // Track strongest supporting/defining relation without letting a single
                // low-frequency negative edge corrupt an unrelated target concept.
                if (c > best_conf && f >= 0.45) || (c >= best_conf - 0.05 && ev > best_ev_count && f >= 0.55) {
                    best_conf = c;
                    best_freq = f;
                    best_ev_count = ev.max(best_ev_count);
                } else if ev > best_ev_count && c >= 0.72 && f >= 0.65 {
                    best_conf = best_conf.max(c);
                    best_freq = best_freq.max(f);
                    best_ev_count = ev;
                }
            }
        }

        let updated_truth = TruthValue::new(best_freq, best_conf);
        let updated_status = TruthStatus::classify(updated_truth, best_ev_count, any_conflict);
        let structural_salience = (0.45 + 0.14 * (degree as f64).ln_1p()).clamp(0.30, 1.0);
        let next_salience = concept.salience.max(structural_salience).clamp(0.10, 1.0);
        let now = Self::now_iso();

        self.conn
            .execute(
                "UPDATE concepts
                 SET frequency = ?1, confidence = ?2, status = ?3, salience = ?4, updated_at = ?5
                 WHERE id = ?6",
                params![
                    updated_truth.frequency,
                    updated_truth.confidence,
                    updated_status.as_str(),
                    next_salience,
                    now,
                    concept_id
                ],
            )
            .map_err(|e| format!("Failed to update concept epistemic state: {e}"))?;

        Ok(())
    }

    fn load_top_concepts(&self, limit: usize) -> Vec<ConceptNode> {
        if limit == 0 {
            return Vec::new();
        }
        let mut stmt = match self.conn.prepare(
            "SELECT id, canonical, display_name, category, summary,
                    frequency, confidence, status, observation_count,
                    salience, explored_web, created_at, updated_at
             FROM concepts
             ORDER BY (CASE WHEN status = 'ContestedConflict' THEN 1 ELSE 0 END) DESC,
                      salience DESC,
                      observation_count DESC,
                      id ASC
             LIMIT ?1",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let rows = match stmt.query_map(params![limit as i64], map_concept_row) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };
        rows.flatten().collect()
    }

    fn load_top_edges(&self, limit: usize, visible_nodes: &HashSet<i64>) -> Vec<RelationEdge> {
        if limit == 0 || visible_nodes.is_empty() {
            return Vec::new();
        }
        let mut stmt = match self.conn.prepare(
            "SELECT r.id, r.subject_id, s.display_name, r.predicate,
                    r.object_id, o.display_name, r.frequency, r.confidence,
                    r.status, r.evidence_count, r.hebbian_weight,
                    r.conflict_note, r.updated_at
             FROM relations r
             JOIN concepts s ON s.id = r.subject_id
             JOIN concepts o ON o.id = r.object_id
             ORDER BY r.has_conflict DESC, r.hebbian_weight DESC, r.confidence DESC, r.id DESC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let rows = match stmt.query_map([], map_edge_row) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };

        let source_map = self.load_all_sources_grouped();
        let mut out = Vec::new();
        for mut edge in rows.flatten() {
            if visible_nodes.contains(&edge.subject_id) && visible_nodes.contains(&edge.object_id) {
                if let Some(srcs) = source_map.get(&edge.id) {
                    edge.sources = srcs.clone();
                }
                out.push(edge);
                if out.len() >= limit {
                    break;
                }
            }
        }
        out
    }

    fn load_recent_thoughts(&self, limit: usize) -> Vec<ThoughtEvent> {
        if limit == 0 {
            return Vec::new();
        }
        let mut stmt = match self.conn.prepare(
            "SELECT id, phase, kind, message, concept, timestamp
             FROM thought_stream
             ORDER BY id DESC
             LIMIT ?1",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let rows = match stmt.query_map(params![limit as i64], |row| {
            Ok(ThoughtEvent {
                id: row.get(0)?,
                phase: row.get(1)?,
                kind: row.get(2)?,
                message: row.get(3)?,
                concept: row.get(4)?,
                timestamp: row.get(5)?,
            })
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };

        rows.flatten().collect()
    }

    fn load_recent_dream_reports(&self, limit: usize) -> Vec<DreamReport> {
        if limit == 0 {
            return Vec::new();
        }
        let mut stmt = match self.conn.prepare(
            "SELECT id, timestamp, pruned_noise, strengthened_links, deduced_relations,
                    abstractions_created, open_conflicts, summary
             FROM dream_reports
             ORDER BY id DESC
             LIMIT ?1",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let rows = match stmt.query_map(params![limit as i64], |row| {
            Ok(DreamReport {
                id: row.get(0)?,
                timestamp: row.get(1)?,
                pruned_noise: row.get(2)?,
                strengthened_links: row.get(3)?,
                deduced_relations: row.get(4)?,
                abstractions_created: row.get(5)?,
                open_conflicts: row.get(6)?,
                summary: row.get(7)?,
            })
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };

        rows.flatten().collect()
    }
}

fn has_uppercase(s: &str) -> bool {
    s.chars().any(|c| c.is_uppercase())
}

fn map_concept_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConceptNode> {
    let f: f64 = row.get(5)?;
    let c: f64 = row.get(6)?;
    let status_str: String = row.get(7)?;
    let explored_i: i64 = row.get(10)?;
    Ok(ConceptNode {
        id: row.get(0)?,
        canonical: row.get(1)?,
        display_name: row.get(2)?,
        category: row.get(3)?,
        summary: row.get(4)?,
        truth: TruthValue::new(f, c),
        status: TruthStatus::from_str_lossy(&status_str),
        observation_count: row.get(8)?,
        salience: row.get(9)?,
        explored_web: explored_i != 0,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

pub(crate) fn map_edge_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RelationEdge> {
    let f: f64 = row.get(6)?;
    let c: f64 = row.get(7)?;
    let pred_str: String = row.get(3)?;
    let status_str: String = row.get(8)?;
    Ok(RelationEdge {
        id: row.get(0)?,
        subject_id: row.get(1)?,
        subject_name: row.get(2)?,
        predicate: RelationPredicate::from_str_lossy(&pred_str),
        object_id: row.get(4)?,
        object_name: row.get(5)?,
        truth: TruthValue::new(f, c),
        status: TruthStatus::from_str_lossy(&status_str),
        evidence_count: row.get(9)?,
        hebbian_weight: row.get(10)?,
        sources: Vec::new(),
        conflict_note: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::SourceKind;

    fn assert_send<T: Send>() {}

    #[test]
    fn muqa_mind_is_send() {
        assert_send::<MuqaMind>();
    }

    #[test]
    fn deduplicates_identical_source_and_revises_independent_sources() {
        let mut mind = MuqaMind::open_in_memory().unwrap();

        let fact1 = FactAssertion {
            subject: "Rust".into(),
            subject_category: "software".into(),
            predicate: RelationPredicate::IsA,
            object: "Язык программирования".into(),
            object_category: "concept".into(),
            truth: TruthValue::new(0.92, 0.62),
            source_kind: SourceKind::WikipediaRu,
            source_uri: "https://ru.wikipedia.org/wiki/Rust".into(),
            excerpt: "Rust — мультипарадигмальный компилируемый язык программирования.".into(),
        };

        let edge1 = mind.assert_fact(fact1.clone()).unwrap();
        assert_eq!(edge1.evidence_count, 1);
        assert_eq!(edge1.status, TruthStatus::StrongBelief);

        // Repeating the exact same source_uri MUST NOT inflate confidence or evidence_count!
        let edge_dup = mind.assert_fact(fact1).unwrap();
        assert_eq!(edge_dup.evidence_count, 1);
        assert!((edge_dup.truth.confidence - edge1.truth.confidence).abs() < 1e-12);

        // Second independent source triggers NARS revision -> VerifiedFact!
        let fact2 = FactAssertion {
            subject: "Rust".into(),
            subject_category: "software".into(),
            predicate: RelationPredicate::IsA,
            object: "Язык программирования".into(),
            object_category: "concept".into(),
            truth: TruthValue::new(0.95, 0.65),
            source_kind: SourceKind::WikipediaEn,
            source_uri: "https://en.wikipedia.org/wiki/Rust_(programming_language)".into(),
            excerpt: "Rust is a general-purpose programming language.".into(),
        };

        let edge2 = mind.assert_fact(fact2).unwrap();
        assert_eq!(edge2.evidence_count, 2);
        assert!(edge2.truth.confidence > 0.75);
        assert_eq!(edge2.status, TruthStatus::VerifiedFact);
        assert_eq!(edge2.sources.len(), 2);
        assert!(edge2.hebbian_weight > edge1.hebbian_weight);
    }

    #[test]
    fn detects_conflict_and_logs_conflict_thought() {
        let mut mind = MuqaMind::open_in_memory().unwrap();

        mind.assert_fact(FactAssertion {
            subject: "HTTP/3".into(),
            subject_category: "protocol".into(),
            predicate: RelationPredicate::Uses,
            object: "TCP".into(),
            object_category: "protocol".into(),
            truth: TruthValue::new(0.90, 0.60),
            source_kind: SourceKind::UserClaim,
            source_uri: "user://claim/1".into(),
            excerpt: "Claim: HTTP/3 uses TCP.".into(),
        })
        .unwrap();

        let edge = mind
            .assert_fact(FactAssertion {
                subject: "HTTP/3".into(),
                subject_category: "protocol".into(),
                predicate: RelationPredicate::Uses,
                object: "TCP".into(),
                object_category: "protocol".into(),
                truth: TruthValue::new(0.05, 0.85),
                source_kind: SourceKind::RfcStandard,
                source_uri: "https://datatracker.ietf.org/doc/html/rfc9114".into(),
                excerpt: "RFC 9114: HTTP/3 runs over QUIC (UDP), not TCP.".into(),
            })
            .unwrap();

        assert_eq!(edge.status, TruthStatus::ContestedConflict);
        assert!(edge.conflict_note.is_some());

        let snap = mind.snapshot(50, 50, 20);
        assert_eq!(snap.stats.contested_conflicts, 1);
        assert!(snap.recent_thoughts.iter().any(|t| t.kind == "conflict"));
    }

    #[test]
    fn reset_to_zero_wipes_everything_cleanly() {
        let mut mind = MuqaMind::open_in_memory().unwrap();
        mind.assert_fact(FactAssertion {
            subject: "AMD Ryzen".into(),
            subject_category: "hardware".into(),
            predicate: RelationPredicate::IsA,
            object: "CPU".into(),
            object_category: "hardware".into(),
            truth: TruthValue::new(0.98, 0.90),
            source_kind: SourceKind::DirectHostSensor,
            source_uri: "host://cpu".into(),
            excerpt: "Detected CPU".into(),
        })
        .unwrap();

        assert!(mind.stats().concept_count >= 2);
        mind.reset_to_zero().unwrap();

        let stats = mind.stats();
        assert_eq!(stats.concept_count, 0);
        assert_eq!(stats.relation_count, 0);
        assert_eq!(stats.evidence_count, 0);
        assert_eq!(stats.dream_cycles, 0);

        let snap = mind.snapshot(50, 50, 10);
        assert_eq!(snap.recent_thoughts.len(), 1);
        assert_eq!(snap.recent_thoughts[0].kind, "reset");
    }

    #[test]
    fn open_at_persists_across_reopen() {
        let dir = std::env::temp_dir().join(format!(
            "muqa_core_test_{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let db_path = dir.join("mind.db");

        {
            let mut mind = MuqaMind::open_at(&db_path).unwrap();
            mind.upsert_concept("QUIC", "protocol", Some("Транспортный протокол поверх UDP"), None)
                .unwrap();
            mind.mark_web_explored("QUIC", None).unwrap();
        }

        {
            let mind = MuqaMind::open_at(&db_path).unwrap();
            let node = mind.load_concept_by_canonical("quic").unwrap();
            assert_eq!(node.display_name, "QUIC");
            assert!(node.explored_web);
            assert!(node.summary.contains("UDP"));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snapshot_keeps_edges_consistent_with_visible_nodes_and_handles_contradicts() {
        let mut mind = MuqaMind::open_in_memory().unwrap();
        let edge = mind
            .assert_fact(FactAssertion {
                subject: "Гипотеза А".into(),
                subject_category: "science".into(),
                predicate: RelationPredicate::Contradicts,
                object: "Гипотеза Б".into(),
                object_category: "science".into(),
                truth: TruthValue::new(0.85, 0.70),
                source_kind: SourceKind::ArxivPaper,
                source_uri: "https://arxiv.org/abs/2401.00001".into(),
                excerpt: "A contradicts B".into(),
            })
            .unwrap();
        assert_eq!(edge.status, TruthStatus::ContestedConflict);

        // If max_nodes == 1, no dangling edge should be returned
        let small = mind.snapshot(1, 10, 10);
        assert_eq!(small.nodes.len(), 1);
        assert!(small.edges.is_empty());

        let full = mind.snapshot(10, 10, 10);
        assert_eq!(full.nodes.len(), 2);
        assert_eq!(full.edges.len(), 1);
        assert_eq!(full.stats.contested_conflicts, 1);
    }

    #[test]
    fn search_concepts_matches_unicode_canonical_display_and_summary_ordered_by_salience() {
        let mut mind = MuqaMind::open_in_memory().unwrap();

        let id_low = mind
            .upsert_concept(
                "Квантовый бит",
                "science",
                Some("Базовая единица квантовой информации"),
                Some(TruthValue::new(0.80, 0.50)),
            )
            .unwrap();
        let id_high = mind
            .upsert_concept(
                "Кубит",
                "science",
                Some("Квантовый аналог классического бита"),
                Some(TruthValue::new(0.95, 0.90)),
            )
            .unwrap();
        let _other = mind
            .upsert_concept(
                "TCP",
                "protocol",
                Some("Протокол управления передачей данных"),
                Some(TruthValue::new(0.95, 0.90)),
            )
            .unwrap();

        // Give "Кубит" higher salience than "Квантовый бит"
        mind.conn
            .execute("UPDATE concepts SET salience = 0.95 WHERE id = ?1", params![id_high])
            .unwrap();
        mind.conn
            .execute("UPDATE concepts SET salience = 0.40 WHERE id = ?1", params![id_low])
            .unwrap();

        // Cyrillic case-insensitive search hits both via display_name and summary
        let hits = mind.search_concepts("КВАНТОВ", 10);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].display_name, "Кубит");
        assert_eq!(hits[1].display_name, "Квантовый бит");

        // Respects limit
        let limited = mind.search_concepts("квантов", 1);
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].display_name, "Кубит");

        // Summary match
        let proto = mind.search_concepts("передачей", 5);
        assert_eq!(proto.len(), 1);
        assert_eq!(proto[0].canonical, "tcp");
    }

    #[test]
    fn record_experiment_upserts_logs_thought_and_clears_on_reset() {
        let mut mind = MuqaMind::open_in_memory().unwrap();
        mind.record_experiment(
            "dns_probe",
            "example.com",
            "A-запись разрешена",
            true,
            "93.184.216.34 за 12 мс",
        )
        .unwrap();

        // Upsert on same (kind, target) replaces rather than duplicating
        mind.record_experiment(
            "dns_probe",
            "example.com",
            "A-запись повторно подтверждена",
            true,
            "93.184.216.34 за 9 мс",
        )
        .unwrap();

        let count: i64 = mind
            .conn
            .query_row("SELECT COUNT(*) FROM experiments_log", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);

        let snap = mind.snapshot(10, 10, 10);
        assert!(snap
            .recent_thoughts
            .iter()
            .any(|t| t.phase == "experiment" && t.message.contains("example.com")));

        mind.reset_to_zero().unwrap();
        let after_reset: i64 = mind
            .conn
            .query_row("SELECT COUNT(*) FROM experiments_log", [], |r| r.get(0))
            .unwrap();
        assert_eq!(after_reset, 0);
    }

    #[test]
    fn snapshot_with_mission_reorders_curiosity_queue_for_active_focus() {
        let mut mind = MuqaMind::open_in_memory().unwrap();
        mind.upsert_concept("Linux Kernel", "os", None, Some(TruthValue::new(0.8, 0.20)))
            .unwrap();
        mind.upsert_concept("Нейро\u{0301}нная сеть", "ai", None, Some(TruthValue::new(0.8, 0.50)))
            .unwrap();

        let mission = vec!["нейросети".to_string()];
        let snap = mind.snapshot_with_mission(20, 20, 10, &mission);
        assert!(!snap.curiosity_queue.is_empty());
        assert_eq!(snap.curiosity_queue[0].canonical, "нейронная сеть");
        assert!(snap.curiosity_queue[0].reason.starts_with("Фокус миссии:"));
    }
}
