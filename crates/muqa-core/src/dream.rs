//! Offline Dream Cycle memory consolidation engine.
//!
//! Performs bounded, biologically inspired consolidation passes:
//! 1. **Hebbian strengthening** on multi-source verified/strong relations.
//! 2. **Synaptic decay & noise pruning** on ultra-weak single-source unverified edges.
//! 3. **NARS syllogistic deduction** (`A -> B` + `B -> C` => `A -> C`, up to 128 per cycle)
//!    and **NARS induction** (`M -> S` + `M -> P` => cautious `S -> P`, up to 48 per cycle).
//! 4. **Category & taxonomy abstraction synthesis** (up to 24 per cycle).
//! 5. **Cross-Domain 4096-bit HDC Analogy & Keystone Bridge Discovery** (up to 12 insights/cycle).
//! 6. **Empirical Source Trust Meta-Learning** updating the `source_trust` table from
//!    corroboration vs conflict outcomes across external knowledge domains.
//! 7. Persists a Russian `DreamReport` into SQLite and logs a live dream thought.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, OptionalExtension};

use crate::graph::MuqaMind;
use crate::hdc::HyperVector;
use crate::nars::{TruthStatus, TruthValue};
use crate::types::{
    domain_label_ru, plural_ru, DreamReport, FactAssertion, RelationPredicate, SourceKind,
};

/// Hard cap on newly deduced syllogistic relations per dream cycle (Overdrive).
const MAX_DEDUCTIONS_PER_CYCLE: usize = 128;

/// Hard cap on newly induced NARS generalizations per dream cycle (Overdrive).
const MAX_INDUCTIONS_PER_CYCLE: usize = 48;

/// Hard cap on newly synthesized abstractions per dream cycle (Overdrive).
const MAX_ABSTRACTIONS_PER_CYCLE: usize = 24;

/// Hard cap on newly discovered cross-domain analogy / keystone insights per dream cycle.
const MAX_INSIGHTS_PER_CYCLE: usize = 12;

/// Minimum 4096-bit HDC similarity between two different-category concepts (`>4.5σ` above 0.50).
const CROSS_DOMAIN_HDC_THRESHOLD: f64 = 0.535;

#[derive(Clone)]
struct SyllogismEdge {
    id: i64,
    subject_id: i64,
    subject_name: String,
    subject_cat: String,
    predicate: RelationPredicate,
    object_id: i64,
    object_name: String,
    object_cat: String,
    truth: TruthValue,
}

impl MuqaMind {
    /// Executes one full offline Dream Cycle consolidation pass and persists its report.
    pub fn run_dream_cycle(&mut self) -> Result<DreamReport, String> {
        let now = Self::now_iso();

        // 0. Resolve conflicts where an overwhelming multi-source consensus (3+ independent sources) outvotes 1 outlier.
        let resolved_conflicts = self.dream_resolve_consensus_conflicts(&now)?;

        // 1. Hebbian strengthening on corroborated verified / strong edges.
        let strengthened_links = self.dream_strengthen_hebbian(&now)?;

        // 2. Gentle synaptic decay & pruning of ultra-weak single-source noise.
        let (pruned_noise, affected_by_prune) = self.dream_decay_and_prune(&now)?;

        // 3. Bounded NARS syllogistic deduction (A -> B + B -> C => A -> C)
        //    and cautious NARS induction (M -> S + M -> P => S -> P).
        let deduced_syllogisms = self.dream_deduce_syllogisms()?;
        let induced_patterns = self.dream_induce_patterns()?;
        let deduced_relations = deduced_syllogisms.saturating_add(induced_patterns);

        // 4. Category & IsA-cluster abstraction synthesis.
        let abstractions_created = self.dream_synthesize_abstractions()?;

        // 5. Cross-Domain 4096-bit HDC Analogy & Keystone Bridge Discovery.
        let new_insights = self.dream_discover_insights(&now)?;

        // 6. Empirical Source Trust Meta-Learning across external domains.
        let top_trusted_source = self.dream_update_source_trust(&now)?;

        // Recompute HDC composite vectors for nodes touched by pruning.
        for cid in affected_by_prune {
            let _ = self.recompute_concept_hdc(cid);
            let _ = self.refresh_concept_epistemic_state(cid);
        }

        // 7. Count open unresolved conflicts remaining in memory.
        let open_conflicts: u32 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM relations WHERE has_conflict = 1 OR status = 'ContestedConflict'",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);

        let trust_note = match top_trusted_source {
            Some((domain, score)) => format!(
                " Наиболее надёжный источник: {} (доверие {:.0}%).",
                domain,
                score * 100.0
            ),
            None => String::new(),
        };

        let resolved_note = if resolved_conflicts > 0 {
            format!(", разрешено споров большинством: {}", resolved_conflicts)
        } else {
            String::new()
        };

        let insights_note = if new_insights > 0 {
            format!(
                " Открыто {} {}.",
                new_insights,
                plural_ru(new_insights, "новый инсайт", "новых инсайта", "новых инсайтов")
            )
        } else {
            String::new()
        };

        let summary = format!(
            "Цикл сна завершён: усилено {} связей, очищено {} шумовых гипотез, выведено {} новых связей по NARS (дедукция: {}, индукция: {}), синтезировано {} абстракций{}, открытых конфликтов: {}.{}{}",
            strengthened_links,
            pruned_noise,
            deduced_relations,
            deduced_syllogisms,
            induced_patterns,
            abstractions_created,
            resolved_note,
            open_conflicts,
            insights_note,
            trust_note
        );

        self.conn
            .execute(
                "INSERT INTO dream_reports (
                    timestamp, pruned_noise, strengthened_links, deduced_relations,
                    abstractions_created, open_conflicts, summary
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    now,
                    pruned_noise,
                    strengthened_links,
                    deduced_relations,
                    abstractions_created,
                    open_conflicts,
                    summary
                ],
            )
            .map_err(|e| format!("Failed to persist dream report: {e}"))?;

        let id = self.conn.last_insert_rowid();
        self.log_thought("dream", "dream", &summary, None)?;

        Ok(DreamReport {
            id,
            timestamp: now,
            pruned_noise,
            strengthened_links,
            deduced_relations,
            abstractions_created,
            open_conflicts,
            summary,
        })
    }

    fn dream_resolve_consensus_conflicts(&mut self, now: &str) -> Result<u32, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT r.id, r.subject_id, r.object_id, s.display_name, r.predicate, o.display_name,
                        r.frequency, r.confidence, r.evidence_count
                 FROM relations r
                 JOIN concepts s ON s.id = r.subject_id
                 JOIN concepts o ON o.id = r.object_id
                 WHERE r.has_conflict = 1 OR r.status = 'ContestedConflict'",
            )
            .map_err(|e| format!("Failed to query conflicted edges: {e}"))?;

        struct ConflictRow {
            rel_id: i64,
            subj_id: i64,
            obj_id: i64,
            subj_name: String,
            pred_str: String,
            obj_name: String,
            freq: f64,
            conf: f64,
            ev_count: u32,
        }

        let rows: Vec<ConflictRow> = stmt
            .query_map([], |row| {
                Ok(ConflictRow {
                    rel_id: row.get(0)?,
                    subj_id: row.get(1)?,
                    obj_id: row.get(2)?,
                    subj_name: row.get(3)?,
                    pred_str: row.get(4)?,
                    obj_name: row.get(5)?,
                    freq: row.get(6)?,
                    conf: row.get(7)?,
                    ev_count: row.get(8)?,
                })
            })
            .map_err(|e| format!("Failed to iterate conflicted edges: {e}"))?
            .flatten()
            .collect();
        drop(stmt);

        let mut resolved = 0u32;
        let mut touched = HashSet::new();

        for ConflictRow {
            rel_id,
            subj_id,
            obj_id,
            subj_name,
            pred_str,
            obj_name,
            freq,
            conf,
            ev_count,
        } in rows
        {
            let mut ev_stmt = self
                .conn
                .prepare("SELECT frequency, confidence FROM evidence_log WHERE relation_id = ?1")
                .map_err(|e| format!("Failed to query evidence_log for {rel_id}: {e}"))?;
            let ev_rows: Vec<(f64, f64)> = ev_stmt
                .query_map(params![rel_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| format!("Failed to read evidence_log for {rel_id}: {e}"))?
                .flatten()
                .collect();
            drop(ev_stmt);

            let pos_count = ev_rows.iter().filter(|(f, _)| *f >= 0.65).count();
            let neg_count = ev_rows.iter().filter(|(f, _)| *f <= 0.35).count();

            // Resolve when a clear majority (at least 3 independent agreeing sources outvoting outliers 2:1+) exists
            let positive_consensus = pos_count >= 3 && pos_count >= neg_count.saturating_mul(2);
            let negative_consensus = neg_count >= 3 && neg_count >= pos_count.saturating_mul(2);

            if positive_consensus || negative_consensus {
                let consensus_truth = if positive_consensus {
                    let mut acc: Option<TruthValue> = None;
                    for (f, c) in ev_rows.iter().filter(|(f, _)| *f >= 0.65) {
                        let tv = TruthValue::new(*f, *c);
                        acc = Some(match acc {
                            Some(cur) => cur.revision(tv),
                            None => tv,
                        });
                    }
                    acc.unwrap_or_else(|| TruthValue::new(freq.max(0.75), conf))
                } else {
                    let mut acc: Option<TruthValue> = None;
                    for (f, c) in ev_rows.iter().filter(|(f, _)| *f <= 0.35) {
                        let tv = TruthValue::new(*f, *c);
                        acc = Some(match acc {
                            Some(cur) => cur.revision(tv),
                            None => tv,
                        });
                    }
                    acc.unwrap_or_else(|| TruthValue::new(freq.min(0.20), conf))
                };

                let new_status = TruthStatus::classify(consensus_truth, ev_count, false);
                self.conn
                    .execute(
                        "UPDATE relations
                         SET has_conflict = 0,
                             conflict_note = NULL,
                             frequency = ?1,
                             confidence = ?2,
                             status = ?3,
                             updated_at = ?4
                         WHERE id = ?5",
                        params![
                            consensus_truth.frequency,
                            consensus_truth.confidence,
                            new_status.as_str(),
                            now,
                            rel_id
                        ],
                    )
                    .map_err(|e| format!("Failed to resolve conflict {rel_id}: {e}"))?;

                let pred_ru = RelationPredicate::from_str_lossy(&pred_str).display_ru();
                let (maj, min) = if positive_consensus {
                    (pos_count, neg_count)
                } else {
                    (neg_count, pos_count)
                };
                let msg = format!(
                    "Во сне закрыт спор большинством источников ({} против {}): «{}» {} «{}» → {}.",
                    maj,
                    min,
                    subj_name,
                    pred_ru,
                    obj_name,
                    new_status.display_ru()
                );
                let _ = self.log_thought("dream", "resolve", &msg, Some(&subj_name));
                touched.insert(subj_id);
                touched.insert(obj_id);
                resolved += 1;
            }
        }

        for cid in touched {
            let _ = self.refresh_concept_epistemic_state(cid);
        }

        Ok(resolved)
    }

    fn dream_strengthen_hebbian(&mut self, now: &str) -> Result<u32, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, subject_id, object_id, hebbian_weight
                 FROM relations
                 WHERE status IN ('VerifiedFact', 'StrongBelief')
                   AND evidence_count >= 2
                   AND has_conflict = 0
                   AND hebbian_weight < 2.0",
            )
            .map_err(|e| format!("Failed to query edges for Hebbian strengthening: {e}"))?;

        let candidates: Vec<(i64, i64, i64, f64)> = stmt
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .map_err(|e| format!("Failed to iterate Hebbian candidates: {e}"))?
            .flatten()
            .collect();
        drop(stmt);

        let mut strengthened = 0u32;
        let mut boosted_concepts = HashSet::new();

        for (rel_id, subj_id, obj_id, weight) in candidates {
            let next_weight = (weight + 0.12).min(2.0);
            if next_weight > weight + 1e-6 {
                self.conn
                    .execute(
                        "UPDATE relations SET hebbian_weight = ?1, updated_at = ?2 WHERE id = ?3",
                        params![next_weight, now, rel_id],
                    )
                    .map_err(|e| format!("Failed to strengthen relation {rel_id}: {e}"))?;
                strengthened += 1;
                boosted_concepts.insert(subj_id);
                boosted_concepts.insert(obj_id);
            }
        }

        for cid in boosted_concepts {
            let _ = self.conn.execute(
                "UPDATE concepts SET salience = MIN(1.0, salience + 0.03), updated_at = ?1 WHERE id = ?2",
                params![now, cid],
            );
        }

        Ok(strengthened)
    }

    fn dream_decay_and_prune(&mut self, now: &str) -> Result<(u32, HashSet<i64>), String> {
        // Gentle synaptic decay on single-source unverified hypotheses.
        let _ = self.conn.execute(
            "UPDATE relations
             SET hebbian_weight = MAX(0.05, hebbian_weight * 0.94), updated_at = ?1
             WHERE status = 'Hypothesis'
               AND evidence_count <= 1
               AND has_conflict = 0",
            params![now],
        );

        // Identify ultra-weak single-source noise edges eligible for pruning.
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, subject_id, object_id
                 FROM relations
                 WHERE confidence < 0.22
                   AND evidence_count <= 1
                   AND hebbian_weight < 0.35
                   AND has_conflict = 0",
            )
            .map_err(|e| format!("Failed to query noise edges for pruning: {e}"))?;

        let to_prune: Vec<(i64, i64, i64)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .map_err(|e| format!("Failed to iterate noise edges: {e}"))?
            .flatten()
            .collect();
        drop(stmt);

        let mut pruned = 0u32;
        let mut affected = HashSet::new();
        for (rel_id, subj_id, obj_id) in to_prune {
            let deleted = self
                .conn
                .execute("DELETE FROM relations WHERE id = ?1", params![rel_id])
                .map_err(|e| format!("Failed to prune noise relation {rel_id}: {e}"))?;
            if deleted > 0 {
                pruned += 1;
                affected.insert(subj_id);
                affected.insert(obj_id);
            }
        }

        Ok((pruned, affected))
    }

    fn dream_deduce_syllogisms(&mut self) -> Result<u32, String> {
        let edges = self.load_syllogism_edges()?;
        if edges.len() < 2 {
            return Ok(0);
        }

        let mut outgoing: HashMap<i64, Vec<SyllogismEdge>> = HashMap::new();
        for edge in &edges {
            outgoing.entry(edge.subject_id).or_default().push(edge.clone());
        }

        let mut proposed: Vec<FactAssertion> = Vec::new();
        let mut seen_triples: HashSet<(i64, RelationPredicate, i64)> = HashSet::new();

        'outer: for ab in &edges {
            let Some(bc_list) = outgoing.get(&ab.object_id) else {
                continue;
            };
            for bc in bc_list {
                if ab.subject_id == bc.object_id {
                    continue;
                }
                let Some(inferred_pred) = syllogism_chain(ab.predicate, bc.predicate) else {
                    continue;
                };

                let inferred_truth = TruthValue::deduction(ab.truth, bc.truth);
                if inferred_truth.confidence < 0.25 || inferred_truth.frequency < 0.55 {
                    continue;
                }

                let key = (ab.subject_id, inferred_pred, bc.object_id);
                if !seen_triples.insert(key) {
                    continue;
                }

                let source_uri = format!(
                    "nars://deduction/{}:{}/{}",
                    ab.id,
                    bc.id,
                    inferred_pred.as_str()
                );

                // Skip if this exact deduction or a stronger verified relation already exists.
                if self.deduction_already_known(
                    ab.subject_id,
                    inferred_pred,
                    bc.object_id,
                    &source_uri,
                    inferred_truth.confidence,
                )? {
                    continue;
                }

                proposed.push(FactAssertion {
                    subject: ab.subject_name.clone(),
                    subject_category: ab.subject_cat.clone(),
                    predicate: inferred_pred,
                    object: bc.object_name.clone(),
                    object_category: bc.object_cat.clone(),
                    truth: inferred_truth,
                    source_kind: SourceKind::InferenceNars,
                    source_uri,
                    excerpt: format!(
                        "Силлогизм NARS: «{}» {} «{}» и «{}» {} «{}» ⇒ «{}» {} «{}».",
                        ab.subject_name,
                        ab.predicate.display_ru(),
                        ab.object_name,
                        bc.subject_name,
                        bc.predicate.display_ru(),
                        bc.object_name,
                        ab.subject_name,
                        inferred_pred.display_ru(),
                        bc.object_name
                    ),
                });

                if proposed.len() >= MAX_DEDUCTIONS_PER_CYCLE {
                    break 'outer;
                }
            }
        }

        let mut deduced = 0u32;
        for fact in proposed {
            if self.assert_fact(fact).is_ok() {
                deduced += 1;
            }
        }
        Ok(deduced)
    }

    /// Cautious NARS Induction pass (bounded to `MAX_INDUCTIONS_PER_CYCLE`):
    /// when an instance/concept `M` has strong/verified outgoing links `(M -> S)`
    /// and `(M -> P)`, cautiously generalizes `S -> P` via `TruthValue::induction`
    /// (requiring resulting `confidence >= 0.35`, never self-loops or duplicates).
    fn dream_induce_patterns(&mut self) -> Result<u32, String> {
        let edges = self.load_syllogism_edges()?;
        if edges.len() < 2 {
            return Ok(0);
        }

        let mut outgoing: HashMap<i64, Vec<SyllogismEdge>> = HashMap::new();
        for edge in edges {
            if matches!(
                edge.predicate,
                RelationPredicate::IsA | RelationPredicate::Uses | RelationPredicate::RunsOn
            ) && edge.truth.confidence >= 0.65
                && edge.truth.frequency >= 0.70
            {
                outgoing.entry(edge.subject_id).or_default().push(edge);
            }
        }

        let mut proposed: Vec<FactAssertion> = Vec::new();
        let mut seen_triples: HashSet<(i64, RelationPredicate, i64)> = HashSet::new();

        let mut subject_ids: Vec<i64> = outgoing.keys().copied().collect();
        subject_ids.sort_unstable();

        'outer: for m_id in subject_ids {
            let Some(m_edges) = outgoing.get(&m_id) else {
                continue;
            };
            if m_edges.len() < 2 {
                continue;
            }

            for (i, e1) in m_edges.iter().enumerate() {
                for (j, e2) in m_edges.iter().enumerate() {
                    if i == j || e1.object_id == e2.object_id {
                        continue;
                    }

                    // Derive sound inductive pairs from shared subject M:
                    // 1) M IsA S  +  M Uses P   => S Uses P
                    // 2) M IsA S  +  M RunsOn P => S RunsOn P
                    // 3) M IsA S  +  M IsA P (S.id < P.id)   => S RelatedTo P
                    // 4) M Uses S +  M Uses P (S.id < P.id)  => S RelatedTo P
                    let matched = match (e1.predicate, e2.predicate) {
                        (RelationPredicate::IsA, RelationPredicate::Uses) => {
                            Some((e1, e2, RelationPredicate::Uses))
                        }
                        (RelationPredicate::IsA, RelationPredicate::RunsOn) => {
                            Some((e1, e2, RelationPredicate::RunsOn))
                        }
                        (RelationPredicate::IsA, RelationPredicate::IsA)
                            if e1.object_id < e2.object_id =>
                        {
                            Some((e1, e2, RelationPredicate::RelatedTo))
                        }
                        (RelationPredicate::Uses, RelationPredicate::Uses)
                            if e1.object_id < e2.object_id =>
                        {
                            Some((e1, e2, RelationPredicate::RelatedTo))
                        }
                        _ => None,
                    };
                    let Some((subj_edge, obj_edge, induced_pred)) = matched else {
                        continue;
                    };

                    let inferred_truth = TruthValue::induction(obj_edge.truth, subj_edge.truth);
                    if inferred_truth.confidence < 0.35 || inferred_truth.frequency < 0.65 {
                        continue;
                    }

                    let key = (subj_edge.object_id, induced_pred, obj_edge.object_id);
                    if !seen_triples.insert(key) {
                        continue;
                    }

                    let source_uri = format!(
                        "nars://induction/{}:{}/{}",
                        subj_edge.id,
                        obj_edge.id,
                        induced_pred.as_str()
                    );

                    if self.deduction_already_known(
                        subj_edge.object_id,
                        induced_pred,
                        obj_edge.object_id,
                        &source_uri,
                        inferred_truth.confidence,
                    )? {
                        continue;
                    }

                    proposed.push(FactAssertion {
                        subject: subj_edge.object_name.clone(),
                        subject_category: subj_edge.object_cat.clone(),
                        predicate: induced_pred,
                        object: obj_edge.object_name.clone(),
                        object_category: obj_edge.object_cat.clone(),
                        truth: inferred_truth,
                        source_kind: SourceKind::InferenceNars,
                        source_uri,
                        excerpt: format!(
                            "Индукция NARS через «{}»: «{}» {} «{}» и «{}» {} «{}» ⇒ «{}» {} «{}».",
                            subj_edge.subject_name,
                            subj_edge.subject_name,
                            subj_edge.predicate.display_ru(),
                            subj_edge.object_name,
                            obj_edge.subject_name,
                            obj_edge.predicate.display_ru(),
                            obj_edge.object_name,
                            subj_edge.object_name,
                            induced_pred.display_ru(),
                            obj_edge.object_name
                        ),
                    });

                    if proposed.len() >= MAX_INDUCTIONS_PER_CYCLE {
                        break 'outer;
                    }
                }
            }
        }

        let mut induced = 0u32;
        for fact in proposed {
            if self.assert_fact(fact).is_ok() {
                induced += 1;
            }
        }
        Ok(induced)
    }

    /// Computes empirical corroboration vs conflict ratios per external source domain
    /// from `evidence_log` joined with `relations`, persists into `source_trust`, and
    /// returns the highest-trust source domain `(domain, trust_score)`.
    fn dream_update_source_trust(&mut self, now: &str) -> Result<Option<(String, f64)>, String> {
        let mut counts: HashMap<String, (u32, u32)> = HashMap::new();

        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT el.source_uri, r.status, r.has_conflict
                     FROM evidence_log el
                     JOIN relations r ON r.id = el.relation_id",
                )
                .map_err(|e| format!("Failed to query evidence for source_trust: {e}"))?;

            let rows = stmt
                .query_map([], |row| {
                    let uri: String = row.get(0)?;
                    let status: String = row.get(1)?;
                    let hc: i64 = row.get(2)?;
                    Ok((uri, status, hc != 0))
                })
                .map_err(|e| format!("Failed to iterate evidence for source_trust: {e}"))?;

            for (uri, status, has_conflict) in rows.flatten() {
                let Some(domain) = extract_source_domain(&uri) else {
                    continue;
                };
                let entry = counts.entry(domain).or_insert((0, 0));
                if has_conflict || status == "ContestedConflict" || status == "Refuted" {
                    entry.1 = entry.1.saturating_add(1);
                } else if status == "VerifiedFact" || status == "StrongBelief" {
                    entry.0 = entry.0.saturating_add(1);
                }
            }
        }

        if counts.is_empty() {
            return Ok(None);
        }

        let mut best: Option<(String, u32, f64)> = None;

        for (domain, (verified_hits, conflict_hits)) in counts {
            // Laplace-smoothed empirical trust ratio (conflicts weighted 2x)
            let trust_score = ((verified_hits as f64 + 1.0)
                / (verified_hits as f64 + 2.0 * (conflict_hits as f64) + 2.0))
                .clamp(0.01, 0.99);

            self.conn
                .execute(
                    "INSERT INTO source_trust (domain, verified_hits, conflict_hits, trust_score, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(domain) DO UPDATE SET
                        verified_hits = excluded.verified_hits,
                        conflict_hits = excluded.conflict_hits,
                        trust_score = excluded.trust_score,
                        updated_at = excluded.updated_at",
                    params![domain, verified_hits, conflict_hits, trust_score, now],
                )
                .map_err(|e| format!("Failed to upsert source_trust for '{domain}': {e}"))?;

            if verified_hits > 0 {
                let replace = match &best {
                    None => true,
                    Some((b_dom, b_ver, b_score)) => {
                        trust_score > *b_score + 1e-9
                            || ((trust_score - *b_score).abs() <= 1e-9
                                && (verified_hits > *b_ver
                                    || (verified_hits == *b_ver && domain < *b_dom)))
                    }
                };
                if replace {
                    best = Some((domain, verified_hits, trust_score));
                }
            }
        }

        Ok(best.map(|(dom, _, score)| (dom, score)))
    }

    /// Returns stored empirical source trust rankings `(domain, verified_hits, conflict_hits, trust_score)`
    /// ordered by `trust_score DESC, verified_hits DESC`.
    pub fn source_trust_scores(&self) -> Vec<(String, u32, u32, f64)> {
        let mut stmt = match self.conn.prepare(
            "SELECT domain, verified_hits, conflict_hits, trust_score
             FROM source_trust
             ORDER BY trust_score DESC, verified_hits DESC, domain ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let rows = match stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, u32>(1)?,
                row.get::<_, u32>(2)?,
                row.get::<_, f64>(3)?,
            ))
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };

        rows.flatten().collect()
    }

    fn load_syllogism_edges(&self) -> Result<Vec<SyllogismEdge>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT r.id, r.subject_id, s.display_name, s.category,
                        r.predicate, r.object_id, o.display_name, o.category,
                        r.frequency, r.confidence
                 FROM relations r
                 JOIN concepts s ON s.id = r.subject_id
                 JOIN concepts o ON o.id = r.object_id
                 WHERE r.frequency >= 0.65
                   AND r.confidence >= 0.50
                   AND r.has_conflict = 0
                   AND s.category != 'abstraction'
                   AND o.category != 'abstraction'
                 ORDER BY r.confidence DESC, r.hebbian_weight DESC
                 LIMIT 2000",
            )
            .map_err(|e| format!("Failed to load syllogism candidate edges: {e}"))?;

        let rows = stmt
            .query_map([], |row| {
                let pred_str: String = row.get(4)?;
                let f: f64 = row.get(8)?;
                let c: f64 = row.get(9)?;
                Ok(SyllogismEdge {
                    id: row.get(0)?,
                    subject_id: row.get(1)?,
                    subject_name: row.get(2)?,
                    subject_cat: row.get(3)?,
                    predicate: RelationPredicate::from_str_lossy(&pred_str),
                    object_id: row.get(5)?,
                    object_name: row.get(6)?,
                    object_cat: row.get(7)?,
                    truth: TruthValue::new(f, c),
                })
            })
            .map_err(|e| format!("Failed to map syllogism edges: {e}"))?;

        Ok(rows.flatten().collect())
    }

    fn deduction_already_known(
        &self,
        subject_id: i64,
        predicate: RelationPredicate,
        object_id: i64,
        source_uri: &str,
        inferred_conf: f64,
    ) -> Result<bool, String> {
        let existing: Option<(i64, f64, String)> = self
            .conn
            .query_row(
                "SELECT id, confidence, status FROM relations
                 WHERE subject_id = ?1 AND predicate = ?2 AND object_id = ?3",
                params![subject_id, predicate.as_str(), object_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("Failed to check existing deduction target: {e}"))?;

        let Some((rel_id, cur_conf, cur_status)) = existing else {
            return Ok(false);
        };

        if cur_status == "VerifiedFact" && cur_conf >= inferred_conf {
            return Ok(true);
        }

        let has_same_uri: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM evidence_log WHERE relation_id = ?1 AND source_uri = ?2",
                params![rel_id, source_uri],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("Failed to check deduction provenance: {e}"))?;

        Ok(has_same_uri.is_some())
    }

    fn dream_synthesize_abstractions(&mut self) -> Result<u32, String> {
        let mut created = 0u32;

        // Pattern A: Shared `IsA` target with >= 3 distinct member concepts.
        let isa_clusters: Vec<(i64, String, String, Vec<String>)> = {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT r.object_id, o.canonical, o.display_name, s.display_name
                     FROM relations r
                     JOIN concepts s ON s.id = r.subject_id
                     JOIN concepts o ON o.id = r.object_id
                     WHERE r.predicate = 'IsA'
                       AND r.frequency >= 0.60
                       AND r.has_conflict = 0
                       AND s.category != 'abstraction'
                       AND o.category != 'abstraction'
                     ORDER BY r.object_id ASC, s.salience DESC",
                )
                .map_err(|e| format!("Failed to query IsA clusters: {e}"))?;

            let mut grouped: HashMap<i64, (String, String, Vec<String>)> = HashMap::new();
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                })
                .map_err(|e| format!("Failed to iterate IsA clusters: {e}"))?;

            for (obj_id, obj_canon, obj_disp, subj_disp) in rows.flatten() {
                let entry = grouped
                    .entry(obj_id)
                    .or_insert_with(|| (obj_canon, obj_disp, Vec::new()));
                if !entry.2.contains(&subj_disp) {
                    entry.2.push(subj_disp);
                }
            }

            grouped
                .into_iter()
                .filter(|(_, (_, _, members))| members.len() >= 3)
                .map(|(id, (canon, disp, members))| (id, canon, disp, members))
                .collect()
        };

        for (_obj_id, obj_canon, obj_disp, members) in isa_clusters {
            if (created as usize) >= MAX_ABSTRACTIONS_PER_CYCLE {
                break;
            }
            let abs_name = format!("Класс: {obj_disp}");
            let source_uri = format!("dream://abstraction/isa/{obj_canon}");
            if self.evidence_uri_exists(&source_uri)? {
                continue;
            }

            let preview = members.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
            let mem_cnt = members.len() as u32;
            let abs_summary = format!(
                "Абстракция сна: объединяет {} {} ({}) через общий тип «{}».",
                mem_cnt,
                plural_ru(mem_cnt, "понятие", "понятия", "понятий"),
                preview,
                obj_disp
            );

            self.upsert_concept(
                &abs_name,
                "abstraction",
                Some(&abs_summary),
                Some(TruthValue::new(0.85, 0.58)),
            )?;
            let _ = self.mark_web_explored(&abs_name, Some(&abs_summary));

            if self
                .assert_fact(FactAssertion {
                    subject: obj_disp.clone(),
                    subject_category: "concept".into(),
                    predicate: RelationPredicate::PartOf,
                    object: abs_name,
                    object_category: "abstraction".into(),
                    truth: TruthValue::new(0.85, 0.58),
                    source_kind: SourceKind::DreamAbstraction,
                    source_uri,
                    excerpt: abs_summary,
                })
                .is_ok()
            {
                created += 1;
            }
        }

        // Pattern B: Shared domain category with >= 3 distinct concepts.
        if (created as usize) < MAX_ABSTRACTIONS_PER_CYCLE {
            let cat_clusters: Vec<(String, Vec<String>)> = {
                let mut stmt = self
                    .conn
                    .prepare(
                        "SELECT category, display_name
                         FROM concepts
                         WHERE LOWER(category) NOT IN ('general', 'unknown', 'abstraction', 'measurement', 'metric', 'telemetry', 'concept', 'number', '')
                         ORDER BY category ASC, salience DESC",
                    )
                    .map_err(|e| format!("Failed to query category clusters: {e}"))?;

                let mut grouped: HashMap<String, Vec<String>> = HashMap::new();
                let rows = stmt
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })
                    .map_err(|e| format!("Failed to iterate category clusters: {e}"))?;

                for (cat, disp) in rows.flatten() {
                    grouped.entry(cat).or_default().push(disp);
                }

                grouped
                    .into_iter()
                    .filter(|(_, members)| members.len() >= 3)
                    .collect()
            };

            for (cat, members) in cat_clusters {
                if (created as usize) >= MAX_ABSTRACTIONS_PER_CYCLE {
                    break;
                }
                let abs_name = format!("Домен: {}", category_label_ru(&cat));
                let anchor_uri = format!("dream://abstraction/domain/{cat}");
                if self.evidence_uri_exists(&anchor_uri)? {
                    continue;
                }

                let preview = members.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
                let mem_cnt = members.len() as u32;
                let abs_summary = format!(
                    "Обобщение категории «{}»: объединяет {} {} ({}).",
                    cat,
                    mem_cnt,
                    plural_ru(mem_cnt, "понятие", "понятия", "понятий"),
                    preview
                );

                self.upsert_concept(
                    &abs_name,
                    "abstraction",
                    Some(&abs_summary),
                    Some(TruthValue::new(0.82, 0.55)),
                )?;
                let _ = self.mark_web_explored(&abs_name, Some(&abs_summary));

                let mut linked_any = false;
                for (idx, member) in members.iter().take(3).enumerate() {
                    let uri = if idx == 0 {
                        anchor_uri.clone()
                    } else {
                        format!("dream://abstraction/domain/{cat}/member/{idx}")
                    };
                    if self
                        .assert_fact(FactAssertion {
                            subject: member.clone(),
                            subject_category: cat.clone(),
                            predicate: RelationPredicate::RelatedTo,
                            object: abs_name.clone(),
                            object_category: "abstraction".into(),
                            truth: TruthValue::new(0.82, 0.55),
                            source_kind: SourceKind::DreamAbstraction,
                            source_uri: uri,
                            excerpt: abs_summary.clone(),
                        })
                        .is_ok()
                    {
                        linked_any = true;
                    }
                }
                if linked_any {
                    created += 1;
                }
            }
        }

        Ok(created)
    }

    /// Discovers cross-domain 4096-bit HDC structural analogies (`cat_a != cat_b`,
    /// `similarity >= 0.535` or `>= 2` shared neighbor objects) and keystone bridge
    /// concepts directly connecting `>= 3` distinct non-telemetry knowledge spheres.
    fn dream_discover_insights(&mut self, now: &str) -> Result<u32, String> {
        struct ExploredConceptHdc {
            id: i64,
            canonical: String,
            display_name: String,
            category: String,
            hv: HyperVector,
        }

        struct CandidateInsight {
            kind: &'static str,
            title: String,
            body: String,
            confidence: f64,
            concept_a: String,
            concept_b: String,
            sort_score: f64,
        }

        // 1. Load up to 250 explored non-telemetry/non-abstraction concepts with 4096-bit HDC vectors.
        let explored_concepts: Vec<ExploredConceptHdc> = {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, canonical, display_name, category, hdc_composite, hdc_base
                     FROM concepts
                     WHERE explored_web = 1
                       AND LOWER(category) NOT IN ('telemetry', 'abstraction', 'measurement', 'metric', 'number')
                     ORDER BY salience DESC, confidence DESC, id ASC
                     LIMIT 250",
                )
                .map_err(|e| format!("Failed to load concepts for insight discovery: {e}"))?;

            let rows = stmt
                .query_map([], |row| {
                    let id: i64 = row.get(0)?;
                    let canonical: String = row.get(1)?;
                    let display_name: String = row.get(2)?;
                    let category: String = row.get(3)?;
                    let comp_bytes: Vec<u8> = row.get(4)?;
                    let base_bytes: Vec<u8> = row.get(5)?;
                    let hv = HyperVector::from_bytes(&comp_bytes)
                        .or_else(|| HyperVector::from_bytes(&base_bytes))
                        .unwrap_or_else(|| HyperVector::from_seed(&canonical));
                    Ok(ExploredConceptHdc {
                        id,
                        canonical,
                        display_name,
                        category,
                        hv,
                    })
                })
                .map_err(|e| format!("Failed to iterate insight concepts: {e}"))?;

            rows.flatten().collect()
        };

        // 2. Build outgoing non-abstraction neighbor map (for shared-neighbor analogy check)
        //    AND full cross-category neighborhood map (for keystone bridge discovery).
        let mut outgoing_objects: HashMap<i64, HashMap<i64, String>> = HashMap::new();
        let mut keystone_neighbors: HashMap<i64, (String, f64, HashSet<String>)> = HashMap::new();

        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT r.subject_id, s.display_name, s.category, s.salience,
                            r.object_id, o.display_name, o.category, o.salience
                     FROM relations r
                     JOIN concepts s ON s.id = r.subject_id
                     JOIN concepts o ON o.id = r.object_id
                     WHERE r.frequency >= 0.55
                       AND r.has_conflict = 0
                       AND LOWER(s.category) NOT IN ('telemetry', 'abstraction', 'measurement', 'metric', 'number')
                       AND LOWER(o.category) NOT IN ('telemetry', 'abstraction', 'measurement', 'metric', 'number')",
                )
                .map_err(|e| format!("Failed to query relations for insights: {e}"))?;

            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, f64>(3)?,
                        row.get::<_, i64>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, f64>(7)?,
                    ))
                })
                .map_err(|e| format!("Failed to iterate insight relations: {e}"))?;

            for (s_id, s_disp, s_cat, s_sal, o_id, o_disp, o_cat, o_sal) in rows.flatten() {
                outgoing_objects
                    .entry(s_id)
                    .or_default()
                    .insert(o_id, o_disp.clone());

                let s_cat_norm = s_cat.trim().to_lowercase();
                let o_cat_norm = o_cat.trim().to_lowercase();

                if !o_cat_norm.is_empty() {
                    keystone_neighbors
                        .entry(s_id)
                        .or_insert_with(|| (s_disp.clone(), s_sal, HashSet::new()))
                        .2
                        .insert(o_cat_norm.clone());
                }
                if !s_cat_norm.is_empty() {
                    keystone_neighbors
                        .entry(o_id)
                        .or_insert_with(|| (o_disp.clone(), o_sal, HashSet::new()))
                        .2
                        .insert(s_cat_norm);
                }
            }
        }

        // 3. Cross-Domain 4096-bit HDC Analogy Discovery.
        let mut analogy_candidates: Vec<CandidateInsight> = Vec::new();
        for i in 0..explored_concepts.len() {
            let a = &explored_concepts[i];
            let cat_a = a.category.trim().to_lowercase();
            let a_objs = outgoing_objects.get(&a.id);

            for b in explored_concepts.iter().skip(i + 1) {
                let cat_b = b.category.trim().to_lowercase();
                if cat_a == cat_b {
                    continue;
                }

                let sim = a.hv.similarity(&b.hv);
                let mut shared: Vec<String> = Vec::new();
                if let (Some(map_a), Some(map_b)) = (a_objs, outgoing_objects.get(&b.id)) {
                    for (&obj_id, obj_name) in map_a {
                        if obj_id != a.id && obj_id != b.id && map_b.contains_key(&obj_id) {
                            shared.push(obj_name.clone());
                        }
                    }
                    shared.sort();
                }

                if sim < CROSS_DOMAIN_HDC_THRESHOLD && shared.len() < 2 {
                    continue;
                }

                let (left, right) = if a.canonical <= b.canonical {
                    (a, b)
                } else {
                    (b, a)
                };

                let label_l = domain_label_ru(&left.category);
                let label_r = domain_label_ru(&right.category);
                let title = format!("Аналогия: «{}» ↔ «{}»", left.display_name, right.display_name);

                let (body, confidence) = if !shared.is_empty() {
                    let preview = shared.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
                    let conf = (0.58 + (sim - 0.50).max(0.0) * 3.0 + 0.06 * (shared.len() as f64))
                        .clamp(0.58, 0.94);
                    (
                        format!(
                            "Понятия из разных областей — «{}» ({}) и «{}» ({}) — показывают сходство {:.1}% в 4096-битной HDC-памяти и опираются на общие элементы: {}.",
                            left.display_name,
                            label_l,
                            right.display_name,
                            label_r,
                            sim * 100.0,
                            preview
                        ),
                        conf,
                    )
                } else {
                    let conf = (0.52 + (sim - 0.50).max(0.0) * 4.5).clamp(0.52, 0.90);
                    (
                        format!(
                            "Обнаружена междисциплинарная структурная аналогия между «{}» ({}) и «{}» ({}): сходство контекстных 4096-битных гипервекторов составляет {:.1}% (>4.5σ выше случайного фона).",
                            left.display_name,
                            label_l,
                            right.display_name,
                            label_r,
                            sim * 100.0
                        ),
                        conf,
                    )
                };

                let sort_score = sim + if shared.len() >= 2 { 0.25 } else { 0.0 };
                analogy_candidates.push(CandidateInsight {
                    kind: "analogy",
                    title,
                    body,
                    confidence,
                    concept_a: left.display_name.clone(),
                    concept_b: right.display_name.clone(),
                    sort_score,
                });
            }
        }

        analogy_candidates.sort_by(|a, b| {
            b.sort_score
                .total_cmp(&a.sort_score)
                .then_with(|| a.title.cmp(&b.title))
        });

        // 4. Keystone Bridge Discovery (concepts directly connecting >= 3 distinct categories).
        let mut keystone_candidates: Vec<CandidateInsight> = Vec::new();
        for (_cid, (disp, salience, cats)) in keystone_neighbors {
            if cats.len() < 3 {
                continue;
            }
            let mut sorted_cats: Vec<String> = cats.into_iter().collect();
            sorted_cats.sort();
            let mut sphere_labels: Vec<&'static str> = sorted_cats
                .iter()
                .map(|c| domain_label_ru(c))
                .collect();
            sphere_labels.sort_unstable();
            sphere_labels.dedup();
            if sphere_labels.len() < 3 {
                continue;
            }

            let joined = sphere_labels.join(", ");
            let sphere_cnt = sphere_labels.len() as u32;
            let spheres_phrase = plural_ru(
                sphere_cnt,
                "разную область знаний",
                "разные области знаний",
                "разных областей знаний",
            );
            let conf = (0.66 + 0.06 * (sphere_cnt as f64)).clamp(0.70, 0.95);
            keystone_candidates.push(CandidateInsight {
                kind: "keystone",
                title: format!("Ключевой мост: «{}»", disp),
                body: format!(
                    "Понятие «{}» напрямую связывает {} {}: {}. Через него формируется целостная картина между дисциплинами.",
                    disp,
                    sphere_cnt,
                    spheres_phrase,
                    joined
                ),
                confidence: conf,
                concept_a: disp,
                concept_b: sphere_labels.join(" · "),
                sort_score: (sphere_labels.len() as f64) + salience,
            });
        }

        keystone_candidates.sort_by(|a, b| {
            b.sort_score
                .total_cmp(&a.sort_score)
                .then_with(|| a.title.cmp(&b.title))
        });

        // 5. Persist up to `MAX_INSIGHTS_PER_CYCLE` (12) new insights, reserving slots
        //    so both analogies and keystone bridges surface cleanly.
        let mut inserted = 0u32;
        let max_keystones_initial = 4usize.min(MAX_INSIGHTS_PER_CYCLE);
        let max_analogies_initial = MAX_INSIGHTS_PER_CYCLE.saturating_sub(
            keystone_candidates.len().min(max_keystones_initial),
        );

        let mut leftover_analogies = Vec::new();
        let mut analogies_added = 0usize;
        for cand in analogy_candidates {
            if (inserted as usize) >= MAX_INSIGHTS_PER_CYCLE {
                break;
            }
            if analogies_added < max_analogies_initial {
                if self.insert_insight_if_new(
                    cand.kind,
                    &cand.title,
                    &cand.body,
                    cand.confidence,
                    &cand.concept_a,
                    &cand.concept_b,
                    now,
                )? {
                    inserted += 1;
                    analogies_added += 1;
                }
            } else {
                leftover_analogies.push(cand);
            }
        }

        for cand in keystone_candidates {
            if (inserted as usize) >= MAX_INSIGHTS_PER_CYCLE {
                break;
            }
            if self.insert_insight_if_new(
                cand.kind,
                &cand.title,
                &cand.body,
                cand.confidence,
                &cand.concept_a,
                &cand.concept_b,
                now,
            )? {
                inserted += 1;
            }
        }

        for cand in leftover_analogies {
            if (inserted as usize) >= MAX_INSIGHTS_PER_CYCLE {
                break;
            }
            if self.insert_insight_if_new(
                cand.kind,
                &cand.title,
                &cand.body,
                cand.confidence,
                &cand.concept_a,
                &cand.concept_b,
                now,
            )? {
                inserted += 1;
            }
        }

        Ok(inserted)
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_insight_if_new(
        &self,
        kind: &str,
        title: &str,
        body: &str,
        confidence: f64,
        concept_a: &str,
        concept_b: &str,
        now: &str,
    ) -> Result<bool, String> {
        let changed = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO insights (kind, title, body, confidence, concept_a, concept_b, timestamp)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![kind, title, body, confidence, concept_a, concept_b, now],
            )
            .map_err(|e| format!("Failed to persist insight '{title}': {e}"))?;
        Ok(changed > 0)
    }

    fn evidence_uri_exists(&self, source_uri: &str) -> Result<bool, String> {
        let found: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM evidence_log WHERE source_uri = ?1 LIMIT 1",
                params![source_uri],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("Failed to check abstraction provenance: {e}"))?;
        Ok(found.is_some())
    }
}

/// Sound syllogistic composition rules for NARS deduction chaining.
fn syllogism_chain(p1: RelationPredicate, p2: RelationPredicate) -> Option<RelationPredicate> {
    match (p1, p2) {
        (RelationPredicate::IsA, RelationPredicate::IsA) => Some(RelationPredicate::IsA),
        (RelationPredicate::PartOf, RelationPredicate::PartOf) => Some(RelationPredicate::PartOf),
        (RelationPredicate::Causes, RelationPredicate::Causes) => Some(RelationPredicate::Causes),
        (RelationPredicate::IsA, RelationPredicate::Uses) => Some(RelationPredicate::Uses),
        (RelationPredicate::IsA, RelationPredicate::RunsOn) => Some(RelationPredicate::RunsOn),
        (RelationPredicate::IsA, RelationPredicate::ConnectsTo) => {
            Some(RelationPredicate::ConnectsTo)
        }
        _ => None,
    }
}

fn extract_source_domain(uri: &str) -> Option<String> {
    let trimmed = uri.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    let host = host_port.split(':').next()?.trim().to_lowercase();
    if host.is_empty() || !host.contains('.') {
        return None;
    }
    Some(host)
}

fn category_label_ru(cat: &str) -> String {
    match cat.to_lowercase().as_str() {
        "hardware" => "Аппаратное обеспечение".to_string(),
        "software" => "Программное обеспечение".to_string(),
        "os" => "Операционные системы".to_string(),
        "protocol" => "Сетевые протоколы".to_string(),
        "network" => "Сети и связь".to_string(),
        "science" => "Наука".to_string(),
        "algorithm" => "Алгоритмы".to_string(),
        "ai" => "Искусственный интеллект".to_string(),
        "security" => "Безопасность".to_string(),
        "math" => "Математика".to_string(),
        "user_curiosity" => "Пользовательский интерес".to_string(),
        "host" | "system" => "Локальная система".to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use crate::graph::MuqaMind;
    use crate::nars::TruthValue;
    use crate::types::{FactAssertion, RelationPredicate, SourceKind};

    #[test]
    fn dream_cycle_prunes_noise_strengthens_verified_deduces_and_abstracts() {
        let mut mind = MuqaMind::open_in_memory().unwrap();

        // 1. Add a corroborated verified chain: Rust -> Системный язык -> Язык программирования
        for (src, uri) in [
            (SourceKind::WikipediaRu, "https://ru.wikipedia.org/wiki/Rust"),
            (SourceKind::WikipediaEn, "https://en.wikipedia.org/wiki/Rust"),
        ] {
            mind.assert_fact(FactAssertion {
                subject: "Rust".into(),
                subject_category: "software".into(),
                predicate: RelationPredicate::IsA,
                object: "Системный язык".into(),
                object_category: "concept".into(),
                truth: TruthValue::new(0.95, 0.72),
                source_kind: src,
                source_uri: uri.into(),
                excerpt: "Rust is a systems language".into(),
            })
            .unwrap();
        }
        mind.assert_fact(FactAssertion {
            subject: "Системный язык".into(),
            subject_category: "concept".into(),
            predicate: RelationPredicate::IsA,
            object: "Язык программирования".into(),
            object_category: "concept".into(),
            truth: TruthValue::new(0.96, 0.85),
            source_kind: SourceKind::TechnicalDoc,
            source_uri: "https://doc.example/syslang".into(),
            excerpt: "Systems languages are programming languages".into(),
        })
        .unwrap();

        // 2. Add 2 more concepts sharing `IsA -> Язык программирования` (total >= 3 after/with cluster)
        for lang in ["C++", "Zig", "Go"] {
            mind.assert_fact(FactAssertion {
                subject: lang.into(),
                subject_category: "software".into(),
                predicate: RelationPredicate::IsA,
                object: "Язык программирования".into(),
                object_category: "concept".into(),
                truth: TruthValue::new(0.92, 0.70),
                source_kind: SourceKind::WikipediaEn,
                source_uri: format!("https://en.wikipedia.org/wiki/{lang}"),
                excerpt: format!("{lang} is a programming language"),
            })
            .unwrap();
        }

        // 3. Add ultra-weak single-source noise edge eligible for pruning
        let noise_edge = mind
            .assert_fact(FactAssertion {
                subject: "ШумА".into(),
                subject_category: "general".into(),
                predicate: RelationPredicate::RelatedTo,
                object: "ШумБ".into(),
                object_category: "general".into(),
                truth: TruthValue::new(0.50, 0.12),
                source_kind: SourceKind::UserClaim,
                source_uri: "noise://1".into(),
                excerpt: "weak noise".into(),
            })
            .unwrap();
        // Force hebbian weight below threshold to simulate decayed noise
        mind.conn
            .execute(
                "UPDATE relations SET hebbian_weight = 0.25 WHERE id = ?1",
                rusqlite::params![noise_edge.id],
            )
            .unwrap();

        let report = mind.run_dream_cycle().unwrap();

        assert!(report.strengthened_links >= 1, "expected >=1 strengthened link");
        assert_eq!(report.pruned_noise, 1, "expected weak noise edge pruned");
        assert!(
            report.deduced_relations >= 1,
            "expected NARS deduction Rust -> Язык программирования"
        );
        assert!(
            report.abstractions_created >= 1,
            "expected category/IsA abstraction synthesis"
        );
        assert_eq!(mind.stats().dream_cycles, 1);

        // Verify deduced edge exists in graph
        let rust = mind.load_concept_by_canonical("rust").unwrap();
        let edges = mind.load_edges_for_concept(rust.id);
        assert!(
            edges.iter().any(|e| {
                e.predicate == RelationPredicate::IsA
                    && e.object_name == "Язык программирования"
            }),
            "deduced relation Rust IsA Язык программирования missing!"
        );

        // Second dream cycle should remain bounded and not infinitely re-deduce identical chains
        let report2 = mind.run_dream_cycle().unwrap();
        assert_eq!(report2.pruned_noise, 0);
        assert_eq!(mind.stats().dream_cycles, 2);
    }

    #[test]
    fn dream_cycle_on_empty_mind_succeeds_cleanly() {
        let mut mind = MuqaMind::open_in_memory().unwrap();
        let report = mind.run_dream_cycle().unwrap();
        assert_eq!(report.pruned_noise, 0);
        assert_eq!(report.strengthened_links, 0);
        assert_eq!(report.deduced_relations, 0);
        assert_eq!(report.abstractions_created, 0);
        assert_eq!(report.open_conflicts, 0);
        assert_eq!(mind.stats().dream_cycles, 1);
    }

    #[test]
    fn dream_cycle_excludes_telemetry_and_concept_from_domain_abstractions() {
        let mut mind = MuqaMind::open_in_memory().unwrap();

        for name in ["CPU 45%", "RAM 16 GB", "Disk 512 GB", "Temp 60C"] {
            mind.upsert_concept(name, "telemetry", None, None).unwrap();
        }
        for name in ["Идея 1", "Идея 2", "Идея 3", "Идея 4"] {
            mind.upsert_concept(name, "concept", None, None).unwrap();
        }
        for name in ["TLS 1.3", "AES-256", "Ed25519"] {
            mind.upsert_concept(name, "security", None, None).unwrap();
        }

        let report = mind.run_dream_cycle().unwrap();
        assert_eq!(report.abstractions_created, 1);
        assert!(mind
            .load_concept_by_canonical("домен: безопасность")
            .is_some());
        assert!(mind
            .load_concept_by_canonical("домен: telemetry")
            .is_none());
        assert!(mind.load_concept_by_canonical("домен: concept").is_none());
    }

    #[test]
    fn dream_cycle_runs_nars_induction_and_source_trust_meta_learning() {
        let mut mind = MuqaMind::open_in_memory().unwrap();

        // Strong corroborated facts on Rust:
        // Rust --IsA--> Системный язык (high conf via 2 sources)
        // Rust --Uses--> LLVM (high conf via 2 sources)
        // => NARS induction derives cautious `Системный язык --Uses--> LLVM` (c >= 0.35)!
        for (src, uri) in [
            (
                SourceKind::WikipediaRu,
                "https://ru.wikipedia.org/wiki/Rust",
            ),
            (
                SourceKind::Wikidata,
                "https://www.wikidata.org/wiki/Q575650",
            ),
        ] {
            mind.assert_fact(FactAssertion {
                subject: "Rust".into(),
                subject_category: "software".into(),
                predicate: RelationPredicate::IsA,
                object: "Системный язык".into(),
                object_category: "software".into(),
                truth: TruthValue::new(0.95, 0.80),
                source_kind: src,
                source_uri: uri.into(),
                excerpt: "Rust is a systems language".into(),
            })
            .unwrap();
        }
        for (src, uri) in [
            (
                SourceKind::WikipediaEn,
                "https://en.wikipedia.org/wiki/Rust_(programming_language)",
            ),
            (
                SourceKind::OpenAlex,
                "https://api.openalex.org/works/W12345",
            ),
        ] {
            mind.assert_fact(FactAssertion {
                subject: "Rust".into(),
                subject_category: "software".into(),
                predicate: RelationPredicate::Uses,
                object: "LLVM".into(),
                object_category: "software".into(),
                truth: TruthValue::new(0.94, 0.80),
                source_kind: src,
                source_uri: uri.into(),
                excerpt: "Rust compiles via LLVM".into(),
            })
            .unwrap();
        }

        // Add extra verified hits for api.openalex.org so it dominates trust ranking
        mind.assert_fact(FactAssertion {
            subject: "LLVM".into(),
            subject_category: "software".into(),
            predicate: RelationPredicate::IsA,
            object: "Компиляторная инфраструктура".into(),
            object_category: "software".into(),
            truth: TruthValue::new(0.96, 0.86),
            source_kind: SourceKind::OpenAlex,
            source_uri: "https://api.openalex.org/works/W99999".into(),
            excerpt: "LLVM compiler infrastructure".into(),
        })
        .unwrap();

        // Add a conflicting domain so source_trust distinguishes reliable vs noisy sources
        mind.assert_fact(FactAssertion {
            subject: "HTTP/3".into(),
            subject_category: "network".into(),
            predicate: RelationPredicate::Uses,
            object: "TCP".into(),
            object_category: "network".into(),
            truth: TruthValue::new(0.92, 0.65),
            source_kind: SourceKind::TechnicalDoc,
            source_uri: "https://noisy.blog.example/post/1".into(),
            excerpt: "HTTP/3 uses TCP".into(),
        })
        .unwrap();
        mind.assert_fact(FactAssertion {
            subject: "HTTP/3".into(),
            subject_category: "network".into(),
            predicate: RelationPredicate::Uses,
            object: "TCP".into(),
            object_category: "network".into(),
            truth: TruthValue::new(0.05, 0.88),
            source_kind: SourceKind::RfcStandard,
            source_uri: "https://datatracker.ietf.org/doc/html/rfc9114".into(),
            excerpt: "HTTP/3 uses QUIC".into(),
        })
        .unwrap();

        let report = mind.run_dream_cycle().unwrap();

        // Verify NARS induction produced `Системный язык --Uses--> LLVM`
        assert!(report.deduced_relations >= 1);
        let syslang = mind
            .load_concept_by_canonical("системный язык")
            .expect("concept 'системный язык' missing");
        let edges = mind.load_edges_for_concept(syslang.id);
        let induced_edge = edges.iter().find(|e| {
            e.subject_id == syslang.id
                && e.predicate == RelationPredicate::Uses
                && e.object_name == "LLVM"
        });
        assert!(
            induced_edge.is_some(),
            "expected NARS induction edge `Системный язык --Uses--> LLVM`, got {edges:?}"
        );
        assert!(induced_edge.unwrap().truth.confidence >= 0.35);

        // Verify empirical source_trust table populated & reliable domain outranks noisy domain
        let trust = mind.source_trust_scores();
        assert!(!trust.is_empty());
        let openalex = trust
            .iter()
            .find(|(d, _, _, _)| d == "api.openalex.org")
            .expect("api.openalex.org missing from source_trust");
        let noisy = trust
            .iter()
            .find(|(d, _, _, _)| d == "noisy.blog.example")
            .expect("noisy.blog.example missing from source_trust");
        assert!(openalex.1 >= 2 && openalex.2 == 0);
        assert!(noisy.2 >= 1);
        assert!(
            openalex.3 > noisy.3,
            "trusted domain ({}) should outscore conflicting domain ({})",
            openalex.3,
            noisy.3
        );
        assert!(
            report.summary.contains("Наиболее надёжный источник: api.openalex.org"),
            "expected top trusted source in dream summary: {}",
            report.summary
        );
    }

    #[test]
    fn dream_cycle_discovers_cross_domain_hdc_analogies_and_keystone_bridges() {
        let mut mind = MuqaMind::open_in_memory().unwrap();

        // Two concepts in DIFFERENT categories ("science" vs "network") sharing 2 common
        // neighbor objects ("Энтропия", "Шеннон") -> high HDC similarity AND >=2 shared neighbors!
        for (subj, cat) in [("Термодинамика", "science"), ("Сжатие трафика", "network")] {
            for (obj, uri_suffix) in [("Энтропия", "ent"), ("Кодирование Шеннона", "shan")] {
                mind.assert_fact(FactAssertion {
                    subject: subj.into(),
                    subject_category: cat.into(),
                    predicate: RelationPredicate::Uses,
                    object: obj.into(),
                    object_category: "math".into(),
                    truth: TruthValue::new(0.92, 0.80),
                    source_kind: SourceKind::WikipediaRu,
                    source_uri: format!("https://ru.wikipedia.org/wiki/{subj}_{uri_suffix}"),
                    excerpt: "Shared mathematical foundation".into(),
                })
                .unwrap();
            }
            mind.mark_web_explored(subj, Some("Изученная область")).unwrap();
        }

        // Keystone concept "Криптография" directly linking 3 distinct spheres:
        // math ("Теория чисел"), security ("TLS 1.3"), hardware ("TPM-модуль")
        mind.assert_fact(FactAssertion {
            subject: "Криптография".into(),
            subject_category: "security".into(),
            predicate: RelationPredicate::Uses,
            object: "Теория чисел".into(),
            object_category: "math".into(),
            truth: TruthValue::new(0.95, 0.85),
            source_kind: SourceKind::WikipediaRu,
            source_uri: "https://ru.wikipedia.org/wiki/Криптография".into(),
            excerpt: "Uses number theory".into(),
        })
        .unwrap();
        mind.assert_fact(FactAssertion {
            subject: "Криптография".into(),
            subject_category: "security".into(),
            predicate: RelationPredicate::RunsOn,
            object: "TPM-модуль".into(),
            object_category: "hardware".into(),
            truth: TruthValue::new(0.90, 0.80),
            source_kind: SourceKind::TechnicalDoc,
            source_uri: "https://trustedcomputinggroup.org/tpm".into(),
            excerpt: "Accelerated by TPM hardware".into(),
        })
        .unwrap();
        mind.assert_fact(FactAssertion {
            subject: "Криптография".into(),
            subject_category: "security".into(),
            predicate: RelationPredicate::ConnectsTo,
            object: "HTTP/3".into(),
            object_category: "protocol".into(),
            truth: TruthValue::new(0.92, 0.82),
            source_kind: SourceKind::RfcStandard,
            source_uri: "https://datatracker.ietf.org/doc/html/rfc9001".into(),
            excerpt: "Secures QUIC/HTTP3".into(),
        })
        .unwrap();
        mind.mark_web_explored("Криптография", Some("Наука о защите информации"))
            .unwrap();

        let report = mind.run_dream_cycle().unwrap();
        assert!(
            report.summary.contains("Открыто") && report.summary.contains("инсайт"),
            "expected new insights mention in dream summary: {}",
            report.summary
        );

        let digest = mind.build_digest(None);
        assert!(
            digest
                .insights
                .iter()
                .any(|i| i.kind == "analogy"
                    && i.title.contains("Термодинамика")
                    && i.title.contains("Сжатие трафика")),
            "expected cross-domain analogy insight, got: {:?}",
            digest.insights
        );
        let keystone = digest
            .insights
            .iter()
            .find(|i| i.kind == "keystone" && i.title.contains("Криптография"))
            .expect("expected keystone bridge insight for Криптография");
        assert!(
            keystone.body.contains("3 разные области знаний"),
            "expected proper Russian pluralization in keystone body: {}",
            keystone.body
        );
    }
}
