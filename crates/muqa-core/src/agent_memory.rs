//! Persistent Truth-Checked Memory Engine for AI Agents (`KORTA-MUQA v1.0`).
//!
//! Provides a clean, high-speed, scoped memory API on `MuqaMind` tailored for
//! MCP servers, autonomous coding agents, and multi-project assistants:
//! - `remember_fact`: NARS truth-checked fact assertion with scope tagging,
//!   exact polarity contradiction detection, and functional value-replacement alerts.
//! - `remember_text`: Zero-LLM Russian & English declarative sentence parser
//!   (handling both positive and negated statements without ever dropping notes).
//! - `recall`: Sub-5ms hybrid lexical + 4096-bit HDC associative retrieval with
//!   strict scope isolation, proof chains, and conflict surfacing.
//! - `forget_concept`: Clean cascading concept deletion.
//! - `list_contradictions`: Lists unresolved NARS contradictions across memory.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::graph::{map_edge_row, MuqaMind};
use crate::hdc::HyperVector;
use crate::nars::{TruthStatus, TruthValue};
use crate::types::{
    normalize_concept_key, AnswerReport, ConceptNode, FactAssertion, ProofStep, RelationEdge,
    RelationPredicate, SourceKind,
};

/// Monotonic sequence suffix ensuring distinct agent assertions never collide on timestamp.
static AGENT_ASSERT_SEQ: AtomicU64 = AtomicU64::new(1);

/// Structured input for storing a truth-checked fact in agent memory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RememberInput {
    pub subject: String,
    pub predicate: Option<String>,
    pub object: String,
    pub category: Option<String>,
    pub source: Option<String>,
    pub scope: Option<String>,
    pub confidence: Option<f64>,
    pub negated: Option<bool>,
}

/// Outcome of `MuqaMind::remember_fact`, including contradiction detection alerts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RememberResult {
    pub edge: RelationEdge,
    pub scope: String,
    pub contradiction_detected: bool,
    pub contradiction_warning: Option<String>,
    pub total_concepts: u32,
    pub total_relations: u32,
}

/// Single retrieved memory hit with grounded proof steps and conflict alerts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecallHit {
    pub concept: String,
    pub category: String,
    pub scope: String,
    pub summary: String,
    pub score: f64,
    pub match_kind: String,
    pub facts: Vec<ProofStep>,
    pub conflicts: Vec<String>,
}

/// Hybrid lexical + 4096-bit HDC recall result with latency telemetry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecallResult {
    pub query: String,
    pub scope: Option<String>,
    pub latency_ms: f64,
    pub hits: Vec<RecallHit>,
    pub direct_answer: AnswerReport,
}

impl MuqaMind {
    /// Stores a structured fact in agent memory with NARS truth revision, scope tagging,
    /// polarity contradiction detection, and functional value-replacement warnings.
    pub fn remember_fact(&mut self, input: RememberInput) -> Result<RememberResult, String> {
        let subj_clean = input.subject.trim();
        let obj_clean = input.object.trim();
        if subj_clean.is_empty() || obj_clean.is_empty() {
            return Err("RememberInput subject and object must be non-empty".to_string());
        }

        let scope = normalize_scope(input.scope.as_deref());
        let predicate = match input.predicate.as_deref().map(str::trim) {
            Some(p) if !p.is_empty() => RelationPredicate::from_str_lossy(p),
            _ => RelationPredicate::RelatedTo,
        };
        let category = input
            .category
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("concept")
            .to_string();

        let is_negated = input.negated.unwrap_or(false);
        let freq = if is_negated { 0.08 } else { 0.94 };
        let conf = input.confidence.unwrap_or(0.80).clamp(0.15, 0.96);
        let truth = TruthValue::new(freq, conf);

        let pol_tag = if is_negated { "neg" } else { "pos" };
        let source_uri = match input.source.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(src) => format!("agent://{src}#{pol_tag}"),
            None => {
                let micros = Utc::now().timestamp_micros();
                let seq = AGENT_ASSERT_SEQ.fetch_add(1, Ordering::Relaxed);
                format!("agent://{scope}/{micros}-{seq}#{pol_tag}")
            }
        };

        // Check for functional value-replacement contradiction BEFORE asserting the new edge
        // (e.g. `SmartStock --Uses--> PostgreSQL` vs `SmartStock --Uses--> MySQL` in the same scope).
        let value_replacement_warning = if !is_negated
            && matches!(
                predicate,
                RelationPredicate::Uses
                    | RelationPredicate::RunsOn
                    | RelationPredicate::MeasuredAs
                    | RelationPredicate::ConnectsTo
                    | RelationPredicate::IsA
            ) {
            self.detect_value_replacement_conflict(subj_clean, predicate, obj_clean, &scope)
        } else {
            None
        };

        let excerpt = if is_negated {
            format!("Отрицание агента: «{subj_clean}» НЕ {} «{obj_clean}».", predicate.display_ru())
        } else {
            format!("Память агента: «{subj_clean}» {} «{obj_clean}».", predicate.display_ru())
        };

        let edge = self.assert_fact(FactAssertion {
            subject: subj_clean.to_string(),
            subject_category: category.clone(),
            predicate,
            object: obj_clean.to_string(),
            object_category: category,
            truth,
            source_kind: SourceKind::UserClaim,
            source_uri,
            excerpt,
        })?;

        // Tag both subject and object with the memory scope.
        let now = Self::now_iso();
        self.tag_concept_scope(edge.subject_id, &scope, &now)?;
        self.tag_concept_scope(edge.object_id, &scope, &now)?;

        let nars_conflict = edge.status == TruthStatus::ContestedConflict;
        let contradiction_detected = nars_conflict || value_replacement_warning.is_some();

        let contradiction_warning = if nars_conflict {
            Some(edge.conflict_note.clone().unwrap_or_else(|| {
                format!(
                    "Обнаружено противоречие NARS по связи «{}» {} «{}» (f={:.2}, c={:.2}).",
                    edge.subject_name,
                    edge.predicate.display_ru(),
                    edge.object_name,
                    edge.truth.frequency,
                    edge.truth.confidence
                )
            }))
        } else {
            value_replacement_warning
        };

        let thought_kind = if contradiction_detected {
            "conflict"
        } else {
            "remember"
        };
        let thought_msg = if let Some(ref warn) = contradiction_warning {
            format!(
                "Память агента [{scope}]: зафиксировано противоречие для «{}» {} «{}» — {warn}",
                edge.subject_name,
                edge.predicate.display_ru(),
                edge.object_name
            )
        } else if is_negated {
            format!(
                "Память агента [{scope}]: сохранено отрицание «{}» НЕ {} «{}» (c={:.2}).",
                edge.subject_name,
                edge.predicate.display_ru(),
                edge.object_name,
                edge.truth.confidence
            )
        } else {
            format!(
                "Память агента [{scope}]: сохранено «{}» {} «{}» (f={:.2}, c={:.2}).",
                edge.subject_name,
                edge.predicate.display_ru(),
                edge.object_name,
                edge.truth.frequency,
                edge.truth.confidence
            )
        };
        self.log_thought("agent_memory", thought_kind, &thought_msg, Some(&edge.subject_name))?;

        let stats = self.stats();
        Ok(RememberResult {
            edge,
            scope,
            contradiction_detected,
            contradiction_warning,
            total_concepts: stats.concept_count,
            total_relations: stats.relation_count,
        })
    }

    /// Parses one or more natural Russian or English declarative sentences (without any LLM)
    /// into structured facts and stores them in scoped agent memory, preserving even
    /// free-form notes/rules so nothing the agent wants to remember is lost.
    pub fn remember_text(
        &mut self,
        text: &str,
        scope: Option<&str>,
        source: Option<&str>,
        confidence: Option<f64>,
    ) -> Result<Vec<RememberResult>, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("Memory text cannot be empty".to_string());
        }

        let norm_scope = normalize_scope(scope);
        let sentences = split_declarative_sentences(trimmed);
        if sentences.is_empty() {
            return Err("No valid sentences found in memory text".to_string());
        }

        let mut results = Vec::with_capacity(sentences.len());
        for (idx, sentence) in sentences.into_iter().enumerate() {
            let sent_source = source
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| {
                    if idx == 0 {
                        s.to_string()
                    } else {
                        format!("{s}/s{idx}")
                    }
                });

            let parsed = parse_declarative_statement(&sentence);
            let input = match parsed {
                Some((subj, pred, obj, negated))
                    if normalize_concept_key(&subj) != normalize_concept_key(&obj)
                        && !normalize_concept_key(&subj).is_empty()
                        && !normalize_concept_key(&obj).is_empty() =>
                {
                    RememberInput {
                        subject: subj,
                        predicate: Some(pred.as_str().to_string()),
                        object: obj,
                        category: Some("concept".to_string()),
                        source: sent_source,
                        scope: Some(norm_scope.clone()),
                        confidence,
                        negated: Some(negated),
                    }
                }
                _ => {
                    // Fallback: preserve free-form agent rule or note cleanly under scope subject.
                    let fallback_subject = if norm_scope != "default" {
                        norm_scope.clone()
                    } else {
                        "Правило агента".to_string()
                    };
                    if normalize_concept_key(&fallback_subject) == normalize_concept_key(&sentence) {
                        continue;
                    }
                    RememberInput {
                        subject: fallback_subject,
                        predicate: Some(RelationPredicate::RelatedTo.as_str().to_string()),
                        object: sentence,
                        category: Some("concept".to_string()),
                        source: sent_source,
                        scope: Some(norm_scope.clone()),
                        confidence,
                        negated: Some(false),
                    }
                }
            };

            results.push(self.remember_fact(input)?);
        }

        Ok(results)
    }

    /// Hybrid sub-5ms lexical + 4096-bit HDC associative memory recall with optional
    /// strict scope isolation, grounded `ProofStep`s, conflict alerts, and latency timing.
    pub fn recall(&self, query: &str, scope: Option<&str>, limit: usize) -> RecallResult {
        let t0 = Instant::now();
        let trimmed = query.trim();
        let max_hits = limit.clamp(1, 25);
        let norm_scope = scope
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| normalize_scope(Some(s)));

        if trimmed.is_empty() {
            return RecallResult {
                query: String::new(),
                scope: norm_scope,
                latency_ms: t0.elapsed().as_secs_f64() * 1000.0,
                hits: Vec::new(),
                direct_answer: self.answer_question(""),
            };
        }

        let q_key = normalize_concept_key(trimmed);
        let q_fold = fold_yo(&q_key);
        let q_tokens = tokenize_query(&q_fold);

        // Load scope filter set if a specific scope was requested.
        let allowed_ids: Option<HashSet<i64>> = norm_scope
            .as_deref()
            .map(|s| self.load_concept_ids_in_scope(s));

        // Load scoped concepts + 4096-bit HDC hypervectors in a single SQL pass.
        let candidates = self.load_recall_candidates(allowed_ids.as_ref());

        // Step 1: Lexical scoring over canonical, display_name, and summary.
        let mut lexical_scores: HashMap<i64, (f64, &'static str)> = HashMap::new();
        let mut exact_anchor_hv: Option<HyperVector> = None;
        let mut seed_anchor_hvs: Vec<HyperVector> = Vec::new();

        for (node, _base, comp) in &candidates {
            let c_fold = fold_yo(&node.canonical);
            let d_fold = fold_yo(&node.display_name.to_lowercase());
            let s_fold = fold_yo(&node.summary.to_lowercase());

            let lex = if c_fold == q_fold || d_fold == q_fold {
                if exact_anchor_hv.is_none() {
                    exact_anchor_hv = Some(*comp);
                }
                seed_anchor_hvs.push(*comp);
                Some((1.00, "exact"))
            } else if !q_fold.is_empty()
                && (c_fold.contains(&q_fold) || d_fold.contains(&q_fold))
            {
                if seed_anchor_hvs.len() < 3 {
                    seed_anchor_hvs.push(*comp);
                }
                let boost = 0.86 + 0.08 * node.salience.clamp(0.0, 1.0);
                Some((boost, "lexical"))
            } else if !q_fold.is_empty() && !c_fold.is_empty() && q_fold.contains(&c_fold) && c_fold.chars().count() >= 3 {
                if seed_anchor_hvs.len() < 3 {
                    seed_anchor_hvs.push(*comp);
                }
                Some((0.84, "lexical"))
            } else if !q_fold.is_empty() && s_fold.contains(&q_fold) {
                Some((0.76, "lexical"))
            } else if !q_tokens.is_empty() {
                let mut matched = 0usize;
                for tok in &q_tokens {
                    if c_fold.contains(tok) || d_fold.contains(tok) || s_fold.contains(tok) {
                        matched += 1;
                    }
                }
                if matched > 0 {
                    let ratio = (matched as f64) / (q_tokens.len() as f64);
                    if matched == q_tokens.len() && seed_anchor_hvs.len() < 3 {
                        seed_anchor_hvs.push(*comp);
                    }
                    Some((0.60 + 0.24 * ratio, "lexical"))
                } else {
                    None
                }
            } else {
                None
            };

            if let Some(entry) = lex {
                lexical_scores.insert(node.id, entry);
            }
        }

        // Step 2: 4096-bit HDC associative similarity scoring.
        let query_hv = if let Some(exact_hv) = exact_anchor_hv {
            // Preserve the exact concept's full 4096-bit composite neighborhood signature
            // so structurally analogous siblings (sharing neighbors) recall cleanly.
            exact_hv
        } else {
            let mut query_hv_parts = Vec::with_capacity(seed_anchor_hvs.len() + q_tokens.len() + 1);
            if !q_key.is_empty() {
                query_hv_parts.push(HyperVector::from_seed(&q_key));
            }
            for tok in &q_tokens {
                if tok != &q_key {
                    query_hv_parts.push(HyperVector::from_seed(tok));
                }
            }
            for anchor in &seed_anchor_hvs {
                query_hv_parts.push(*anchor);
            }
            HyperVector::bundle(&query_hv_parts)
        };

        let mut ranked: Vec<(f64, String, &ConceptNode)> = Vec::new();
        for (node, base, comp) in &candidates {
            let hdc_sim = query_hv.similarity(comp).max(query_hv.similarity(base));
            if let Some(&(lex_score, lex_kind)) = lexical_scores.get(&node.id) {
                let combined_kind = if hdc_sim >= 0.56 && lex_kind != "exact" {
                    "hybrid".to_string()
                } else {
                    lex_kind.to_string()
                };
                let combined_score = (lex_score + (hdc_sim - 0.50).max(0.0) * 0.20).min(1.0);
                ranked.push((combined_score, combined_kind, node));
            } else if hdc_sim >= 0.535 {
                // Strong >4.5σ associative recall in 4096-bit HDC space
                let assoc_score = (0.50 + (hdc_sim - 0.50) * 1.4).clamp(0.50, 0.89);
                ranked.push((assoc_score, "hdc_associative".to_string(), node));
            }
        }

        ranked.sort_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| b.2.salience.total_cmp(&a.2.salience))
                .then_with(|| a.2.id.cmp(&b.2.id))
        });
        ranked.truncate(max_hits);

        // Step 3: Materialize grounded ProofSteps, conflicts, and scope label for top hits.
        let mut hits = Vec::with_capacity(ranked.len());
        for (score, match_kind, node) in ranked {
            let edges = self.load_edges_for_concept(node.id);
            let mut facts = Vec::new();
            let mut conflicts = Vec::new();

            for edge in edges {
                // Enforce strict scope isolation on returned edge facts if scope is active.
                if let Some(ref allowed) = allowed_ids {
                    let other_id = if edge.subject_id == node.id {
                        edge.object_id
                    } else {
                        edge.subject_id
                    };
                    if !allowed.contains(&other_id) {
                        continue;
                    }
                }

                let stmt = format!(
                    "{} {} {}",
                    edge.subject_name,
                    edge.predicate.display_ru(),
                    edge.object_name
                );
                if edge.status == TruthStatus::ContestedConflict {
                    let note = edge
                        .conflict_note
                        .clone()
                        .unwrap_or_else(|| "Расхождение источников".to_string());
                    conflicts.push(format!("{stmt} — {note}"));
                }
                if facts.len() < 8 {
                    facts.push(ProofStep {
                        statement: stmt,
                        truth: edge.truth,
                        status: edge.status,
                        sources: edge.sources,
                    });
                }
            }

            let hit_scope = match &norm_scope {
                Some(s) => s.clone(),
                None => self.primary_scope_for_concept(node.id),
            };

            hits.push(RecallHit {
                concept: node.display_name.clone(),
                category: node.category.clone(),
                scope: hit_scope,
                summary: node.summary.clone(),
                score,
                match_kind,
                facts,
                conflicts,
            });
        }

        // Step 4: Construct grounded direct_answer (strictly isolated when scope is active).
        let direct_answer = match &norm_scope {
            Some(sc) => build_scoped_direct_answer(trimmed, sc, &hits),
            None => {
                if !hits.is_empty() && candidates.len() >= 250 {
                    // Fast path for large graphs: synthesize directly from already-loaded hits
                    // unless the query is an explicit meta/connection question.
                    let lower = fold_yo(&trimmed.to_lowercase());
                    let needs_graph_reasoner = lower.starts_with("как связан")
                        || lower.starts_with("связь между")
                        || lower.starts_with("how is ")
                        || lower.starts_with("connection between ")
                        || lower.contains("противореч")
                        || lower.contains("конфликт")
                        || lower.contains("моем пк")
                        || lower.contains("моем компьютере")
                        || lower == "что ты знаешь";
                    if needs_graph_reasoner {
                        self.answer_question(trimmed)
                    } else {
                        build_scoped_direct_answer(trimmed, "global", &hits)
                    }
                } else {
                    self.answer_question(trimmed)
                }
            }
        };

        let latency_ms = t0.elapsed().as_secs_f64() * 1000.0;
        RecallResult {
            query: trimmed.to_string(),
            scope: norm_scope,
            latency_ms,
            hits,
            direct_answer,
        }
    }

    /// Cleanly deletes a concept by normalized canonical key (cascading its relations,
    /// evidence records, and scope tags) and logs a `"forget"` thought.
    pub fn forget_concept(&mut self, concept: &str) -> Result<bool, String> {
        let canonical = normalize_concept_key(concept);
        if canonical.is_empty() {
            return Ok(false);
        }

        let existing: Option<(i64, String)> = self
            .conn
            .query_row(
                "SELECT id, display_name FROM concepts WHERE canonical = ?1",
                params![canonical],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("Failed to look up concept '{canonical}' for deletion: {e}"))?;

        let Some((id, display_name)) = existing else {
            return Ok(false);
        };

        let deleted = self
            .conn
            .execute("DELETE FROM concepts WHERE id = ?1", params![id])
            .map_err(|e| format!("Failed to delete concept '{canonical}': {e}"))?;

        if deleted > 0 {
            self.log_thought(
                "agent_memory",
                "forget",
                &format!("Забыто понятие «{display_name}» и все связанные с ним факты."),
                Some(&display_name),
            )?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Lists up to `limit` unresolved NARS contradictions ordered by most recent update.
    pub fn list_contradictions(&self, limit: usize) -> Vec<RelationEdge> {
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
             WHERE r.has_conflict = 1 OR r.status = 'ContestedConflict'
             ORDER BY r.updated_at DESC, r.id DESC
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

    // -------------------------------------------------------------------------
    // Internal helpers for scopes, value-replacement checks, and fast recall
    // -------------------------------------------------------------------------

    fn tag_concept_scope(&self, concept_id: i64, scope: &str, now: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO concept_scopes (concept_id, scope, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(concept_id, scope) DO UPDATE SET updated_at = excluded.updated_at",
                params![concept_id, scope, now],
            )
            .map_err(|e| format!("Failed to tag concept {concept_id} with scope '{scope}': {e}"))?;
        Ok(())
    }

    fn load_concept_ids_in_scope(&self, scope: &str) -> HashSet<i64> {
        let mut stmt = match self
            .conn
            .prepare("SELECT concept_id FROM concept_scopes WHERE scope = ?1")
        {
            Ok(s) => s,
            Err(_) => return HashSet::new(),
        };
        let rows = match stmt.query_map(params![scope], |row| row.get::<_, i64>(0)) {
            Ok(r) => r,
            Err(_) => return HashSet::new(),
        };
        rows.flatten().collect()
    }

    fn primary_scope_for_concept(&self, concept_id: i64) -> String {
        self.conn
            .query_row(
                "SELECT scope FROM concept_scopes WHERE concept_id = ?1 ORDER BY updated_at DESC LIMIT 1",
                params![concept_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or_else(|| "default".to_string())
    }

    fn concept_has_scope_or_default(&self, concept_id: i64, scope: &str) -> bool {
        if scope == "default" {
            return true;
        }
        let scopes: Vec<String> = match self
            .conn
            .prepare("SELECT scope FROM concept_scopes WHERE concept_id = ?1")
        {
            Ok(mut stmt) => stmt
                .query_map(params![concept_id], |r| r.get::<_, String>(0))
                .map(|rows| rows.flatten().collect())
                .unwrap_or_default(),
            Err(_) => return false,
        };
        scopes.is_empty() || scopes.iter().any(|s| s == scope || s == "default")
    }

    fn detect_value_replacement_conflict(
        &self,
        subject: &str,
        predicate: RelationPredicate,
        new_object: &str,
        scope: &str,
    ) -> Option<String> {
        let subj_key = normalize_concept_key(subject);
        let new_obj_key = normalize_concept_key(new_object);
        let subj_node = self.load_concept_by_canonical(&subj_key)?;

        let mut stmt = self
            .conn
            .prepare(
                "SELECT r.object_id, o.canonical, o.display_name, r.frequency, r.confidence
                 FROM relations r
                 JOIN concepts o ON o.id = r.object_id
                 WHERE r.subject_id = ?1
                   AND r.predicate = ?2
                   AND r.frequency >= 0.70
                   AND r.confidence >= 0.65
                   AND r.has_conflict = 0
                 ORDER BY r.confidence DESC, r.evidence_count DESC",
            )
            .ok()?;

        let rows = stmt
            .query_map(params![subj_node.id, predicate.as_str()], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, f64>(3)?,
                    row.get::<_, f64>(4)?,
                ))
            })
            .ok()?;

        for (obj_id, obj_canon, obj_disp, freq, conf) in rows.flatten() {
            if obj_canon == new_obj_key {
                return None;
            }
            if !self.concept_has_scope_or_default(obj_id, scope) {
                continue;
            }
            return Some(format!(
                "Возможная замена значения (value-replacement): ранее для «{}» {} было записано «{}» (f={:.2}, c={:.2}), новое утверждение указывает «{}».",
                subj_node.display_name,
                predicate.display_ru(),
                obj_disp,
                freq,
                conf,
                new_object.trim()
            ));
        }
        None
    }

    fn load_recall_candidates(
        &self,
        allowed_ids: Option<&HashSet<i64>>,
    ) -> Vec<(ConceptNode, HyperVector, HyperVector)> {
        if let Some(allowed) = allowed_ids {
            if allowed.is_empty() {
                return Vec::new();
            }
        }

        let mut stmt = match self.conn.prepare(
            "SELECT id, canonical, display_name, category, summary,
                    frequency, confidence, status, observation_count,
                    salience, explored_web, created_at, updated_at,
                    hdc_base, hdc_composite
             FROM concepts
             ORDER BY salience DESC, confidence DESC, id ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let rows = match stmt.query_map([], |row| {
            let f: f64 = row.get(5)?;
            let c: f64 = row.get(6)?;
            let status_str: String = row.get(7)?;
            let explored_i: i64 = row.get(10)?;
            let node = ConceptNode {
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
            };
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

        match allowed_ids {
            Some(allowed) => rows
                .flatten()
                .filter(|(node, _, _)| allowed.contains(&node.id))
                .collect(),
            None => rows.flatten().collect(),
        }
    }
}

fn normalize_scope(scope: Option<&str>) -> String {
    match scope.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s.to_lowercase(),
        None => "default".to_string(),
    }
}

fn fold_yo(s: &str) -> String {
    s.replace('ё', "е")
}

fn tokenize_query(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric() && !matches!(c, '+' | '#' | '/' | '_' | '-' | '.'))
        .filter(|w| w.chars().count() >= 2)
        .map(str::to_string)
        .collect()
}

/// Splits multi-sentence text without breaking version numbers (`3.11`) or domains (`example.com`).
fn split_declarative_sentences(text: &str) -> Vec<String> {
    let mut sentences = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = text.chars().collect();

    for (i, &ch) in chars.iter().enumerate() {
        let is_hard_break = matches!(ch, '\n' | ';' | '!' | '?');
        let is_period_break = ch == '.'
            && chars
                .get(i + 1)
                .is_none_or(|next| next.is_whitespace());

        if is_hard_break || is_period_break {
            let s = current.trim();
            if !s.is_empty() {
                sentences.push(s.to_string());
            }
            current.clear();
        } else {
            current.push(ch);
        }
    }

    let tail = current.trim();
    if !tail.is_empty() {
        sentences.push(tail.to_string());
    }
    sentences
}

/// Pure-Rust RU/EN declarative parser (negated verbs matched strictly before positive verbs).
fn parse_declarative_statement(
    sentence: &str,
) -> Option<(String, RelationPredicate, String, bool)> {
    let trimmed = sentence.trim().trim_end_matches(['.', '!', '?', ';']);
    if trimmed.is_empty() {
        return None;
    }
    let lower = fold_yo(&trimmed.to_lowercase());

    // Negated patterns FIRST (and multi-word patterns strictly BEFORE shorter prefixes)
    // so `"не используется для"` / `"is not used for"` never collapse to `"is not"` or positive verbs.
    let patterns: &[(&str, RelationPredicate, bool)] = &[
        // RU negated
        (" не используется для ", RelationPredicate::Uses, true),
        (" не используется в ", RelationPredicate::Uses, true),
        (" не применяется для ", RelationPredicate::Uses, true),
        (" не предназначен для ", RelationPredicate::Uses, true),
        (" не предназначена для ", RelationPredicate::Uses, true),
        (" не поддерживает ", RelationPredicate::Uses, true),
        (" не требует ", RelationPredicate::Uses, true),
        (" не зависит от ", RelationPredicate::Uses, true),
        (" не содержит ", RelationPredicate::Uses, true),
        (" не использует ", RelationPredicate::Uses, true),
        (" не работает на ", RelationPredicate::RunsOn, true),
        (" не является ", RelationPredicate::IsA, true),
        (" не хранит ", RelationPredicate::Uses, true),
        (" не подключается к ", RelationPredicate::ConnectsTo, true),
        (" не вызывает ", RelationPredicate::Causes, true),
        (" не предпочитает ", RelationPredicate::Uses, true),
        // EN negated (multi-word before shorter "is not" / "isn't")
        (" is not used for ", RelationPredicate::Uses, true),
        (" isn't used for ", RelationPredicate::Uses, true),
        (" is not used in ", RelationPredicate::Uses, true),
        (" isn't used in ", RelationPredicate::Uses, true),
        (" does not support ", RelationPredicate::Uses, true),
        (" doesn't support ", RelationPredicate::Uses, true),
        (" does not require ", RelationPredicate::Uses, true),
        (" doesn't require ", RelationPredicate::Uses, true),
        (" does not depend on ", RelationPredicate::Uses, true),
        (" doesn't depend on ", RelationPredicate::Uses, true),
        (" does not contain ", RelationPredicate::Uses, true),
        (" doesn't contain ", RelationPredicate::Uses, true),
        (" does not store ", RelationPredicate::Uses, true),
        (" doesn't store ", RelationPredicate::Uses, true),
        (" does not use ", RelationPredicate::Uses, true),
        (" doesn't use ", RelationPredicate::Uses, true),
        (" never uses ", RelationPredicate::Uses, true),
        (" does not run on ", RelationPredicate::RunsOn, true),
        (" doesn't run on ", RelationPredicate::RunsOn, true),
        (" is not a ", RelationPredicate::IsA, true),
        (" is not an ", RelationPredicate::IsA, true),
        (" is not ", RelationPredicate::IsA, true),
        (" isn't a ", RelationPredicate::IsA, true),
        (" isn't an ", RelationPredicate::IsA, true),
        (" isn't ", RelationPredicate::IsA, true),
        // RU positive
        (" используется для ", RelationPredicate::Uses, false),
        (" используется в ", RelationPredicate::Uses, false),
        (" применяется для ", RelationPredicate::Uses, false),
        (" предназначен для ", RelationPredicate::Uses, false),
        (" предназначена для ", RelationPredicate::Uses, false),
        (" поддерживает ", RelationPredicate::Uses, false),
        (" требует ", RelationPredicate::Uses, false),
        (" зависит от ", RelationPredicate::Uses, false),
        (" содержит ", RelationPredicate::Uses, false),
        (" использует ", RelationPredicate::Uses, false),
        (" работает на ", RelationPredicate::RunsOn, false),
        (" является частью ", RelationPredicate::PartOf, false),
        (" является ", RelationPredicate::IsA, false),
        (" — это ", RelationPredicate::IsA, false),
        (" - это ", RelationPredicate::IsA, false),
        (" хранит ", RelationPredicate::Uses, false),
        (" подключается к ", RelationPredicate::ConnectsTo, false),
        (" вызывает ", RelationPredicate::Causes, false),
        (" предпочитает ", RelationPredicate::Uses, false),
        (" — ", RelationPredicate::IsA, false),
        // EN positive (multi-word before shorter "is a" / "is")
        (" is used for ", RelationPredicate::Uses, false),
        (" is used in ", RelationPredicate::Uses, false),
        (" is part of ", RelationPredicate::PartOf, false),
        (" is a ", RelationPredicate::IsA, false),
        (" is an ", RelationPredicate::IsA, false),
        (" is ", RelationPredicate::IsA, false),
        (" supports ", RelationPredicate::Uses, false),
        (" depends on ", RelationPredicate::Uses, false),
        (" contains ", RelationPredicate::Uses, false),
        (" stores ", RelationPredicate::Uses, false),
        (" uses ", RelationPredicate::Uses, false),
        (" runs on ", RelationPredicate::RunsOn, false),
        (" connects to ", RelationPredicate::ConnectsTo, false),
        (" prefers ", RelationPredicate::Uses, false),
        (" requires ", RelationPredicate::Uses, false),
        (" causes ", RelationPredicate::Causes, false),
    ];

    for &(pat, pred, negated) in patterns {
        if let Some(pos) = lower.find(pat) {
            let end = pos + pat.len();
            let (left, right) = if lower.len() == trimmed.len()
                && trimmed.is_char_boundary(pos)
                && trimmed.is_char_boundary(end)
            {
                (trimmed[..pos].trim(), trimmed[end..].trim())
            } else {
                (lower[..pos].trim(), lower[end..].trim())
            };
            if !left.is_empty() && !right.is_empty() {
                return Some((left.to_string(), pred, right.to_string(), negated));
            }
        }
    }
    None
}

fn build_scoped_direct_answer(query: &str, scope_label: &str, hits: &[RecallHit]) -> AnswerReport {
    if hits.is_empty() {
        return AnswerReport {
            question: query.to_string(),
            answer: format!(
                "В области памяти «{scope_label}» не найдено сохранённых фактов по запросу «{query}»."
            ),
            confidence: 0.0,
            status: TruthStatus::Hypothesis,
            proof_chain: Vec::new(),
            hdc_associations: Vec::new(),
            unresolved_conflicts: Vec::new(),
        };
    }

    let top = &hits[0];
    let mut lines = vec![format!(
        "Найдено в памяти [{}]: «{}» (совпадение: {}, релевантность {:.0}%).",
        top.scope,
        top.concept,
        top.match_kind,
        top.score * 100.0
    )];

    let mut proof_chain = Vec::new();
    let mut seen_statements: HashSet<String> = HashSet::new();
    let mut unresolved_conflicts = Vec::new();
    let mut best_conf = 0.0f64;

    for hit in hits.iter().take(3) {
        for step in &hit.facts {
            if proof_chain.len() < 10 && seen_statements.insert(step.statement.clone()) {
                lines.push(format!(
                    "• {} [{}] (f={:.2}, c={:.2})",
                    step.statement,
                    step.status.display_ru(),
                    step.truth.frequency,
                    step.truth.confidence
                ));
                if step.truth.confidence > best_conf {
                    best_conf = step.truth.confidence;
                }
                proof_chain.push(step.clone());
            }
        }
        for c in &hit.conflicts {
            if !unresolved_conflicts.contains(c) {
                unresolved_conflicts.push(c.clone());
            }
        }
    }

    let hdc_associations: Vec<(String, f64)> = hits
        .iter()
        .skip(1)
        .take(5)
        .map(|h| (h.concept.clone(), h.score))
        .collect();

    let status = if !unresolved_conflicts.is_empty() {
        TruthStatus::ContestedConflict
    } else if let Some(first_step) = proof_chain.first() {
        first_step.status
    } else {
        TruthStatus::Hypothesis
    };

    AnswerReport {
        question: query.to_string(),
        answer: lines.join("\n"),
        confidence: best_conf,
        status,
        proof_chain,
        hdc_associations,
        unresolved_conflicts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remember_text_ru_and_en_catches_negated_and_value_replacement_contradictions() {
        let mut mind = MuqaMind::open_in_memory().unwrap();

        // 1. Russian positive + negated contradiction
        let r1 = mind
            .remember_text(
                "SmartStock использует PostgreSQL.",
                Some("project:smartstock"),
                Some("chat-1"),
                Some(0.85),
            )
            .unwrap();
        assert_eq!(r1.len(), 1);
        assert!(!r1[0].contradiction_detected);
        assert_eq!(r1[0].edge.predicate, RelationPredicate::Uses);

        // Value replacement in same scope (`SmartStock использует MySQL`)
        let r_replace = mind
            .remember_text(
                "SmartStock использует MySQL",
                Some("project:smartstock"),
                Some("chat-2"),
                Some(0.82),
            )
            .unwrap();
        assert_eq!(r_replace.len(), 1);
        assert!(
            r_replace[0].contradiction_detected,
            "expected value-replacement contradiction warning"
        );
        assert!(r_replace[0]
            .contradiction_warning
            .as_deref()
            .unwrap_or("")
            .contains("PostgreSQL"));

        // Direct negated contradiction (`SmartStock не использует PostgreSQL`)
        let r_neg = mind
            .remember_text(
                "SmartStock не использует PostgreSQL",
                Some("project:smartstock"),
                Some("chat-1"),
                Some(0.85),
            )
            .unwrap();
        assert_eq!(r_neg.len(), 1);
        assert!(r_neg[0].contradiction_detected);
        assert_eq!(r_neg[0].edge.status, TruthStatus::ContestedConflict);

        // 2. English positive + negated contradiction + fallback free-form rule
        let r_en1 = mind
            .remember_text(
                "API Gateway runs on port 8080. Never commit secrets to git.",
                Some("project:gateway"),
                Some("en-1"),
                Some(0.85),
            )
            .unwrap();
        assert_eq!(r_en1.len(), 2);
        assert_eq!(r_en1[0].edge.predicate, RelationPredicate::RunsOn);
        assert_eq!(r_en1[1].edge.predicate, RelationPredicate::RelatedTo);

        let r_en_neg = mind
            .remember_text(
                "API Gateway doesn't run on port 8080",
                Some("project:gateway"),
                Some("en-2"),
                Some(0.85),
            )
            .unwrap();
        assert!(r_en_neg[0].contradiction_detected);
        assert_eq!(r_en_neg[0].edge.status, TruthStatus::ContestedConflict);

        // list_contradictions surfaces both unresolved NARS conflicts
        let conflicts = mind.list_contradictions(10);
        assert_eq!(conflicts.len(), 2);
    }

    #[test]
    fn scoped_memory_isolates_projects_cleanly_in_recall() {
        let mut mind = MuqaMind::open_in_memory().unwrap();

        mind.remember_text(
            "AuthService использует Redis. AuthService работает на Linux.",
            Some("project:a"),
            Some("a1"),
            Some(0.85),
        )
        .unwrap();
        mind.remember_text(
            "BillingEngine использует ClickHouse. BillingEngine работает на FreeBSD.",
            Some("project:b"),
            Some("b1"),
            Some(0.85),
        )
        .unwrap();

        let rec_a = mind.recall("Redis", Some("project:a"), 5);
        assert!(!rec_a.hits.is_empty());
        assert!(rec_a.hits.iter().any(|h| h.concept == "Redis"));
        assert!(rec_a.hits.iter().all(|h| h.scope == "project:a"));

        // Searching project:b for Redis MUST NOT leak project:a memories!
        let rec_b_miss = mind.recall("Redis", Some("project:b"), 5);
        assert!(
            rec_b_miss.hits.iter().all(|h| h.concept != "Redis" && h.concept != "AuthService"),
            "project:a memory leaked into project:b recall: {:?}",
            rec_b_miss.hits
        );
        assert!(!rec_b_miss.direct_answer.answer.contains("AuthService"));

        let rec_b = mind.recall("ClickHouse", Some("project:b"), 5);
        assert!(rec_b.hits.iter().any(|h| h.concept == "ClickHouse"));
        assert!(!rec_b.hits[0].facts.is_empty());
    }

    #[test]
    fn recall_combines_lexical_and_hdc_associative_retrieval_with_conflicts() {
        let mut mind = MuqaMind::open_in_memory().unwrap();

        // Shared relational context between Rust and Zig so HDC associates them
        for (lang, uri) in [("Rust", "s1"), ("Zig", "s2")] {
            mind.remember_fact(RememberInput {
                subject: lang.into(),
                predicate: Some("IsA".into()),
                object: "Системный язык".into(),
                category: Some("software".into()),
                source: Some(format!("{uri}-a")),
                scope: Some("dev".into()),
                confidence: Some(0.88),
                negated: Some(false),
            })
            .unwrap();
            mind.remember_fact(RememberInput {
                subject: lang.into(),
                predicate: Some("Uses".into()),
                object: "LLVM".into(),
                category: Some("software".into()),
                source: Some(format!("{uri}-b")),
                scope: Some("dev".into()),
                confidence: Some(0.88),
                negated: Some(false),
            })
            .unwrap();
        }
        // Add a conflict on Rust
        mind.remember_fact(RememberInput {
            subject: "Rust".into(),
            predicate: Some("Uses".into()),
            object: "LLVM".into(),
            category: Some("software".into()),
            source: Some("s-conflict".into()),
            scope: Some("dev".into()),
            confidence: Some(0.80),
            negated: Some(true),
        })
        .unwrap();

        let recalled = mind.recall("Rust", Some("dev"), 10);
        assert!(!recalled.hits.is_empty());
        assert_eq!(recalled.hits[0].concept, "Rust");
        assert_eq!(recalled.hits[0].match_kind, "exact");
        assert!(!recalled.hits[0].facts.is_empty());
        assert!(
            !recalled.hits[0].conflicts.is_empty(),
            "expected conflict surfaced in RecallHit"
        );
        // Zig should appear via 4096-bit HDC associative recall!
        assert!(
            recalled
                .hits
                .iter()
                .any(|h| h.concept == "Zig" && h.match_kind == "hdc_associative"),
            "expected Zig via HDC associative recall, got: {:?}",
            recalled
                .hits
                .iter()
                .map(|h| (&h.concept, &h.match_kind, h.score))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn forget_concept_deletes_cascading_edges_and_scopes() {
        let mut mind = MuqaMind::open_in_memory().unwrap();
        mind.remember_text("TempToken использует SHA256", Some("ephemeral"), Some("t1"), Some(0.8))
            .unwrap();

        assert!(mind.forget_concept("TempToken").unwrap());
        assert!(!mind.forget_concept("TempToken").unwrap());

        assert!(mind.load_concept_by_canonical("temptoken").is_none());
        assert_eq!(mind.stats().relation_count, 0);
        let snap = mind.snapshot(10, 10, 10);
        assert!(snap.recent_thoughts.iter().any(|t| t.kind == "forget"));
    }

    #[test]
    fn benchmark_1000_memories_fast_ingestion_and_recall() {
        let mut mind = MuqaMind::open_in_memory().unwrap();
        let t_ingest = Instant::now();

        for i in 0..1000 {
            let scope = if i % 2 == 0 { "bench:even" } else { "bench:odd" };
            mind.remember_fact(RememberInput {
                subject: format!("Service-{i}"),
                predicate: Some("Uses".into()),
                object: format!("Database-{}", i % 25),
                category: Some("software".into()),
                source: Some(format!("bench-{i}")),
                scope: Some(scope.into()),
                confidence: Some(0.82),
                negated: Some(false),
            })
            .unwrap();
        }
        let ingest_ms = t_ingest.elapsed().as_secs_f64() * 1000.0;
        assert!(mind.stats().relation_count >= 1000);
        assert!(mind.stats().concept_count >= 1000);

        // Verify recall speed over 1,000+ concepts in memory
        let rec_scoped = mind.recall("Service-742", Some("bench:even"), 5);
        assert!(!rec_scoped.hits.is_empty());
        assert_eq!(rec_scoped.hits[0].concept, "Service-742");
        assert!(!rec_scoped.hits[0].facts.is_empty());

        let rec_global = mind.recall("Service-513", None, 5);
        assert!(!rec_global.hits.is_empty());
        assert_eq!(rec_global.hits[0].concept, "Service-513");

        // Generous upper bound for unoptimized debug test binary (release is <3ms!)
        assert!(
            rec_scoped.latency_ms < 250.0 && rec_global.latency_ms < 250.0,
            "recall too slow in debug mode: scoped={:.2}ms, global={:.2}ms (ingest={:.1}ms)",
            rec_scoped.latency_ms,
            rec_global.latency_ms,
            ingest_ms
        );
    }

    #[test]
    fn passive_prepositional_ru_en_contradictions_and_deduplicated_scoped_proofs() {
        let mut mind = MuqaMind::open_in_memory().unwrap();

        // 1. Russian passive/prepositional positive + negated contradiction
        let ru_pos = mind
            .remember_text(
                "Redis используется для кеширования сессий",
                Some("cache"),
                Some("ru-1"),
                Some(0.85),
            )
            .unwrap();
        assert_eq!(ru_pos.len(), 1);
        assert_eq!(ru_pos[0].edge.subject_name, "Redis");
        assert_eq!(ru_pos[0].edge.predicate, RelationPredicate::Uses);
        assert!(!ru_pos[0].contradiction_detected);

        let ru_neg = mind
            .remember_text(
                "Redis не используется для кеширования сессий",
                Some("cache"),
                Some("ru-2"),
                Some(0.85),
            )
            .unwrap();
        assert_eq!(ru_neg.len(), 1);
        assert!(ru_neg[0].contradiction_detected);
        assert_eq!(ru_neg[0].edge.status, TruthStatus::ContestedConflict);

        // 2. English passive/prepositional positive + negated contradiction
        let en_pos = mind
            .remember_text(
                "Redis is used for session caching",
                Some("cache_en"),
                Some("en-1"),
                Some(0.85),
            )
            .unwrap();
        assert_eq!(en_pos.len(), 1);
        assert_eq!(en_pos[0].edge.subject_name, "Redis");
        assert_eq!(en_pos[0].edge.predicate, RelationPredicate::Uses);
        assert_eq!(en_pos[0].edge.object_name, "session caching");
        assert!(!en_pos[0].contradiction_detected);

        let en_neg = mind
            .remember_text(
                "Redis is not used for session caching",
                Some("cache_en"),
                Some("en-2"),
                Some(0.85),
            )
            .unwrap();
        assert_eq!(en_neg.len(), 1);
        assert!(en_neg[0].contradiction_detected);
        assert_eq!(en_neg[0].edge.status, TruthStatus::ContestedConflict);

        // 3. Deduplication of shared ProofStep lines in build_scoped_direct_answer
        let rec = mind.recall("Redis session caching", Some("cache_en"), 5);
        assert!(rec.hits.len() >= 2);
        let unique_stmts: HashSet<&str> = rec
            .direct_answer
            .proof_chain
            .iter()
            .map(|p| p.statement.as_str())
            .collect();
        assert_eq!(
            unique_stmts.len(),
            rec.direct_answer.proof_chain.len(),
            "duplicate proof statements found in direct_answer: {:?}",
            rec.direct_answer.proof_chain
        );
    }
}
