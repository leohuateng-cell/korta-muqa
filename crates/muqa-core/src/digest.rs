//! Plain-Russian full-database Knowledge Digest generator (`MuqaMind::build_digest`).
//!
//! Aggregates the ENTIRE SQLite cognitive database (not bounded to UI graph slices)
//! into human-friendly Russian domain summaries, self-deduced NARS conclusions,
//! emergent insights, live experiment logs, open disputes, and source trust rankings.

use std::collections::HashMap;

use crate::graph::MuqaMind;
use crate::nars::TruthStatus;
use crate::types::{
    domain_label_ru, plural_ru, DomainDigest, ExperimentRecord, InsightItem, KnowledgeDigest,
    RelationPredicate,
};

#[derive(Default)]
struct DomainAccumulator {
    concept_count: u32,
    verified_count: u32,
    candidates: Vec<(bool, f64, f64, u32, String)>, // (explored_web, salience, conf, obs, display_name)
    facts: Vec<(bool, u32, f64, String)>,           // (is_verified, ev_count, conf, formatted_fact)
}

impl MuqaMind {
    /// Builds a complete, plain-Russian `KnowledgeDigest` aggregating every concept,
    /// relation, NARS inference, insight, experiment, dispute, and source trust score
    /// across the entire SQLite mind database.
    pub fn build_digest(&self, active_mission: Option<&str>) -> KnowledgeDigest {
        let total_concepts: u32 = self
            .conn
            .query_row("SELECT COUNT(*) FROM concepts", [], |r| r.get(0))
            .unwrap_or(0);
        let total_relations: u32 = self
            .conn
            .query_row("SELECT COUNT(*) FROM relations", [], |r| r.get(0))
            .unwrap_or(0);
        let total_verified: u32 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM relations WHERE status = 'VerifiedFact'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let total_inferred: u32 = self
            .conn
            .query_row(
                "SELECT COUNT(DISTINCT relation_id) FROM evidence_log WHERE source_kind = 'InferenceNars'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let total_insights: u32 = self
            .conn
            .query_row("SELECT COUNT(*) FROM insights", [], |r| r.get(0))
            .unwrap_or(0);
        let total_experiments: u32 = self
            .conn
            .query_row("SELECT COUNT(*) FROM experiments_log", [], |r| r.get(0))
            .unwrap_or(0);

        let mission_clean = active_mission
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        // 1. Aggregate ALL non-telemetry / non-abstraction concepts into semantic domains.
        let mut buckets: HashMap<String, DomainAccumulator> = HashMap::new();
        let mut concept_domain: HashMap<i64, String> = HashMap::new();

        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT id, display_name, category, confidence, observation_count, salience, explored_web
             FROM concepts",
        ) {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, f64>(3)?,
                    row.get::<_, u32>(4)?,
                    row.get::<_, f64>(5)?,
                    row.get::<_, i64>(6)? != 0,
                ))
            }) {
                for (id, display_name, category, conf, obs, salience, explored) in rows.flatten() {
                    let cat_norm = normalize_domain_bucket(&category);
                    if is_excluded_digest_category(&cat_norm) {
                        continue;
                    }
                    concept_domain.insert(id, cat_norm.clone());
                    let acc = buckets.entry(cat_norm).or_default();
                    acc.concept_count = acc.concept_count.saturating_add(1);
                    acc.candidates
                        .push((explored, salience, conf, obs, display_name));
                }
            }
        }

        // 2. Attach proven facts across ALL relations in the database to their subject's domain.
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT r.subject_id, s.display_name, r.predicate, o.display_name,
                    r.frequency, r.confidence, r.status, r.evidence_count
             FROM relations r
             JOIN concepts s ON s.id = r.subject_id
             JOIN concepts o ON o.id = r.object_id
             WHERE r.has_conflict = 0
               AND r.frequency >= 0.55
               AND LOWER(o.category) NOT IN ('abstraction', 'telemetry')",
        ) {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, f64>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, u32>(7)?,
                ))
            }) {
                for (subj_id, subj_name, pred_str, obj_name, conf, status_str, ev_count) in
                    rows.flatten()
                {
                    let Some(domain_key) = concept_domain.get(&subj_id) else {
                        continue;
                    };
                    let status = TruthStatus::from_str_lossy(&status_str);
                    if !matches!(status, TruthStatus::VerifiedFact | TruthStatus::StrongBelief) {
                        continue;
                    }
                    let pred = RelationPredicate::from_str_lossy(&pred_str);
                    if pred == RelationPredicate::Contradicts {
                        continue;
                    }

                    if let Some(acc) = buckets.get_mut(domain_key) {
                        let is_verified = status == TruthStatus::VerifiedFact;
                        if is_verified {
                            acc.verified_count = acc.verified_count.saturating_add(1);
                        }
                        let formatted = format_plain_fact_ru(&subj_name, pred, &obj_name, ev_count);
                        acc.facts.push((is_verified, ev_count, conf, formatted));
                    }
                }
            }
        }

        // 3. Finalize sorted `DomainDigest` entries.
        let mut domains: Vec<DomainDigest> = buckets
            .into_iter()
            .map(|(category, mut acc)| {
                acc.candidates.sort_by(|a, b| {
                    b.0.cmp(&a.0)
                        .then_with(|| b.1.total_cmp(&a.1))
                        .then_with(|| b.2.total_cmp(&a.2))
                        .then_with(|| b.3.cmp(&a.3))
                        .then_with(|| a.4.cmp(&b.4))
                });
                let top_concepts: Vec<String> = acc
                    .candidates
                    .into_iter()
                    .take(8)
                    .map(|(_, _, _, _, name)| name)
                    .collect();

                acc.facts.sort_by(|a, b| {
                    b.0.cmp(&a.0)
                        .then_with(|| b.1.cmp(&a.1))
                        .then_with(|| b.2.total_cmp(&a.2))
                        .then_with(|| a.3.cmp(&b.3))
                });
                let key_facts: Vec<String> = acc
                    .facts
                    .into_iter()
                    .take(5)
                    .map(|(_, _, _, text)| text)
                    .collect();

                let label_ru = domain_label_ru(&category).to_string();
                let preview = top_concepts
                    .iter()
                    .take(4)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ");

                let concepts_word =
                    plural_ru(acc.concept_count, "понятие", "понятия", "понятий");
                let facts_word = plural_ru(acc.verified_count, "факт", "факта", "фактов");

                let plain_summary = if acc.verified_count > 0 && !preview.is_empty() {
                    format!(
                        "Изучено {} {} и подтверждено {} {}; ключевые темы: {}.",
                        acc.concept_count, concepts_word, acc.verified_count, facts_word, preview
                    )
                } else if !preview.is_empty() {
                    format!(
                        "Собрано {} {} (включая {}), продолжается перекрёстная проверка фактов.",
                        acc.concept_count, concepts_word, preview
                    )
                } else {
                    format!(
                        "Собрано {} {} в этой области.",
                        acc.concept_count, concepts_word
                    )
                };

                DomainDigest {
                    category,
                    label_ru,
                    concept_count: acc.concept_count,
                    verified_count: acc.verified_count,
                    top_concepts,
                    key_facts,
                    plain_summary,
                }
            })
            .collect();

        domains.sort_by(|a, b| {
            b.verified_count
                .cmp(&a.verified_count)
                .then_with(|| b.concept_count.cmp(&a.concept_count))
                .then_with(|| a.category.cmp(&b.category))
        });

        // 4. Top 15 self-deduced NARS conclusions (`source_kind = 'InferenceNars'`).
        let own_conclusions = self.load_own_nars_conclusions(15);

        // 5. Latest 20 emergent insights.
        let insights = self.load_recent_insights(20);

        // 6. Latest 20 autonomous experiments.
        let recent_experiments = self.load_recent_experiments(20);

        // 7. Top 10 open disputes in plain Russian.
        let open_disputes = self.load_open_disputes_plain(10);

        // 8. Trusted external domains from `source_trust`.
        let trusted_sources: Vec<(String, f64, u32)> = self
            .source_trust_scores()
            .into_iter()
            .take(15)
            .map(|(domain, ver, conf, score)| (domain, score, ver.saturating_add(conf)))
            .collect();

        // 9. Plain-Russian executive headline.
        let headline = if total_concepts == 0 {
            "Память KORTA-MUQA пока пуста (Tabula Rasa) — запустите сканирование ПК или автономное исследование.".to_string()
        } else {
            let mission_part = match &mission_clean {
                Some(m) => format!(" Активный фокус миссии: «{m}»."),
                None => String::new(),
            };
            let dom_cnt = domains.len() as u32;
            format!(
                "KORTA-MUQA изучил {} {} и подтвердил {} {} в {} {}; самостоятельно вывел {} {}, нашёл {} {} и провёл {} {}.{}",
                total_concepts,
                plural_ru(total_concepts, "понятие", "понятия", "понятий"),
                total_verified,
                plural_ru(total_verified, "факт", "факта", "фактов"),
                dom_cnt,
                plural_ru(dom_cnt, "области", "областях", "областях"),
                total_inferred,
                plural_ru(total_inferred, "заключение", "заключения", "заключений"),
                total_insights,
                plural_ru(total_insights, "инсайт", "инсайта", "инсайтов"),
                total_experiments,
                plural_ru(total_experiments, "эксперимент", "эксперимента", "экспериментов"),
                mission_part
            )
        };

        KnowledgeDigest {
            headline,
            total_concepts,
            total_relations,
            total_verified,
            total_inferred,
            total_insights,
            total_experiments,
            active_mission: mission_clean,
            domains,
            own_conclusions,
            insights,
            recent_experiments,
            open_disputes,
            trusted_sources,
        }
    }

    fn load_own_nars_conclusions(&self, limit: usize) -> Vec<String> {
        let mut stmt = match self.conn.prepare(
            "SELECT DISTINCT s.display_name, r.predicate, o.display_name, r.confidence, r.id
             FROM relations r
             JOIN evidence_log el ON el.relation_id = r.id
             JOIN concepts s ON s.id = r.subject_id
             JOIN concepts o ON o.id = r.object_id
             WHERE el.source_kind = 'InferenceNars'
               AND r.has_conflict = 0
               AND r.frequency >= 0.55
               AND LOWER(s.category) != 'abstraction'
               AND LOWER(o.category) != 'abstraction'
             ORDER BY r.confidence DESC, r.evidence_count DESC, r.id DESC
             LIMIT ?1",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let rows = match stmt.query_map(rusqlite::params![limit as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, f64>(3)?,
            ))
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };

        rows.flatten()
            .map(|(subj, pred_str, obj, conf)| {
                let pred = RelationPredicate::from_str_lossy(&pred_str);
                format!(
                    "«{}» {} «{}» (выведено самостоятельно, уверенность {:.0}%).",
                    subj,
                    plain_predicate_ru(pred),
                    obj,
                    conf * 100.0
                )
            })
            .collect()
    }

    fn load_recent_insights(&self, limit: usize) -> Vec<InsightItem> {
        let mut stmt = match self.conn.prepare(
            "SELECT id, kind, title, body, confidence, concept_a, concept_b, timestamp
             FROM insights
             ORDER BY id DESC
             LIMIT ?1",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let rows = match stmt.query_map(rusqlite::params![limit as i64], |row| {
            Ok(InsightItem {
                id: row.get(0)?,
                kind: row.get(1)?,
                title: row.get(2)?,
                body: row.get(3)?,
                confidence: row.get(4)?,
                concept_a: row.get(5)?,
                concept_b: row.get(6)?,
                timestamp: row.get(7)?,
            })
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };

        rows.flatten().collect()
    }

    fn load_recent_experiments(&self, limit: usize) -> Vec<ExperimentRecord> {
        let mut stmt = match self.conn.prepare(
            "SELECT id, kind, target, verdict, verified, detail, timestamp
             FROM experiments_log
             ORDER BY id DESC
             LIMIT ?1",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let rows = match stmt.query_map(rusqlite::params![limit as i64], |row| {
            let ver_i: i64 = row.get(4)?;
            Ok(ExperimentRecord {
                id: row.get(0)?,
                kind: row.get(1)?,
                target: row.get(2)?,
                verdict: row.get(3)?,
                verified: ver_i != 0,
                detail: row.get(5)?,
                timestamp: row.get(6)?,
            })
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };

        rows.flatten().collect()
    }

    fn load_open_disputes_plain(&self, limit: usize) -> Vec<String> {
        let mut stmt = match self.conn.prepare(
            "SELECT s.display_name, r.predicate, o.display_name, r.conflict_note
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

        let rows = match stmt.query_map(rusqlite::params![limit as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };

        rows.flatten()
            .map(|(subj, pred_str, obj, note)| {
                let pred = RelationPredicate::from_str_lossy(&pred_str);
                let detail = note
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "источники расходятся во мнениях".to_string());
                format!(
                    "Спор по утверждению «{}» {} «{}»: {}",
                    subj,
                    plain_predicate_ru(pred),
                    obj,
                    detail
                )
            })
            .collect()
    }
}

fn normalize_domain_bucket(category: &str) -> String {
    match category.trim().to_lowercase().as_str() {
        "" | "general" | "unknown" => "concept".to_string(),
        "algorithm" => "math".to_string(),
        "system" => "host".to_string(),
        other => other.to_string(),
    }
}

fn is_excluded_digest_category(cat: &str) -> bool {
    matches!(
        cat,
        "telemetry" | "abstraction" | "measurement" | "metric" | "number"
    )
}

fn plain_predicate_ru(pred: RelationPredicate) -> &'static str {
    match pred {
        RelationPredicate::IsA => "— это",
        RelationPredicate::PartOf => "входит в состав",
        RelationPredicate::Uses => "использует",
        RelationPredicate::Causes => "вызывает",
        RelationPredicate::ConnectsTo => "связан с",
        RelationPredicate::RunsOn => "работает на",
        RelationPredicate::MeasuredAs => "измерено как",
        RelationPredicate::RelatedTo => "связано с",
        RelationPredicate::Contradicts => "противоречит",
    }
}

fn format_sources_ru(count: u32) -> String {
    let mod10 = count % 10;
    let mod100 = count % 100;
    let word = if mod10 == 1 && mod100 != 11 {
        "источнике"
    } else {
        "источниках"
    };
    format!("проверено в {count} {word}")
}

fn format_plain_fact_ru(
    subject: &str,
    predicate: RelationPredicate,
    object: &str,
    evidence_count: u32,
) -> String {
    format!(
        "«{}» {} «{}» ({})",
        subject,
        plain_predicate_ru(predicate),
        object,
        format_sources_ru(evidence_count.max(1))
    )
}

#[cfg(test)]
mod tests {
    use crate::graph::MuqaMind;
    use crate::nars::TruthValue;
    use crate::types::{FactAssertion, RelationPredicate, SourceKind};

    #[test]
    fn build_digest_aggregates_domains_conclusions_insights_experiments_disputes_and_trust() {
        let mut mind = MuqaMind::open_in_memory().unwrap();

        // Add verified facts across multiple domains
        for (src, uri) in [
            (SourceKind::WikipediaRu, "https://ru.wikipedia.org/wiki/QUIC"),
            (SourceKind::RfcStandard, "https://datatracker.ietf.org/doc/html/rfc9000"),
        ] {
            mind.assert_fact(FactAssertion {
                subject: "QUIC".into(),
                subject_category: "protocol".into(),
                predicate: RelationPredicate::Uses,
                object: "UDP".into(),
                object_category: "protocol".into(),
                truth: TruthValue::new(0.96, 0.80),
                source_kind: src,
                source_uri: uri.into(),
                excerpt: "QUIC runs over UDP".into(),
            })
            .unwrap();
        }
        mind.assert_fact(FactAssertion {
            subject: "HTTP/3".into(),
            subject_category: "protocol".into(),
            predicate: RelationPredicate::IsA,
            object: "QUIC".into(),
            object_category: "protocol".into(),
            truth: TruthValue::new(0.92, 0.80),
            source_kind: SourceKind::RfcStandard,
            source_uri: "https://datatracker.ietf.org/doc/html/rfc9114".into(),
            excerpt: "HTTP/3 maps onto QUIC".into(),
        })
        .unwrap();

        // Add a contested dispute
        mind.assert_fact(FactAssertion {
            subject: "TLS 1.3".into(),
            subject_category: "security".into(),
            predicate: RelationPredicate::Uses,
            object: "MD5".into(),
            object_category: "security".into(),
            truth: TruthValue::new(0.90, 0.65),
            source_kind: SourceKind::UserClaim,
            source_uri: "user://bad".into(),
            excerpt: "Claim TLS 1.3 uses MD5".into(),
        })
        .unwrap();
        mind.assert_fact(FactAssertion {
            subject: "TLS 1.3".into(),
            subject_category: "security".into(),
            predicate: RelationPredicate::Uses,
            object: "MD5".into(),
            object_category: "security".into(),
            truth: TruthValue::new(0.05, 0.90),
            source_kind: SourceKind::RfcStandard,
            source_uri: "https://datatracker.ietf.org/doc/html/rfc8446".into(),
            excerpt: "TLS 1.3 forbids MD5".into(),
        })
        .unwrap();

        // Telemetry concept must NOT appear as a digest domain
        mind.upsert_concept("CPU 52%", "telemetry", None, None).unwrap();

        // Record a live experiment
        mind.record_experiment(
            "tls_probe",
            "ietf.org",
            "TLS 1.3 активен",
            true,
            "Рукопожатие за 24 мс",
        )
        .unwrap();

        // Run Dream Cycle to produce self-deduced NARS conclusion (HTTP/3 Uses UDP) + source_trust
        let _ = mind.run_dream_cycle().unwrap();

        let digest = mind.build_digest(Some("Сетевые протоколы"));
        assert_eq!(digest.active_mission.as_deref(), Some("Сетевые протоколы"));
        assert!(digest.headline.contains("Сетевые протоколы"));
        assert!(digest.total_concepts >= 5);
        assert!(digest.total_verified >= 1);
        assert!(digest.total_inferred >= 1);
        assert_eq!(digest.total_experiments, 1);

        // Domain digest checks
        assert!(digest.domains.iter().all(|d| d.category != "telemetry"));
        let proto = digest
            .domains
            .iter()
            .find(|d| d.category == "protocol")
            .expect("protocol domain missing");
        assert_eq!(proto.label_ru, "Протоколы и связь");
        assert!(!proto.key_facts.is_empty());
        assert!(proto.key_facts[0].contains("проверено в"));

        // Own NARS conclusion, experiment, dispute, and trusted source populated
        assert!(
            digest
                .own_conclusions
                .iter()
                .any(|c| c.contains("HTTP/3") && c.contains("UDP")),
            "missing self-deduced HTTP/3 -> UDP conclusion: {:?}",
            digest.own_conclusions
        );
        assert_eq!(digest.recent_experiments.len(), 1);
        assert!(digest.recent_experiments[0].verified);
        assert!(!digest.open_disputes.is_empty());
        assert!(digest
            .trusted_sources
            .iter()
            .any(|(d, _, _)| d == "datatracker.ietf.org" || d == "ru.wikipedia.org"));
    }
}
