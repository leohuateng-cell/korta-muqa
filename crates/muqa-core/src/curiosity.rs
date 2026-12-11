//! Active Inference epistemic uncertainty & domain-diverse curiosity scheduler.
//!
//! Ranks concepts by expected information gain:
//! 1. **Highest priority**: Concepts participating in unresolved `ContestedConflict` edges
//!    (NEVER demoted by diversity penalties).
//! 2. **High priority**: Unexplored concepts (`!explored_web`) with accurate provenance
//!    distinction (local PC sensor discoveries vs web-linked discoveries).
//! 3. **Corroboration priority**: Explored concepts relying on single-source unverified
//!    hypotheses needing independent cross-checking.
//!
//! Applies greedy category-diversity re-ranking so autonomous exploration spreads
//! smoothly across Hardware, Networking, Protocols, Science, Math, AI, Software, and OS.

use std::collections::{HashMap, HashSet};

use crate::graph::MuqaMind;
use crate::nars::TruthStatus;
use crate::types::{domain_label_ru, normalize_concept_key, CuriosityTarget};

/// Diversity penalty applied per already-selected target in the same category.
const CATEGORY_REPEAT_PENALTY: f64 = 0.22;

/// Priority boost applied when a concept matches active mission focus keywords.
const MISSION_FOCUS_BOOST: f64 = 0.95;

/// Gentle priority damping for non-matching concepts while a mission focus is active.
const MISSION_OFF_FOCUS_PENALTY: f64 = 0.15;

#[derive(Default)]
struct IncidentProfile {
    degree: u32,
    conflict_edges: u32,
    single_source_unverified: u32,
    min_confidence: f64,
    has_edges: bool,
}

impl MuqaMind {
    /// Selects up to `limit` diverse concepts with highest Active Inference epistemic
    /// value, explaining in Russian why each target warrants autonomous investigation.
    pub fn next_curiosity_targets(&self, limit: usize) -> Vec<CuriosityTarget> {
        self.next_diverse_curiosity_targets(limit, &HashSet::new())
    }

    /// Selects up to `limit` category-diversified curiosity targets while excluding
    /// any canonical keys listed in `exclude_canonicals` (enabling parallel workers
    /// to claim disjoint non-overlapping exploration topics).
    pub fn next_diverse_curiosity_targets(
        &self,
        limit: usize,
        exclude_canonicals: &HashSet<String>,
    ) -> Vec<CuriosityTarget> {
        self.next_diverse_curiosity_targets_with_mission(limit, exclude_canonicals, &[])
    }

    /// Selects up to `limit` category-diversified curiosity targets with optional
    /// user mission focus steering (`mission_keywords`) and parallel worker exclusions.
    ///
    /// - Filters out calendar-year junk concepts (e.g. `"1949 год в науке"`, `"2020 in science"`).
    /// - When `mission_keywords` is non-empty, concepts matching any keyword in their
    ///   canonical key, display name, category, or Russian domain label receive a `+0.95`
    ///   focus boost while off-focus non-conflict concepts receive a gentle `-0.15` nudge.
    pub fn next_diverse_curiosity_targets_with_mission(
        &self,
        limit: usize,
        exclude_canonicals: &HashSet<String>,
        mission_keywords: &[String],
    ) -> Vec<CuriosityTarget> {
        if limit == 0 {
            return Vec::new();
        }

        let excluded: HashSet<String> = exclude_canonicals
            .iter()
            .map(|s| normalize_concept_key(s))
            .filter(|s| !s.is_empty())
            .collect();

        let expanded_keywords = expand_mission_keywords(mission_keywords);
        let has_mission = !expanded_keywords.is_empty();

        // Determine which concepts actually originated from local PC telemetry sensors.
        let mut host_discovered: HashSet<i64> = HashSet::new();
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT DISTINCT r.subject_id, r.object_id
             FROM relations r
             JOIN evidence_log el ON el.relation_id = r.id
             WHERE el.source_kind = 'DirectHostSensor'
                OR el.source_uri LIKE 'host://%'
                OR el.source_uri LIKE 'local://%'",
        ) {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            }) {
                for (s_id, o_id) in rows.flatten() {
                    host_discovered.insert(s_id);
                    host_discovered.insert(o_id);
                }
            }
        }

        let mut profiles: HashMap<i64, IncidentProfile> = HashMap::new();
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT subject_id, object_id, confidence, status, evidence_count, has_conflict
             FROM relations",
        ) {
            if let Ok(rows) = stmt.query_map([], |row| {
                let s_id: i64 = row.get(0)?;
                let o_id: i64 = row.get(1)?;
                let conf: f64 = row.get(2)?;
                let status: String = row.get(3)?;
                let ev: u32 = row.get(4)?;
                let hc: i64 = row.get(5)?;
                Ok((s_id, o_id, conf, status, ev, hc != 0))
            }) {
                for (s_id, o_id, conf, status_str, ev, hc) in rows.flatten() {
                    let st = TruthStatus::from_str_lossy(&status_str);
                    let is_conflict = hc || st == TruthStatus::ContestedConflict;
                    let is_single_unverified =
                        ev <= 1 && st != TruthStatus::VerifiedFact && st != TruthStatus::Refuted;

                    for cid in [s_id, o_id] {
                        let p = profiles.entry(cid).or_insert_with(|| IncidentProfile {
                            min_confidence: 1.0,
                            ..Default::default()
                        });
                        p.degree += 1;
                        p.has_edges = true;
                        if conf < p.min_confidence {
                            p.min_confidence = conf;
                        }
                        if is_conflict {
                            p.conflict_edges += 1;
                        }
                        if is_single_unverified {
                            p.single_source_unverified += 1;
                        }
                    }
                }
            }
        }

        let mut stmt = match self.conn.prepare(
            "SELECT id, canonical, display_name, category, confidence, status, salience, explored_web
             FROM concepts",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let rows = match stmt.query_map([], |row| {
            let id: i64 = row.get(0)?;
            let canonical: String = row.get(1)?;
            let display_name: String = row.get(2)?;
            let category: String = row.get(3)?;
            let confidence: f64 = row.get(4)?;
            let status_str: String = row.get(5)?;
            let salience: f64 = row.get(6)?;
            let explored_web: i64 = row.get(7)?;
            Ok((
                id,
                canonical,
                display_name,
                category,
                confidence,
                status_str,
                salience,
                explored_web != 0,
            ))
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };

        let mut candidates = Vec::new();

        for (id, canonical, display_name, category, confidence, status_str, salience, explored_web) in
            rows.flatten()
        {
            if excluded.contains(&canonical) || is_calendar_year_junk(&canonical) {
                continue;
            }

            let matches_mission = if has_mission {
                let c_fold = normalize_for_mission(&canonical);
                let d_fold = normalize_for_mission(&display_name);
                let cat_fold = normalize_for_mission(&category);
                let dom_fold = normalize_for_mission(domain_label_ru(&category));
                expanded_keywords.iter().any(|kw| {
                    c_fold.contains(kw)
                        || d_fold.contains(kw)
                        || cat_fold.contains(kw)
                        || dom_fold.contains(kw)
                })
            } else {
                false
            };

            let status = TruthStatus::from_str_lossy(&status_str);
            let profile = profiles.get(&id);

            let degree = profile.map_or(0, |p| p.degree);
            let conflict_edges = profile.map_or(0, |p| p.conflict_edges);
            let single_source = profile.map_or(0, |p| p.single_source_unverified);
            let effective_conf = match profile {
                Some(p) if p.has_edges => p.min_confidence.min(confidence),
                _ => confidence,
            };
            let uncertainty = (1.0 - effective_conf).clamp(0.0, 1.0);
            let centrality_bonus = ((degree as f64) + 1.0).ln() * 0.18;

            let cat_lower = category.to_lowercase();
            let is_from_local_host = host_discovered.contains(&id);
            let is_low_value_literal = matches!(
                cat_lower.as_str(),
                "measurement" | "metric" | "number" | "abstraction" | "telemetry"
            );
            let literal_penalty = if is_low_value_literal { 0.45 } else { 0.0 };
            let host_bonus = if is_from_local_host { 0.12 } else { 0.0 };

            // Tier 1: Fresh unresolved contradictions take top priority until investigated once;
            // if already re-checked on the web and still contested, yield priority to fresh unexplored topics
            // so the mind never gets trapped obsessing over a single dispute!
            if conflict_edges > 0 || status == TruthStatus::ContestedConflict {
                let count_for_msg = conflict_edges.max(1);
                let priority_score = if explored_web {
                    (0.46 + 0.08 * (count_for_msg as f64).min(3.0) + 0.12 * uncertainty)
                        .min(0.68)
                } else {
                    1.65
                        + 0.25 * (count_for_msg as f64).min(4.0)
                        + 0.20 * uncertainty
                        + centrality_bonus
                        + 0.05
                };

                let reason = if explored_web {
                    format!(
                        "Спор источников ({count_for_msg} связей) уже проверялся — отложен до появления новых данных, чтобы не тормозить изучение мира."
                    )
                } else {
                    format!(
                        "Обнаружено противоречие между источниками ({count_for_msg} спорн. связей) — требуется независимая перепроверка для разрешения конфликта."
                    )
                };

                candidates.push(CuriosityTarget {
                    concept_id: id,
                    canonical,
                    display_name,
                    category,
                    priority_score,
                    reason,
                    is_conflict: !explored_web,
                });
                continue;
            }

            // Tier 2: Discovered concepts not yet explored on the open web.
            if !explored_web {
                let mut priority_score = (0.70
                    + 0.42 * uncertainty
                    + centrality_bonus
                    + host_bonus
                    + 0.15 * salience
                    - literal_penalty)
                    .max(0.05);

                let conf_pct = (effective_conf * 100.0).round() as u32;
                let base_reason = if is_from_local_host {
                    format!(
                        "Обнаружено на локальном ПК — не проверено по внешним источникам (уверенность {conf_pct}%)."
                    )
                } else {
                    format!(
                        "Открыто по связям из сети — ждёт независимой перекрёстной проверки (уверенность {conf_pct}%)."
                    )
                };

                let reason = if matches_mission {
                    priority_score += MISSION_FOCUS_BOOST;
                    format!("Фокус миссии: {base_reason}")
                } else {
                    if has_mission {
                        priority_score = (priority_score - MISSION_OFF_FOCUS_PENALTY).max(0.05);
                    }
                    base_reason
                };

                candidates.push(CuriosityTarget {
                    concept_id: id,
                    canonical,
                    display_name,
                    category,
                    priority_score,
                    reason,
                    is_conflict: false,
                });
                continue;
            }

            // Tier 3: Explored concepts that still rely on single-source unverified claims.
            if single_source > 0 || status == TruthStatus::Hypothesis {
                let mut priority_score = (0.28
                    + 0.26 * uncertainty
                    + 0.08 * (single_source as f64).min(3.0)
                    + 0.5 * centrality_bonus
                    - literal_penalty)
                    .max(0.05);

                let base_reason = if single_source > 0 {
                    format!(
                        "Опирается только на один источник ({single_source} неподтвержд. связей) — нужно независимое подтверждение."
                    )
                } else {
                    "Остаётся в статусе гипотезы — требуется дополнительная проверка из независимых источников."
                        .to_string()
                };

                let reason = if matches_mission {
                    priority_score += MISSION_FOCUS_BOOST;
                    format!("Фокус миссии: {base_reason}")
                } else {
                    if has_mission {
                        priority_score = (priority_score - MISSION_OFF_FOCUS_PENALTY).max(0.05);
                    }
                    base_reason
                };

                candidates.push(CuriosityTarget {
                    concept_id: id,
                    canonical,
                    display_name,
                    category,
                    priority_score,
                    reason,
                    is_conflict: false,
                });
            }
        }

        // Pre-sort deterministically by raw epistemic priority.
        candidates.sort_by(|a, b| {
            b.priority_score
                .total_cmp(&a.priority_score)
                .then_with(|| a.concept_id.cmp(&b.concept_id))
        });

        // Greedy diversity-aware re-ranking: never demote conflicts, penalize repeating
        // the same non-conflict category consecutively (`-0.22 * already_picked_in_category`).
        let mut selected = Vec::with_capacity(limit.min(candidates.len()));
        let mut picked_per_cat: HashMap<String, usize> = HashMap::new();

        while selected.len() < limit && !candidates.is_empty() {
            let mut best_idx = 0usize;
            let mut best_eff = f64::NEG_INFINITY;

            for (idx, cand) in candidates.iter().enumerate() {
                let eff = if cand.is_conflict {
                    cand.priority_score
                } else {
                    let cat_key = cand.category.to_lowercase();
                    let already = *picked_per_cat.get(&cat_key).unwrap_or(&0) as f64;
                    cand.priority_score - CATEGORY_REPEAT_PENALTY * already
                };

                let better = eff > best_eff + 1e-12
                    || ((eff - best_eff).abs() <= 1e-12
                        && (cand.priority_score > candidates[best_idx].priority_score
                            || ((cand.priority_score - candidates[best_idx].priority_score).abs()
                                <= 1e-12
                                && cand.concept_id < candidates[best_idx].concept_id)));

                if better {
                    best_eff = eff;
                    best_idx = idx;
                }
            }

            let chosen = candidates.remove(best_idx);
            let cat_key = chosen.category.to_lowercase();
            *picked_per_cat.entry(cat_key).or_insert(0) += 1;
            selected.push(chosen);
        }

        selected
    }
}

fn normalize_for_mission(s: &str) -> String {
    s.chars()
        .filter(|c| !('\u{0300}'..='\u{036F}').contains(c))
        .flat_map(char::to_lowercase)
        .map(|c| if c == 'ё' { 'е' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Normalizes mission focus keywords, strips Unicode combining diacritics, applies
/// Russian inflection prefix stemming (`len >= 5` -> also trim 1 and 2 trailing chars),
/// and expands core Russian thematic stems into bilingual synonyms.
fn expand_mission_keywords(mission_keywords: &[String]) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut push_unique = |term: String| {
        if !term.is_empty() && seen.insert(term.clone()) {
            terms.push(term);
        }
    };

    for raw in mission_keywords {
        let base = normalize_for_mission(raw);
        if base.is_empty() {
            continue;
        }
        let chars: Vec<char> = base.chars().collect();
        push_unique(base.clone());

        // Russian inflection prefix trimming for keywords >= 5 chars
        if chars.len() >= 5 {
            let stem1: String = chars[..chars.len() - 1].iter().collect();
            let stem2: String = chars[..chars.len() - 2].iter().collect();
            push_unique(stem1);
            if chars.len() >= 6 {
                push_unique(stem2);
            }
        }

        // Core Russian thematic stem expansions
        if base.contains("нейросет") || base.contains("нейрон") {
            for syn in ["нейрон", "нейросет", "neural", "ai", "искусственный интеллект"] {
                push_unique(syn.to_string());
            }
        }
        if base.contains("физик") {
            for syn in ["физик", "physics", "квантов", "электрон", "полупроводник"] {
                push_unique(syn.to_string());
            }
        }
        if base.contains("безопасн") {
            for syn in ["безопасн", "security", "шифрован", "криптограф", "tls", "ssh"] {
                push_unique(syn.to_string());
            }
        }
    }

    terms
}

/// Filters calendar-year list/annals pages such as `"1949 год в науке"` or
/// `"2020 in science"` so autonomous exploration doesn't waste hops on year chronicles,
/// while preserving numeric technical names like `"6502"` or `"8086"`.
fn is_calendar_year_junk(canonical: &str) -> bool {
    let bytes = canonical.as_bytes();
    if bytes.len() <= 4 || !bytes[..4].iter().all(u8::is_ascii_digit) {
        return false;
    }
    let rest = &canonical[4..];
    rest.starts_with(" год")
        || rest.starts_with(" г.")
        || rest.starts_with(" in ")
        || rest.starts_with("s in ")
        || rest.starts_with(" year")
        || rest.starts_with("-е год")
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use crate::graph::MuqaMind;
    use crate::nars::TruthValue;
    use crate::types::{FactAssertion, RelationPredicate, SourceKind};

    #[test]
    fn curiosity_prioritizes_conflicts_over_unexplored_over_corroboration() {
        let mut mind = MuqaMind::open_in_memory().unwrap();

        // 1. Fully explored + verified (should NOT dominate or appear once verified with 2 sources)
        mind.assert_fact(FactAssertion {
            subject: "Linux".into(),
            subject_category: "os".into(),
            predicate: RelationPredicate::IsA,
            object: "Операционная система".into(),
            object_category: "concept".into(),
            truth: TruthValue::new(0.95, 0.70),
            source_kind: SourceKind::WikipediaRu,
            source_uri: "https://ru.wikipedia.org/wiki/Linux".into(),
            excerpt: "Linux — семейство ОС".into(),
        })
        .unwrap();
        mind.assert_fact(FactAssertion {
            subject: "Linux".into(),
            subject_category: "os".into(),
            predicate: RelationPredicate::IsA,
            object: "Операционная система".into(),
            object_category: "concept".into(),
            truth: TruthValue::new(0.96, 0.72),
            source_kind: SourceKind::WikipediaEn,
            source_uri: "https://en.wikipedia.org/wiki/Linux".into(),
            excerpt: "Linux is an OS family".into(),
        })
        .unwrap();
        mind.mark_web_explored("Linux", Some("Семейство ОС на ядре Linux"))
            .unwrap();
        mind.mark_web_explored("Операционная система", Some("Базовое системное ПО"))
            .unwrap();

        // 2. Explored but single-source hypothesis (Tier 3)
        mind.assert_fact(FactAssertion {
            subject: "Zig".into(),
            subject_category: "software".into(),
            predicate: RelationPredicate::IsA,
            object: "Компилятор".into(),
            object_category: "software".into(),
            truth: TruthValue::new(0.80, 0.45),
            source_kind: SourceKind::TechnicalDoc,
            source_uri: "https://ziglang.org".into(),
            excerpt: "Zig".into(),
        })
        .unwrap();
        mind.mark_web_explored("Zig", Some("Системный язык")).unwrap();

        // 3. Unexplored PC hardware concept with DirectHostSensor evidence (Tier 2)
        mind.assert_fact(FactAssertion {
            subject: "Локальный ПК".into(),
            subject_category: "host".into(),
            predicate: RelationPredicate::Uses,
            object: "NVMe SSD".into(),
            object_category: "hardware".into(),
            truth: TruthValue::new(0.95, 0.40),
            source_kind: SourceKind::DirectHostSensor,
            source_uri: "host://storage".into(),
            excerpt: "NVMe SSD detected".into(),
        })
        .unwrap();

        // 4. Contested conflict concept (Tier 1)
        mind.assert_fact(FactAssertion {
            subject: "QUIC".into(),
            subject_category: "protocol".into(),
            predicate: RelationPredicate::Uses,
            object: "TCP".into(),
            object_category: "protocol".into(),
            truth: TruthValue::new(0.90, 0.65),
            source_kind: SourceKind::UserClaim,
            source_uri: "user://1".into(),
            excerpt: "QUIC uses TCP".into(),
        })
        .unwrap();
        mind.assert_fact(FactAssertion {
            subject: "QUIC".into(),
            subject_category: "protocol".into(),
            predicate: RelationPredicate::Uses,
            object: "TCP".into(),
            object_category: "protocol".into(),
            truth: TruthValue::new(0.05, 0.85),
            source_kind: SourceKind::RfcStandard,
            source_uri: "https://datatracker.ietf.org/doc/html/rfc9000".into(),
            excerpt: "QUIC uses UDP".into(),
        })
        .unwrap();

        let queue = mind.next_curiosity_targets(10);
        assert!(!queue.is_empty());

        // Top targets must be the conflicting ones (QUIC / TCP)
        assert!(queue[0].is_conflict);
        assert!(queue[0].canonical == "quic" || queue[0].canonical == "tcp");

        // Unexplored NVMe SSD must outrank explored single-source Zig and carry accurate local PC label
        let nvme = queue.iter().find(|t| t.canonical == "nvme ssd").unwrap();
        assert!(nvme.reason.contains("локальном ПК"));
        let nvme_pos = queue.iter().position(|t| t.canonical == "nvme ssd").unwrap();
        let zig_pos = queue.iter().position(|t| t.canonical == "zig").unwrap();
        assert!(
            nvme_pos < zig_pos,
            "unexplored NVMe SSD (pos {nvme_pos}) should outrank explored Zig (pos {zig_pos})"
        );

        // Verified & explored Linux should not be queued
        assert!(queue.iter().all(|t| t.canonical != "linux"));
    }

    #[test]
    fn diverse_curiosity_balances_categories_respects_exclusions_and_labels_web_provenance() {
        let mut mind = MuqaMind::open_in_memory().unwrap();

        // Add 5 tiny OSes discovered from Wikipedia (NOT local PC!)
        for os_name in ["Fuzix OS", "Cub Linux", "GS/OS", "TempleOS", "Plan 9"] {
            mind.assert_fact(FactAssertion {
                subject: os_name.into(),
                subject_category: "os".into(),
                predicate: RelationPredicate::IsA,
                object: "Операционная система".into(),
                object_category: "concept".into(),
                truth: TruthValue::new(0.85, 0.30),
                source_kind: SourceKind::WikipediaEn,
                source_uri: format!("https://en.wikipedia.org/wiki/{os_name}"),
                excerpt: "An operating system".into(),
            })
            .unwrap();
        }
        mind.mark_web_explored("Операционная система", Some("ОС")).unwrap();

        // Add one concept each in hardware, network, science, ai
        mind.upsert_concept("RISC-V", "hardware", None, Some(TruthValue::new(0.85, 0.35)))
            .unwrap();
        mind.upsert_concept("BGP", "network", None, Some(TruthValue::new(0.85, 0.35)))
            .unwrap();
        mind.upsert_concept("Квантовая запутанность", "science", None, Some(TruthValue::new(0.85, 0.35)))
            .unwrap();
        mind.upsert_concept("Active Inference", "ai", None, Some(TruthValue::new(0.85, 0.35)))
            .unwrap();

        // Top 4 targets must span 4 distinct categories instead of 4 OSes in a row!
        let batch1 = mind.next_diverse_curiosity_targets(4, &HashSet::new());
        assert_eq!(batch1.len(), 4);
        let cats: HashSet<&str> = batch1.iter().map(|t| t.category.as_str()).collect();
        assert_eq!(
            cats.len(),
            4,
            "expected 4 distinct categories in diverse top-4, got {:?}",
            batch1.iter().map(|t| (&t.display_name, &t.category)).collect::<Vec<_>>()
        );

        // Web-discovered OSes must NOT say "локальном ПК" — must say "из сети"
        let os_target = batch1.iter().find(|t| t.category == "os").unwrap();
        assert!(
            os_target.reason.contains("из сети"),
            "expected web provenance label, got: {}",
            os_target.reason
        );
        assert!(!os_target.reason.contains("локальном ПК"));

        // Parallel worker exclusion: claiming batch1 yields completely disjoint batch2
        let exclude: HashSet<String> = batch1.iter().map(|t| t.canonical.clone()).collect();
        let batch2 = mind.next_diverse_curiosity_targets(4, &exclude);
        assert!(!batch2.is_empty());
        assert!(batch2.iter().all(|t| !exclude.contains(&t.canonical)));
    }

    #[test]
    fn mission_steering_boosts_focus_and_filters_calendar_year_junk() {
        let mut mind = MuqaMind::open_in_memory().unwrap();

        // Calendar-year junk pages that must be filtered out
        mind.upsert_concept("1949 год в науке", "science", None, Some(TruthValue::new(0.8, 0.25)))
            .unwrap();
        mind.upsert_concept("2020 in science", "science", None, Some(TruthValue::new(0.8, 0.25)))
            .unwrap();
        // Genuine numeric hardware concept that must NOT be filtered out
        mind.upsert_concept("6502", "hardware", None, Some(TruthValue::new(0.8, 0.35)))
            .unwrap();

        // Non-mission concepts with slightly higher raw uncertainty
        mind.upsert_concept("Linux Kernel", "os", None, Some(TruthValue::new(0.8, 0.20)))
            .unwrap();
        mind.upsert_concept("Квантовая оптика", "science", None, Some(TruthValue::new(0.8, 0.20)))
            .unwrap();

        // Mission target concepts (security / encryption)
        mind.upsert_concept("ChaCha20", "security", None, Some(TruthValue::new(0.8, 0.50)))
            .unwrap();
        mind.upsert_concept("Post-Quantum Cryptography", "security", None, Some(TruthValue::new(0.8, 0.50)))
            .unwrap();

        let keywords = vec!["шифрование".to_string(), "crypto".to_string()];
        let targets =
            mind.next_diverse_curiosity_targets_with_mission(6, &HashSet::new(), &keywords);

        // Year chronicles must be excluded, while "6502" survives
        assert!(targets
            .iter()
            .all(|t| !t.canonical.starts_with("1949") && !t.canonical.starts_with("2020")));
        assert!(targets.iter().any(|t| t.canonical == "6502"));

        // Mission-matched security concepts must jump to the front with focus reason
        assert_eq!(targets[0].category, "security");
        assert!(targets[0].reason.starts_with("Фокус миссии:"));
        assert_eq!(targets[1].category, "security");
        assert!(targets[1].reason.starts_with("Фокус миссии:"));
    }

    #[test]
    fn mission_russian_inflection_and_stress_marks_match_cleanly() {
        let mut mind = MuqaMind::open_in_memory().unwrap();

        // Off-focus concepts with low confidence
        mind.upsert_concept("DNS", "network", None, Some(TruthValue::new(0.8, 0.20)))
            .unwrap();
        mind.upsert_concept("Ubuntu", "os", None, Some(TruthValue::new(0.8, 0.20)))
            .unwrap();

        // Inflected / stress-marked AI concepts
        mind.upsert_concept(
            "Нейро\u{0301}нная сеть",
            "concept",
            None,
            Some(TruthValue::new(0.8, 0.55)),
        )
        .unwrap();
        mind.upsert_concept("Нейросеть", "concept", None, Some(TruthValue::new(0.8, 0.55)))
            .unwrap();

        let targets = mind.next_diverse_curiosity_targets_with_mission(
            4,
            &HashSet::new(),
            &["нейросети".to_string()],
        );

        let top2: HashSet<&str> = targets.iter().take(2).map(|t| t.canonical.as_str()).collect();
        assert!(
            top2.contains("нейронная сеть") && top2.contains("нейросеть"),
            "expected both 'нейронная сеть' and 'нейросеть' at top for 'нейросети', got: {:?}",
            targets
                .iter()
                .map(|t| (&t.canonical, t.priority_score, &t.reason))
                .collect::<Vec<_>>()
        );
        assert!(targets[0].reason.starts_with("Фокус миссии:"));
        assert!(targets[1].reason.starts_with("Фокус миссии:"));

        // Physics stem expansion ("физика" -> "физический", "полупроводник")
        mind.upsert_concept(
            "Физический уровень",
            "concept",
            None,
            Some(TruthValue::new(0.8, 0.55)),
        )
        .unwrap();
        mind.upsert_concept(
            "Полупроводник",
            "concept",
            None,
            Some(TruthValue::new(0.8, 0.55)),
        )
        .unwrap();

        let phys = mind.next_diverse_curiosity_targets_with_mission(
            4,
            &HashSet::new(),
            &["физика".to_string()],
        );
        let phys_top2: HashSet<&str> = phys.iter().take(2).map(|t| t.canonical.as_str()).collect();
        assert!(
            phys_top2.contains("физический уровень") && phys_top2.contains("полупроводник"),
            "expected physics stem matches at top for 'физика', got: {:?}",
            phys.iter().map(|t| &t.canonical).collect::<Vec<_>>()
        );
    }
}
