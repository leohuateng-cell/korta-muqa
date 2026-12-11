use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use muqa_core::nars::{TruthStatus, TruthValue};
use muqa_core::types::{AnswerReport, FactAssertion, ProofStep, RelationPredicate, SourceKind};
use muqa_core::{normalize_concept_key, MuqaMind};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::extractor::{
    canonicalize_cross_lingual_object, clean_concept_phrase, clean_mediawiki_extract,
    contains_whole_term, corroborate_fact_in_text, evaluate_claim_against_text, extract_claim_topics,
    extract_content_tokens, extract_facts_from_text, extract_facts_from_text_with_options,
    filter_wiki_links, infer_category, is_computing_or_tech_topic, is_concrete_rfc_protocol,
    is_protocol_topic, is_scientific_topic, parse_claim_triple, ru_to_en_query, split_sentences,
    strip_combining_marks, truncate_chars, ExtractedFact,
};

const USER_AGENT: &str =
    "KortaMuqa/0.1 (https://github.com/korta-muqa/muqa; educational-research-engine) ureq/2.10";
const HTTP_TIMEOUT_SECS: u64 = 6;
const PER_HOST_MIN_SPACING_MS: u64 = 220;
const GITHUB_MIN_SPACING_MS: u64 = 6_500;
const MAX_BLOCKING_WAIT_MS: u64 = 1_200;
const THROTTLE_BACKOFF_MIN_SECS: u64 = 3;
const THROTTLE_BACKOFF_MAX_SECS: u64 = 8;
const MAX_NEW_CONCEPTS_PER_HOP: usize = 24;
const MAX_FACTS_PER_SOURCE: usize = 16;

/// Summary returned after Phase 2 multi-source open-web exploration of a single concept.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebExploreReport {
    pub topic: String,
    pub sources_checked: u32,
    pub facts_ingested: u32,
    pub new_concepts_queued: u32,
    pub conflict_detected: bool,
    pub summary: String,
}

#[derive(Debug, Clone)]
pub(crate) struct HostRateState {
    next_allowed: Instant,
    consecutive_throttles: u32,
}

fn global_host_limiter() -> &'static Mutex<HashMap<String, HostRateState>> {
    static LIMITER: OnceLock<Mutex<HashMap<String, HostRateState>>> = OnceLock::new();
    LIMITER.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Extract normalized lowercase hostname from an HTTP(S) URL.
pub(crate) fn extract_host(url: &str) -> String {
    let after_scheme = url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url);
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim();
    let host_only = authority.split(':').next().unwrap_or(authority);
    host_only.to_lowercase()
}

fn min_spacing_for_host(host: &str) -> Duration {
    if host == "api.github.com" {
        Duration::from_millis(GITHUB_MIN_SPACING_MS)
    } else {
        Duration::from_millis(PER_HOST_MIN_SPACING_MS)
    }
}

/// Reserve the next polite time slot for `host` (220ms default, 6500ms on `api.github.com`).
/// Returns the duration the caller must sleep OUTSIDE the mutex lock so parallel workers
/// hitting DIFFERENT hosts never block each other!
#[cfg(test)]
pub(crate) fn reserve_host_slot(
    limiter: &Mutex<HashMap<String, HostRateState>>,
    host: &str,
    now: Instant,
) -> Duration {
    let spacing = min_spacing_for_host(host);
    let mut guard = limiter.lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.entry(host.to_string()).or_insert(HostRateState {
        next_allowed: now,
        consecutive_throttles: 0,
    });
    let slot = if entry.next_allowed > now {
        entry.next_allowed
    } else {
        now
    };
    entry.next_allowed = slot + spacing;
    slot.saturating_duration_since(now)
}

/// Capped blocking slot reservation: if the host's required wait exceeds `max_wait` (e.g. >1200ms
/// during HTTP 429/503 exponential backoff), returns `None` WITHOUT advancing `next_allowed` so
/// workers skip the throttled host cleanly instead of stalling Overdrive or `/api/shutdown`!
pub(crate) fn reserve_host_slot_capped(
    limiter: &Mutex<HashMap<String, HostRateState>>,
    host: &str,
    now: Instant,
    max_wait: Duration,
) -> Option<Duration> {
    let spacing = min_spacing_for_host(host);
    let mut guard = limiter.lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.entry(host.to_string()).or_insert(HostRateState {
        next_allowed: now,
        consecutive_throttles: 0,
    });
    let slot = if entry.next_allowed > now {
        entry.next_allowed
    } else {
        now
    };
    let wait = slot.saturating_duration_since(now);
    if wait > max_wait {
        return None;
    }
    entry.next_allowed = slot + spacing;
    Some(wait)
}

/// Non-blocking slot acquisition for optional slow-quota hosts (`api.github.com`):
/// if `now < entry.next_allowed`, immediately returns `false` WITHOUT sleeping and WITHOUT
/// advancing `next_allowed`, preventing multi-worker serial convoy jams!
pub(crate) fn try_reserve_host_slot(
    limiter: &Mutex<HashMap<String, HostRateState>>,
    host: &str,
    now: Instant,
) -> bool {
    let spacing = min_spacing_for_host(host);
    let mut guard = limiter.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = guard.get_mut(host) {
        if entry.next_allowed > now {
            return false;
        }
        entry.next_allowed = now + spacing;
        return true;
    }
    guard.insert(
        host.to_string(),
        HostRateState {
            next_allowed: now + spacing,
            consecutive_throttles: 0,
        },
    );
    true
}

/// Record an HTTP 429/503 throttle response on `host`, applying clean 3s–8s exponential backoff
/// exclusively on that host so other hosts stay fast and no server is ever hammered.
pub(crate) fn record_host_throttle(
    limiter: &Mutex<HashMap<String, HostRateState>>,
    host: &str,
    now: Instant,
    retry_after_secs: Option<u64>,
) -> Duration {
    let mut guard = limiter.lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.entry(host.to_string()).or_insert(HostRateState {
        next_allowed: now,
        consecutive_throttles: 0,
    });
    entry.consecutive_throttles = entry.consecutive_throttles.saturating_add(1).min(4);

    let default_secs = match entry.consecutive_throttles {
        1 => 3,
        2 => 5,
        _ => 8,
    };
    let backoff_secs = retry_after_secs
        .map(|s| s.clamp(THROTTLE_BACKOFF_MIN_SECS, THROTTLE_BACKOFF_MAX_SECS))
        .unwrap_or(default_secs);
    let backoff = Duration::from_secs(backoff_secs);
    let until = now + backoff;
    if until > entry.next_allowed {
        entry.next_allowed = until;
    }
    backoff
}

/// Reset consecutive throttle counter on successful HTTP response for `host`.
pub(crate) fn record_host_success(limiter: &Mutex<HashMap<String, HostRateState>>, host: &str) {
    let mut guard = limiter.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = guard.get_mut(host) {
        entry.consecutive_throttles = 0;
    }
}

#[derive(Debug, Clone)]
struct FetchedSource {
    source_kind: SourceKind,
    source_label: String,
    source_uri: String,
    #[allow(dead_code)]
    title: String,
    /// Full body text used for deep extraction & cross-source corroboration (e.g. 4200-char Wiki body or OpenAlex abstract).
    text: String,
    /// Crisp introductory lead summary for UI concept display (defaults to `text` when `None`).
    lead_summary: Option<String>,
    is_russian: bool,
    base_confidence: f64,
    /// Pre-structured facts directly parsed from API schemas (Wikidata claims, OpenAlex concepts, GitHub repos)
    /// without heuristic prose regex guessing.
    structured_facts: Vec<ExtractedFact>,
    discovered_links: Vec<String>,
    /// Bonus weight for high-signal structured semantic neighbors (Wikidata / OpenAlex / GitHub).
    neighbor_priority_bonus: u32,
    en_langlink: Option<String>,
}

#[derive(Debug, Clone)]
struct PreparedAssertion {
    assertion: FactAssertion,
    source_label: String,
    cross_source_from: Option<String>,
}

#[derive(Debug, Clone)]
struct DirectClaimEvaluation {
    source_kind: SourceKind,
    source_label: String,
    source_uri: String,
    eval_freq: f64,
    base_confidence: f64,
    excerpt: String,
}

/// Lock-free fetched & pre-extracted topic bundle ready for sub-5ms ingestion into `MuqaMind`.
#[derive(Debug, Clone)]
pub struct WebTopicBundle {
    pub topic: String,
    pub category: String,
    reached_any_api: bool,
    sources: Vec<FetchedSource>,
    prepared_assertions: Vec<PreparedAssertion>,
    candidate_concepts: Vec<(u32, String, String)>,
    best_summary: String,
}

/// Lock-free fetched & evaluated claim bundle ready for sub-5ms ingestion into `MuqaMind`.
#[derive(Debug, Clone)]
pub struct WebClaimBundle {
    pub claim: String,
    primary_topic: String,
    parsed_triple: Option<ExtractedFact>,
    topic_bundles: Vec<WebTopicBundle>,
    direct_evaluations: Vec<DirectClaimEvaluation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ArxivEntry {
    pub id: String,
    pub title: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WikidataRawClaim {
    pub property_id: &'static str,
    pub property_ru: &'static str,
    pub predicate: RelationPredicate,
    pub reverse: bool,
    pub target_qid: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OpenAlexWork {
    pub id: String,
    pub title: String,
    pub publication_year: Option<i64>,
    pub concepts: Vec<(String, f64)>,
    pub abstract_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitHubRepoInfo {
    pub full_name: String,
    pub html_url: String,
    pub description: String,
    pub language: Option<String>,
    pub stars: u64,
    pub topics: Vec<String>,
}

/// Polite HTTP client backed by the global per-host rate limiter + automatic 429/503 backoff.
struct PoliteHttpClient {
    agent: ureq::Agent,
}

impl PoliteHttpClient {
    fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(4))
            .timeout_read(Duration::from_secs(HTTP_TIMEOUT_SECS))
            .timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
            .user_agent(USER_AGENT)
            .build();
        Self { agent }
    }

    /// Wait up to `MAX_BLOCKING_WAIT_MS` (1200ms) for the host slot; returns `None` if the host
    /// is currently in longer backoff (>1200ms) so this hop skips it cleanly without blocking shutdown!
    fn wait_for_host(&self, url: &str) -> Option<String> {
        let host = extract_host(url);
        if host.is_empty() {
            return Some(host);
        }
        let wait = reserve_host_slot_capped(
            global_host_limiter(),
            &host,
            Instant::now(),
            Duration::from_millis(MAX_BLOCKING_WAIT_MS),
        )?;
        if !wait.is_zero() {
            thread::sleep(wait);
        }
        Some(host)
    }

    /// Err(true) = server reached or host skipped due to backoff; Err(false) = transport/timeout/offline.
    fn get_json(&self, url: &str) -> Result<Value, bool> {
        let Some(host) = self.wait_for_host(url) else {
            return Err(true);
        };
        self.execute_json_request(url, &host, None)
    }

    /// Non-blocking JSON fetch for slow-quota optional hosts (`api.github.com`):
    /// immediately skips (`Err(true)`) with 0ms sleep if another worker recently queried this host!
    fn get_json_nonblocking(&self, url: &str, accept: Option<&str>) -> Result<Value, bool> {
        let host = extract_host(url);
        if !host.is_empty()
            && !try_reserve_host_slot(global_host_limiter(), &host, Instant::now())
        {
            return Err(true);
        }
        self.execute_json_request(url, &host, accept)
    }

    fn execute_json_request(
        &self,
        url: &str,
        host: &str,
        accept: Option<&str>,
    ) -> Result<Value, bool> {
        let req = match accept {
            Some(hdr) => self.agent.get(url).set("Accept", hdr),
            None => self.agent.get(url),
        };
        match req.call() {
            Ok(resp) => {
                if !host.is_empty() {
                    record_host_success(global_host_limiter(), host);
                }
                resp.into_json::<Value>().map_err(|_| true)
            }
            Err(ureq::Error::Status(code, resp)) => {
                if (code == 403 || code == 429 || code == 503) && !host.is_empty() {
                    let retry_after = resp
                        .header("Retry-After")
                        .and_then(|v| v.trim().parse::<u64>().ok());
                    let _ = record_host_throttle(
                        global_host_limiter(),
                        host,
                        Instant::now(),
                        retry_after,
                    );
                }
                Err(true)
            }
            Err(ureq::Error::Transport(_)) => Err(false),
        }
    }

    fn get_text(&self, url: &str) -> Result<String, bool> {
        let Some(host) = self.wait_for_host(url) else {
            return Err(true);
        };
        match self.agent.get(url).call() {
            Ok(resp) => {
                if !host.is_empty() {
                    record_host_success(global_host_limiter(), &host);
                }
                resp.into_string().map_err(|_| true)
            }
            Err(ureq::Error::Status(code, resp)) => {
                if (code == 403 || code == 429 || code == 503) && !host.is_empty() {
                    let retry_after = resp
                        .header("Retry-After")
                        .and_then(|v| v.trim().parse::<u64>().ok());
                    let _ = record_host_throttle(
                        global_host_limiter(),
                        &host,
                        Instant::now(),
                        retry_after,
                    );
                }
                Err(true)
            }
            Err(ureq::Error::Transport(_)) => Err(false),
        }
    }
}

/// Extract up to 2 clean conceptual topics from a user claim, filtering all verbs and stop-words.
pub fn extract_claim_candidate_topics(claim: &str) -> Vec<String> {
    extract_claim_topics(claim)
}

/// Phase 2A (Lock-Free): Perform ALL outbound polite HTTP fetches across all applicable independent
/// open knowledge APIs (RU Wiki, EN Wiki, Wikidata, OpenAlex, IETF RFC, arXiv, DuckDuckGo),
/// structured & prose extraction, and strict subject+object cross-source corroboration WITHOUT
/// touching `MuqaMind`.
pub fn fetch_topic_web_bundle(topic: &str, category_hint: &str) -> WebTopicBundle {
    let client = PoliteHttpClient::new();
    fetch_topic_web_bundle_with_client(&client, topic, category_hint, true)
}

fn fetch_topic_web_bundle_with_client(
    client: &PoliteHttpClient,
    topic: &str,
    category_hint: &str,
    include_github: bool,
) -> WebTopicBundle {
    let clean_topic = topic.trim().to_string();
    let effective_cat = if category_hint.trim().is_empty() {
        infer_category(&clean_topic).to_string()
    } else {
        category_hint.trim().to_string()
    };

    if clean_topic.is_empty() {
        return WebTopicBundle {
            topic: clean_topic,
            category: effective_cat,
            reached_any_api: false,
            sources: Vec::new(),
            prepared_assertions: Vec::new(),
            candidate_concepts: Vec::new(),
            best_summary: String::new(),
        };
    }

    let (sources, reached_any_api) =
        fetch_multi_source_evidence(client, &clean_topic, &effective_cat, include_github);

    build_topic_bundle_from_sources(clean_topic, effective_cat, sources, reached_any_api)
}

/// Pure CPU bundle builder from fetched sources (unit-testable offline).
fn build_topic_bundle_from_sources(
    clean_topic: String,
    effective_cat: String,
    sources: Vec<FetchedSource>,
    reached_any_api: bool,
) -> WebTopicBundle {
    if sources.is_empty() {
        return WebTopicBundle {
            topic: clean_topic,
            category: effective_cat,
            reached_any_api,
            sources,
            prepared_assertions: Vec::new(),
            candidate_concepts: Vec::new(),
            best_summary: String::new(),
        };
    }

    let mut per_source_facts: Vec<(usize, Vec<ExtractedFact>)> = Vec::new();
    let mut candidate_map: HashMap<String, (String, String, u32)> = HashMap::new();

    for (idx, src) in sources.iter().enumerate() {
        let mut selected_facts: Vec<ExtractedFact> = Vec::new();

        // 1. Structured API facts (Wikidata claims, OpenAlex concepts/abstract facts, GitHub repos)
        if !src.structured_facts.is_empty() {
            selected_facts.extend(src.structured_facts.iter().take(MAX_FACTS_PER_SOURCE).cloned());
        } else {
            // 2. Deep prose extraction for encyclopedic / RFC / arXiv / DDG texts (up to 16 clean facts!)
            let extracted = if src.source_kind == SourceKind::ArxivPaper {
                extract_facts_from_text_with_options(&clean_topic, &effective_cat, &src.text, true)
            } else {
                extract_facts_from_text(&clean_topic, &effective_cat, &src.text)
            };
            selected_facts.extend(extracted.facts.into_iter().take(MAX_FACTS_PER_SOURCE));

            for (name, cat) in extracted.linked_concepts {
                let key = normalize_concept_key(&name);
                candidate_map
                    .entry(key)
                    .and_modify(|e| e.2 += 2)
                    .or_insert((name, cat, 2));
            }
        }

        // Only emit `IsA Стандарт IETF RFC` for concrete published RFC protocols
        if src.source_kind == SourceKind::RfcStandard && is_concrete_rfc_protocol(&clean_topic) {
            let rfc_fact = ExtractedFact {
                subject: clean_topic.clone(),
                subject_category: effective_cat.clone(),
                predicate: RelationPredicate::IsA,
                object: "Стандарт IETF RFC".to_string(),
                object_category: "protocol".to_string(),
                frequency: 0.94,
                excerpt: truncate_chars(&src.text, 210),
            };
            if !selected_facts
                .iter()
                .any(|f| normalize_concept_key(&f.object) == normalize_concept_key(&rfc_fact.object))
            {
                selected_facts.insert(0, rfc_fact);
                selected_facts.truncate(MAX_FACTS_PER_SOURCE);
            }
        }

        // Promote clean objects of structured facts (Wikidata / OpenAlex / GitHub) as high-value curiosity neighbors
        if !src.structured_facts.is_empty() {
            let weight = 4 + src.neighbor_priority_bonus;
            for fact in &selected_facts {
                for cand in [&fact.subject, &fact.object] {
                    if let Some(clean) = clean_concept_phrase(cand) {
                        let key = normalize_concept_key(&clean);
                        let cat = infer_category(&clean).to_string();
                        candidate_map
                            .entry(key)
                            .and_modify(|e| e.2 += weight)
                            .or_insert((clean, cat, weight));
                    }
                }
            }
        }

        per_source_facts.push((idx, selected_facts));

        if !src.discovered_links.is_empty() {
            let link_weight = 4 + src.neighbor_priority_bonus;
            for (name, cat) in filter_wiki_links(&clean_topic, &src.discovered_links, &src.text, 36)
            {
                let key = normalize_concept_key(&name);
                candidate_map
                    .entry(key)
                    .and_modify(|e| e.2 += link_weight)
                    .or_insert((name, cat, link_weight));
            }
        }
    }

    let mut prepared_assertions: Vec<PreparedAssertion> = Vec::new();
    let mut asserted_triples: HashSet<(String, &'static str, String, String)> = HashSet::new();

    for (src_idx, facts) in &per_source_facts {
        let src = &sources[*src_idx];
        for fact in facts {
            let edge_key = (
                normalize_concept_key(&fact.subject),
                fact.predicate.as_str(),
                normalize_concept_key(&fact.object),
                src.source_uri.clone(),
            );
            if asserted_triples.insert(edge_key) {
                prepared_assertions.push(PreparedAssertion {
                    assertion: FactAssertion {
                        subject: fact.subject.clone(),
                        subject_category: fact.subject_category.clone(),
                        predicate: fact.predicate,
                        object: fact.object.clone(),
                        object_category: fact.object_category.clone(),
                        truth: TruthValue::new(fact.frequency, src.base_confidence),
                        source_kind: src.source_kind,
                        source_uri: src.source_uri.clone(),
                        excerpt: fact.excerpt.clone(),
                    },
                    source_label: src.source_label.clone(),
                    cross_source_from: None,
                });
            }

            // Strict C2 cross-source corroboration across ALL other independent fetched sources
            for (other_idx, other_src) in sources.iter().enumerate() {
                if other_idx == *src_idx || other_src.source_uri == src.source_uri {
                    continue;
                }
                let cross_key = (
                    normalize_concept_key(&fact.subject),
                    fact.predicate.as_str(),
                    normalize_concept_key(&fact.object),
                    other_src.source_uri.clone(),
                );
                if asserted_triples.contains(&cross_key) {
                    continue;
                }

                let fact_is_negated = fact.frequency < 0.5;
                if let Some((eval_freq, other_excerpt)) = corroborate_fact_in_text(
                    &fact.subject,
                    fact.predicate,
                    &fact.object,
                    &other_src.text,
                    fact_is_negated,
                ) {
                    let aligned_freq = if fact_is_negated {
                        1.0 - eval_freq
                    } else {
                        eval_freq
                    };
                    asserted_triples.insert(cross_key);
                    prepared_assertions.push(PreparedAssertion {
                        assertion: FactAssertion {
                            subject: fact.subject.clone(),
                            subject_category: fact.subject_category.clone(),
                            predicate: fact.predicate,
                            object: fact.object.clone(),
                            object_category: fact.object_category.clone(),
                            truth: TruthValue::new(aligned_freq, other_src.base_confidence),
                            source_kind: other_src.source_kind,
                            source_uri: other_src.source_uri.clone(),
                            excerpt: other_excerpt,
                        },
                        source_label: other_src.source_label.clone(),
                        cross_source_from: Some(src.source_label.clone()),
                    });
                }
            }
        }
    }

    let topic_key = normalize_concept_key(&clean_topic);
    let mut ranked_candidates: Vec<(u32, String, String)> = candidate_map
        .into_iter()
        .filter(|(k, (name, _, _))| k != &topic_key && clean_concept_phrase(name).is_some())
        .map(|(_, (name, cat, score))| {
            let bonus = if cat != "concept" { 3 } else { 0 };
            (score + bonus, name, cat)
        })
        .collect();
    ranked_candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.len().cmp(&b.1.len())));

    let best_summary = select_best_summary(&sources);

    WebTopicBundle {
        topic: clean_topic,
        category: effective_cat,
        reached_any_api,
        sources,
        prepared_assertions,
        candidate_concepts: ranked_candidates,
        best_summary,
    }
}

/// Phase 2B (Fast <5ms Ingestion): Ingests a pre-fetched `WebTopicBundle` into `MuqaMind` without
/// performing any network I/O while holding any `MuqaMind` lock.
pub fn ingest_topic_web_bundle(
    mind: &mut MuqaMind,
    bundle: WebTopicBundle,
) -> Result<WebExploreReport, String> {
    let clean_topic = bundle.topic.trim();
    if clean_topic.is_empty() {
        return Err("Пустое название концепта для веб-исследования.".to_string());
    }

    let _ = mind.log_thought(
        "web_explore",
        "start",
        &format!(
            "Изучаю концепт «{}» (категория: {}) по независимым открытым источникам.",
            clean_topic, bundle.category
        ),
        Some(clean_topic),
    );

    if bundle.sources.is_empty() {
        let msg = if bundle.reached_any_api {
            format!(
                "По концепту «{}» не найдено содержательных статей в открытых API — отмечаю попытку исследования.",
                clean_topic
            )
        } else {
            format!(
                "Внешние источники знаний временно недоступны для «{}» (офлайн или таймаут) — работаю безопасно без падения.",
                clean_topic
            )
        };
        let _ = mind.log_thought("web_explore", "offline", &msg, Some(clean_topic));
        if bundle.reached_any_api {
            let _ = mind.mark_web_explored(clean_topic, None);
        }
        return Ok(WebExploreReport {
            topic: clean_topic.to_string(),
            sources_checked: 0,
            facts_ingested: 0,
            new_concepts_queued: 0,
            conflict_detected: false,
            summary: msg,
        });
    }

    for src in &bundle.sources {
        let _ = mind.log_thought(
            "web_explore",
            "source",
            &format!(
                "Источник {}: получены данные по «{}» ({}). Извлекаю факты и связи.",
                src.source_label, clean_topic, src.source_uri
            ),
            Some(clean_topic),
        );
    }

    let sources_checked = bundle.sources.len() as u32;
    let mut facts_ingested: u32 = 0;
    let mut conflict_detected = false;

    for item in &bundle.prepared_assertions {
        let edge = mind.assert_fact(item.assertion.clone())?;
        facts_ingested += 1;
        if edge.status == TruthStatus::ContestedConflict || edge.conflict_note.is_some() {
            conflict_detected = true;
            if let Some(orig_label) = &item.cross_source_from {
                let _ = mind.log_thought(
                    "web_explore",
                    "conflict",
                    &format!(
                        "Обнаружено расхождение между {} и {} по факту «{} {} {}» — помечено в Режиме Истины!",
                        orig_label,
                        item.source_label,
                        item.assertion.subject,
                        item.assertion.predicate.display_ru(),
                        item.assertion.object
                    ),
                    Some(clean_topic),
                );
            }
        }
    }

    mind.mark_web_explored(clean_topic, Some(&bundle.best_summary))?;

    let existing_keys: HashSet<String> = mind
        .snapshot(2500, 0, 0)
        .nodes
        .into_iter()
        .map(|n| n.canonical)
        .collect();
    let topic_key = normalize_concept_key(clean_topic);

    let anchor_source = &bundle.sources[0];
    let mut new_concepts_queued: u32 = 0;
    let mut queued_names: Vec<String> = Vec::new();

    for (_, name, cat) in &bundle.candidate_concepts {
        if new_concepts_queued as usize >= MAX_NEW_CONCEPTS_PER_HOP {
            break;
        }
        let k = normalize_concept_key(name);
        if k == topic_key || existing_keys.contains(&k) {
            continue;
        }
        mind.upsert_concept(name, cat, None, Some(TruthValue::new(0.65, 0.25)))?;
        let _ = mind.assert_fact(FactAssertion {
            subject: clean_topic.to_string(),
            subject_category: bundle.category.clone(),
            predicate: RelationPredicate::RelatedTo,
            object: name.clone(),
            object_category: cat.clone(),
            truth: TruthValue::new(0.80, 0.35),
            source_kind: anchor_source.source_kind,
            source_uri: anchor_source.source_uri.clone(),
            excerpt: format!(
                "Концепт «{}» обнаружен при изучении «{}» ({}) и поставлен в очередь любопытства.",
                name, clean_topic, anchor_source.source_label
            ),
        });
        new_concepts_queued += 1;
        queued_names.push(name.clone());
    }

    let source_labels: Vec<&str> = bundle
        .sources
        .iter()
        .map(|s| s.source_label.as_str())
        .collect();
    let frontier_note = if queued_names.is_empty() {
        "новых вершин не потребовалось".to_string()
    } else {
        format!("новые цели любопытства: {}", queued_names.join(", "))
    };
    let conflict_note = if conflict_detected {
        " Внимание: выявлен конфликт источников!"
    } else {
        ""
    };

    let summary = format!(
        "Изучен концепт «{}» по {} источникам ({}): усвоено {} фактов, {}.{}",
        clean_topic,
        sources_checked,
        source_labels.join(" + "),
        facts_ingested,
        frontier_note,
        conflict_note
    );

    let _ = mind.log_thought("web_explore", "complete", &summary, Some(clean_topic));

    Ok(WebExploreReport {
        topic: clean_topic.to_string(),
        sources_checked,
        facts_ingested,
        new_concepts_queued,
        conflict_detected,
        summary,
    })
}

/// Phase 2 Convenience Wrapper: fetches lock-free bundle and ingests into `MuqaMind`.
pub fn explore_topic_on_web(
    mind: &mut MuqaMind,
    topic: &str,
    category_hint: &str,
) -> Result<WebExploreReport, String> {
    if topic.trim().is_empty() {
        return Err("Пустое название концепта для веб-исследования.".to_string());
    }
    let bundle = fetch_topic_web_bundle(topic, category_hint);
    ingest_topic_web_bundle(mind, bundle)
}

/// Lock-Free Claim Fetcher: fetches each unique topic in `topics_to_fetch` AT MOST ONCE,
/// reuses already-fetched primary topic sources directly for claim evaluation (zero double-fetch!),
/// and returns a self-contained `WebClaimBundle` ready for `<5ms` ingestion.
pub fn fetch_claim_web_bundle(claim: &str, topics_to_fetch: &[String]) -> WebClaimBundle {
    let clean_claim = claim.trim().to_string();
    let candidate_topics = extract_claim_candidate_topics(&clean_claim);
    let primary_topic = candidate_topics
        .first()
        .cloned()
        .unwrap_or_else(|| clean_claim.clone());
    let primary_key = normalize_concept_key(&primary_topic);
    let parsed_triple = parse_claim_triple(&clean_claim);

    let client = PoliteHttpClient::new();
    let mut topic_bundles: Vec<WebTopicBundle> = Vec::new();
    let mut fetched_keys: HashSet<String> = HashSet::new();

    for raw_topic in topics_to_fetch {
        if topic_bundles.len() >= 2 {
            break;
        }
        let t = raw_topic.trim();
        if t.is_empty() {
            continue;
        }
        let key = normalize_concept_key(t);
        if !fetched_keys.insert(key) {
            continue;
        }
        // Skip GitHub during interactive claim verification so /api/verify_claim responds cleanly in 2-6s!
        let bundle = fetch_topic_web_bundle_with_client(&client, t, infer_category(t), false);
        topic_bundles.push(bundle);
    }

    // Reuse primary topic's fetched sources if already fetched above — NEVER double-fetch!
    let eval_sources: Vec<FetchedSource> = if let Some(existing) = topic_bundles
        .iter()
        .find(|b| normalize_concept_key(&b.topic) == primary_key)
    {
        existing.sources.clone()
    } else if !primary_topic.is_empty() {
        let (srcs, _) = fetch_multi_source_evidence(
            &client,
            &primary_topic,
            infer_category(&primary_topic),
            false,
        );
        srcs
    } else {
        Vec::new()
    };

    let mut direct_evaluations = Vec::new();
    for src in &eval_sources {
        let eval_hit = evaluate_claim_against_text(&clean_claim, &src.text).or_else(|| {
            if !src.is_russian {
                let en_probe = translate_claim_tokens_to_en(&clean_claim);
                evaluate_claim_against_text(&en_probe, &src.text)
            } else {
                None
            }
        });
        if let Some((eval_freq, excerpt)) = eval_hit {
            direct_evaluations.push(DirectClaimEvaluation {
                source_kind: src.source_kind,
                source_label: src.source_label.clone(),
                source_uri: src.source_uri.clone(),
                eval_freq,
                base_confidence: src.base_confidence,
                excerpt,
            });
        }
    }

    WebClaimBundle {
        claim: clean_claim,
        primary_topic,
        parsed_triple,
        topic_bundles,
        direct_evaluations,
    }
}

/// Fast `<5ms` Claim Ingestion: ingests pre-fetched topic bundles and direct claim evaluations into
/// `MuqaMind` and returns a grounded Truth Mode `AnswerReport`.
pub fn ingest_claim_web_bundle(
    mind: &mut MuqaMind,
    bundle: WebClaimBundle,
) -> Result<AnswerReport, String> {
    let clean_claim = bundle.claim.trim();
    if clean_claim.is_empty() {
        return Err("Пустое утверждение для проверки.".to_string());
    }

    let _ = mind.log_thought(
        "truth_check",
        "start",
        &format!(
            "Режим Истины: проверяю утверждение «{}» по локальному графу и независимым открытым источникам.",
            clean_claim
        ),
        None,
    );

    for topic_bundle in bundle.topic_bundles {
        let _ = ingest_topic_web_bundle(mind, topic_bundle);
    }

    let mut direct_web_steps: Vec<ProofStep> = Vec::new();
    let mut combined_web_truth: Option<TruthValue> = None;
    let mut saw_support = false;
    let mut saw_refute = false;

    for ev in &bundle.direct_evaluations {
        let verdict_tv = TruthValue::new(ev.eval_freq, ev.base_confidence);
        if ev.eval_freq >= 0.65 {
            saw_support = true;
            let _ = mind.log_thought(
                "truth_check",
                "corroborate",
                &format!(
                    "Источник {} подтверждает утверждение «{}» (f={:.2}, c={:.2}): {}",
                    ev.source_label, clean_claim, verdict_tv.frequency, verdict_tv.confidence, ev.excerpt
                ),
                Some(&bundle.primary_topic),
            );
        } else if ev.eval_freq <= 0.35 {
            saw_refute = true;
            let _ = mind.log_thought(
                "truth_check",
                "contradict",
                &format!(
                    "Источник {} опровергает утверждение «{}» (f={:.2}, c={:.2}): {}",
                    ev.source_label, clean_claim, verdict_tv.frequency, verdict_tv.confidence, ev.excerpt
                ),
                Some(&bundle.primary_topic),
            );
        }

        combined_web_truth = Some(match combined_web_truth {
            None => verdict_tv,
            Some(prev) => prev.revision(verdict_tv),
        });

        direct_web_steps.push(ProofStep {
            statement: format!("[{}] {}", ev.source_label, ev.excerpt),
            truth: verdict_tv,
            status: TruthStatus::classify(verdict_tv, 1, false),
            sources: vec![ev.source_uri.clone()],
        });

        if let Some(triple) = &bundle.parsed_triple {
            let triple_freq = if triple.frequency < 0.5 {
                1.0 - ev.eval_freq
            } else {
                ev.eval_freq
            };
            let _ = mind.assert_fact(FactAssertion {
                subject: triple.subject.clone(),
                subject_category: triple.subject_category.clone(),
                predicate: triple.predicate,
                object: triple.object.clone(),
                object_category: triple.object_category.clone(),
                truth: TruthValue::new(triple_freq, ev.base_confidence),
                source_kind: ev.source_kind,
                source_uri: ev.source_uri.clone(),
                excerpt: ev.excerpt.clone(),
            });
        }
    }

    let mut report = mind.verify_claim(clean_claim);

    if let Some(web_truth) = combined_web_truth {
        let has_web_conflict = saw_support && saw_refute;
        let web_status = TruthStatus::classify(
            web_truth,
            direct_web_steps.len() as u32,
            has_web_conflict,
        );

        if has_web_conflict {
            let note = format!(
                "Независимые веб-источники разошлись в оценке утверждения «{}» (f={:.2}, c={:.2}).",
                clean_claim, web_truth.frequency, web_truth.confidence
            );
            if !report
                .unresolved_conflicts
                .iter()
                .any(|c| c.contains(clean_claim))
            {
                report.unresolved_conflicts.push(note);
            }
        }

        if report.proof_chain.is_empty() && !direct_web_steps.is_empty() {
            report.proof_chain = direct_web_steps;
            report.confidence = web_truth.confidence;
            report.status = web_status;
            report.answer = format_truth_verdict_ru(
                clean_claim,
                web_truth,
                web_status,
                report.proof_chain.len(),
            );
        } else if saw_refute && !saw_support && report.status != TruthStatus::Refuted {
            report.proof_chain.extend(direct_web_steps);
            report.status = web_status;
            report.confidence = web_truth.confidence.max(report.confidence);
            report.answer = format_truth_verdict_ru(
                clean_claim,
                web_truth,
                web_status,
                report.proof_chain.len(),
            );
        }
    }

    Ok(report)
}

/// Truth Mode Web Verification convenience wrapper (delegates to lock-free two-phase helpers).
pub fn verify_claim_on_web(mind: &mut MuqaMind, claim: &str) -> Result<AnswerReport, String> {
    let clean_claim = claim.trim();
    if clean_claim.is_empty() {
        return Err("Пустое утверждение для проверки.".to_string());
    }

    let candidate_topics = extract_claim_candidate_topics(clean_claim);
    let explored_keys: HashSet<String> = mind
        .snapshot(2500, 0, 0)
        .nodes
        .into_iter()
        .filter(|n| n.explored_web)
        .map(|n| n.canonical)
        .collect();

    let topics_to_fetch: Vec<String> = candidate_topics
        .into_iter()
        .filter(|t| !explored_keys.contains(&normalize_concept_key(t)))
        .take(2)
        .collect();

    let bundle = fetch_claim_web_bundle(clean_claim, &topics_to_fetch);
    ingest_claim_web_bundle(mind, bundle)
}

fn format_truth_verdict_ru(
    claim: &str,
    truth: TruthValue,
    status: TruthStatus,
    evidence_count: usize,
) -> String {
    let label = match status {
        TruthStatus::VerifiedFact => "Подтверждено независимыми источниками",
        TruthStatus::StrongBelief => "Сильное подтверждение",
        TruthStatus::Hypothesis => "Предварительная гипотеза (требуются доп. источники)",
        TruthStatus::ContestedConflict => "Спорное утверждение: обнаружен конфликт источников",
        TruthStatus::Refuted => "Опровергнуто независимыми источниками",
    };
    format!(
        "{}: «{}» — NARS f={:.2}, c={:.2} (проверено свидетельств: {}).",
        label, claim, truth.frequency, truth.confidence, evidence_count
    )
}

fn translate_claim_tokens_to_en(claim: &str) -> String {
    let mut parts = Vec::new();
    for word in claim.split_whitespace() {
        let cleaned = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '/');
        if cleaned.eq_ignore_ascii_case("не") || cleaned.eq_ignore_ascii_case("нет") {
            parts.push("not".to_string());
            continue;
        }
        let mapped = ru_to_en_query(cleaned);
        if mapped != cleaned {
            parts.push(mapped);
        } else {
            parts.push(word.to_string());
        }
    }
    parts.join(" ")
}

fn select_best_summary(sources: &[FetchedSource]) -> String {
    let preferred = sources
        .iter()
        .find(|s| s.source_kind == SourceKind::WikipediaRu && !s.text.trim().is_empty())
        .or_else(|| sources.iter().find(|s| s.is_russian && !s.text.trim().is_empty()))
        .or_else(|| sources.iter().find(|s| !s.text.trim().is_empty()));

    match preferred {
        Some(src) => {
            let base = src.lead_summary.as_deref().unwrap_or(&src.text);
            let sents = split_sentences(base);
            if sents.is_empty() {
                truncate_chars(base, 360)
            } else {
                let joined = sents.into_iter().take(2).collect::<Vec<_>>().join(" ");
                truncate_chars(&joined, 360)
            }
        }
        None => String::new(),
    }
}

/// Unchained Mark II Multi-Source Fetcher:
/// Queries ALL applicable independent public knowledge APIs without artificial `< 3` caps:
/// 1. Russian Wikipedia
/// 2. English Wikipedia (using official langlink or RU->EN mapping)
/// 3. Wikidata Structured Knowledge Graph (`P31`, `P279`, `P361`, `P527`, `P2283`, `P1542`, `P178`/`P170`)
/// 4. OpenAlex Open Science API (250M+ peer-reviewed works + domain concepts)
/// 5. IETF Datatracker RFC API (protocol/network topics, published `rfc<digits>` only)
/// 6. arXiv Atom API (scientific/CS/hardware/math topics, exact title phrase match)
/// 7. DuckDuckGo Instant Answer API (independent non-Wikipedia fallback/corroborator)
fn fetch_multi_source_evidence(
    client: &PoliteHttpClient,
    topic: &str,
    category_hint: &str,
    include_github: bool,
) -> (Vec<FetchedSource>, bool) {
    let mut sources: Vec<FetchedSource> = Vec::new();
    let mut reached_any_api = false;

    // 1. Russian Wikipedia
    let mut en_langlink: Option<String> = None;
    match fetch_wikipedia_ru(client, topic) {
        FetchOutcome::Hit(src) => {
            reached_any_api = true;
            en_langlink = src.en_langlink.clone();
            sources.push(*src);
        }
        FetchOutcome::Empty => {
            reached_any_api = true;
        }
        FetchOutcome::NetworkError => {}
    }

    // 2. English Wikipedia
    let en_query = en_langlink
        .clone()
        .unwrap_or_else(|| ru_to_en_query(topic));
    match fetch_wikipedia_en(client, &en_query, en_langlink.as_deref()) {
        FetchOutcome::Hit(src) => {
            reached_any_api = true;
            sources.push(*src);
        }
        FetchOutcome::Empty => {
            reached_any_api = true;
        }
        FetchOutcome::NetworkError => {}
    }

    // 3. Wikidata Structured Knowledge Graph (universal across all human knowledge!)
    match fetch_wikidata(client, topic, category_hint, &en_query) {
        FetchOutcome::Hit(src) => {
            reached_any_api = true;
            sources.push(*src);
        }
        FetchOutcome::Empty => {
            reached_any_api = true;
        }
        FetchOutcome::NetworkError => {}
    }

    // 4. OpenAlex Open Science API (250M+ scholarly works & structured domain concepts!)
    match fetch_openalex(client, topic, category_hint, &en_query) {
        FetchOutcome::Hit(src) => {
            reached_any_api = true;
            sources.push(*src);
        }
        FetchOutcome::Empty => {
            reached_any_api = true;
        }
        FetchOutcome::NetworkError => {}
    }

    // 5. Primary Networking Standard: IETF Datatracker RFC API (strict published RFCs only!)
    if is_protocol_topic(topic, category_hint) {
        match fetch_ietf_rfc(client, topic, &en_query) {
            FetchOutcome::Hit(src) => {
                reached_any_api = true;
                sources.push(*src);
            }
            FetchOutcome::Empty => {
                reached_any_api = true;
            }
            FetchOutcome::NetworkError => {}
        }
    }

    // 6. Primary Scientific Literature: arXiv API (strict exact title phrase match!)
    if is_scientific_topic(topic, category_hint) {
        match fetch_arxiv(client, topic, &en_query) {
            FetchOutcome::Hit(src) => {
                reached_any_api = true;
                sources.push(*src);
            }
            FetchOutcome::Empty => {
                reached_any_api = true;
            }
            FetchOutcome::NetworkError => {}
        }
    }

    // 7. GitHub Public Open-Source Ecosystem Explorer (non-blocking optional host; skipped in claim checks!)
    if include_github && is_computing_or_tech_topic(topic, category_hint) {
        match fetch_github_repos(client, topic, category_hint, &en_query) {
            FetchOutcome::Hit(src) => {
                reached_any_api = true;
                sources.push(*src);
            }
            FetchOutcome::Empty => {
                reached_any_api = true;
            }
            FetchOutcome::NetworkError => {}
        }
    }

    // 8. DuckDuckGo Instant Answer API (only when independent of EN Wikipedia)
    let already_has_en_wiki = sources.iter().any(|s| s.source_kind == SourceKind::WikipediaEn);
    match fetch_duckduckgo(client, &en_query, already_has_en_wiki) {
        FetchOutcome::Hit(src) => {
            reached_any_api = true;
            sources.push(*src);
        }
        FetchOutcome::Empty => {
            reached_any_api = true;
        }
        FetchOutcome::NetworkError => {}
    }

    (sources, reached_any_api)
}

enum FetchOutcome {
    Hit(Box<FetchedSource>),
    Empty,
    NetworkError,
}

/// Prioritize exact title matches for slash- or version-qualified queries (`HTTP/3`, `HTTP/2`,
/// `IPv6`, `TLS 1.3`, `x86_64`) before falling back to Wikipedia's default search order.
pub(crate) fn rank_wiki_search_titles(query: &str, titles: Vec<String>) -> Vec<String> {
    let q_clean = query.trim();
    let q_key = normalize_concept_key(q_clean);
    let has_slash_or_digit = q_clean.contains('/') || q_clean.chars().any(|c| c.is_ascii_digit());

    let mut ranked: Vec<(u8, usize, String)> = titles
        .into_iter()
        .enumerate()
        .map(|(orig_idx, title)| {
            let t_key = normalize_concept_key(&title);
            let tier = if title.eq_ignore_ascii_case(q_clean) || t_key == q_key {
                0
            } else if has_slash_or_digit && contains_whole_term(&title, q_clean) {
                1
            } else {
                2
            };
            (tier, orig_idx, title)
        })
        .collect();

    ranked.sort_by_key(|(tier, orig_idx, _)| (*tier, *orig_idx));
    ranked.into_iter().map(|(_, _, title)| title).collect()
}

fn fetch_wikipedia_ru(client: &PoliteHttpClient, query: &str) -> FetchOutcome {
    let encoded = urlencoding::encode(query);
    let search_url = format!(
        "https://ru.wikipedia.org/w/api.php?action=query&list=search&srsearch={}&srlimit=5&format=json&utf8=1",
        encoded
    );
    let search_json = match client.get_json(&search_url) {
        Ok(v) => v,
        Err(reached) => {
            return if reached {
                FetchOutcome::Empty
            } else {
                FetchOutcome::NetworkError
            };
        }
    };

    let titles = rank_wiki_search_titles(query, extract_wiki_search_titles(&search_json));
    if titles.is_empty() {
        return FetchOutcome::Empty;
    }

    for title in titles {
        let underscored = title.replace(' ', "_");
        let slug = urlencoding::encode(&underscored).into_owned();
        let summary_url = format!("https://ru.wikipedia.org/api/rest_v1/page/summary/{}", slug);
        let Ok(summary_json) = client.get_json(&summary_url) else {
            continue;
        };
        if summary_json["type"].as_str() == Some("disambiguation") {
            continue;
        }
        let extract = summary_json["extract"].as_str().unwrap_or("").trim();
        if extract.chars().count() < 30 {
            continue;
        }
        let canonical_uri = summary_json["content_urls"]["desktop"]["page"]
            .as_str()
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("https://ru.wikipedia.org/wiki/{}", slug));

        // Single combined MediaWiki call: deep 4200-char plain-text extract + official EN langlink + 100 outgoing links!
        let meta_url = format!(
            "https://ru.wikipedia.org/w/api.php?action=query&titles={}&prop=extracts|langlinks|links&explaintext=1&exchars=4200&lllang=en&pllimit=100&plnamespace=0&format=json&utf8=1",
            urlencoding::encode(&title)
        );
        let (deep_extract, en_langlink, discovered_links) = match client.get_json(&meta_url) {
            Ok(meta_json) => parse_wiki_deep_extract_langlink_and_links(&meta_json),
            Err(_) => (None, None, Vec::new()),
        };

        let clean_lead = strip_combining_marks(extract);
        let body_text = deep_extract
            .map(|d| clean_mediawiki_extract(&d))
            .filter(|d| d.chars().count() > clean_lead.chars().count())
            .unwrap_or_else(|| clean_lead.clone());

        return FetchOutcome::Hit(Box::new(FetchedSource {
            source_kind: SourceKind::WikipediaRu,
            source_label: "Википедия (RU)".to_string(),
            source_uri: canonical_uri,
            title,
            text: body_text,
            lead_summary: Some(clean_lead),
            is_russian: true,
            base_confidence: 0.52,
            structured_facts: Vec::new(),
            discovered_links,
            neighbor_priority_bonus: 0,
            en_langlink,
        }));
    }

    FetchOutcome::Empty
}

fn fetch_wikipedia_en(
    client: &PoliteHttpClient,
    query: &str,
    exact_en_title: Option<&str>,
) -> FetchOutcome {
    let mut candidate_titles: Vec<String> = Vec::new();
    let mut reached = false;

    if let Some(exact) = exact_en_title {
        if !exact.trim().is_empty() {
            candidate_titles.push(exact.trim().to_string());
        }
    }

    if candidate_titles.is_empty() {
        let encoded = urlencoding::encode(query);
        let search_url = format!(
            "https://en.wikipedia.org/w/api.php?action=query&list=search&srsearch={}&srlimit=5&format=json&utf8=1",
            encoded
        );
        match client.get_json(&search_url) {
            Ok(v) => {
                reached = true;
                candidate_titles.extend(rank_wiki_search_titles(
                    query,
                    extract_wiki_search_titles(&v),
                ));
            }
            Err(r) => {
                return if r {
                    FetchOutcome::Empty
                } else {
                    FetchOutcome::NetworkError
                };
            }
        }
    }

    for title in candidate_titles {
        let underscored = title.replace(' ', "_");
        let slug = urlencoding::encode(&underscored).into_owned();
        let summary_url = format!("https://en.wikipedia.org/api/rest_v1/page/summary/{}", slug);
        match client.get_json(&summary_url) {
            Ok(summary_json) => {
                reached = true;
                if summary_json["type"].as_str() == Some("disambiguation") {
                    continue;
                }
                let extract = summary_json["extract"].as_str().unwrap_or("").trim();
                if extract.chars().count() < 30 {
                    continue;
                }
                let canonical_uri = summary_json["content_urls"]["desktop"]["page"]
                    .as_str()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("https://en.wikipedia.org/wiki/{}", slug));

                // Fetch deeper 4200-char plain-text EN article body alongside the REST summary
                let deep_url = format!(
                    "https://en.wikipedia.org/w/api.php?action=query&titles={}&prop=extracts&explaintext=1&exchars=4200&format=json&utf8=1",
                    urlencoding::encode(&title)
                );
                let deep_text = match client.get_json(&deep_url) {
                    Ok(deep_json) => parse_wiki_deep_extract_langlink_and_links(&deep_json).0,
                    Err(_) => None,
                };
                let body_text = deep_text
                    .map(|d| clean_mediawiki_extract(&d))
                    .filter(|d| d.chars().count() > extract.chars().count())
                    .unwrap_or_else(|| extract.to_string());

                return FetchOutcome::Hit(Box::new(FetchedSource {
                    source_kind: SourceKind::WikipediaEn,
                    source_label: "Wikipedia (EN)".to_string(),
                    source_uri: canonical_uri,
                    title,
                    text: body_text,
                    lead_summary: Some(extract.to_string()),
                    is_russian: false,
                    base_confidence: 0.54,
                    structured_facts: Vec::new(),
                    discovered_links: Vec::new(),
                    neighbor_priority_bonus: 0,
                    en_langlink: None,
                }));
            }
            Err(r) => {
                if r {
                    reached = true;
                }
            }
        }
    }

    if reached {
        FetchOutcome::Empty
    } else {
        FetchOutcome::NetworkError
    }
}

// ================================================================================================
// Mark II Source 1: Wikidata Structured Knowledge Graph
// ================================================================================================

/// Select the best non-disambiguation Wikidata Q-ID from `wbsearchentities` JSON.
pub(crate) fn parse_wikidata_search_qid(json: &Value, query: &str) -> Option<String> {
    let arr = json["search"].as_array()?;
    let q_key = normalize_concept_key(query);
    let mut fallback: Option<String> = None;

    for item in arr {
        let id = item["id"].as_str().unwrap_or("").trim();
        if !id.starts_with('Q') {
            continue;
        }
        let desc = item["description"].as_str().unwrap_or("").to_lowercase();
        if desc.contains("disambiguation")
            || desc.contains("значений")
            || desc.contains("wikimedia")
            || desc.contains("викимедиа")
            || desc.contains("шаблон")
            || desc.contains("категория")
        {
            continue;
        }
        let label = item["label"].as_str().unwrap_or("").trim();
        if label.eq_ignore_ascii_case(query.trim()) || normalize_concept_key(label) == q_key {
            return Some(id.to_string());
        }
        if fallback.is_none() {
            fallback = Some(id.to_string());
        }
    }
    fallback
}

/// Extract target structured property claims (`P31`, `P279`, `P361`, `P527`, `P2283`, `P1542`, `P178`, `P170`)
/// from a `wbgetentities` entity JSON object.
pub(crate) fn parse_wikidata_entity_claims(
    entity: &Value,
) -> (Option<String>, Option<String>, Vec<WikidataRawClaim>) {
    let label = entity["labels"]["ru"]["value"]
        .as_str()
        .or_else(|| entity["labels"]["en"]["value"].as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let description = entity["descriptions"]["ru"]["value"]
        .as_str()
        .or_else(|| entity["descriptions"]["en"]["value"].as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    const PROPERTY_MAP: &[(&str, &str, RelationPredicate, bool)] = &[
        ("P31", "экземпляр класса", RelationPredicate::IsA, false),
        ("P279", "подкласс от", RelationPredicate::IsA, false),
        ("P361", "часть от", RelationPredicate::PartOf, false),
        ("P527", "состоит из", RelationPredicate::PartOf, true),
        ("P2283", "использует", RelationPredicate::Uses, false),
        ("P1542", "имеет следствие", RelationPredicate::Causes, false),
        ("P178", "разработчик", RelationPredicate::RelatedTo, false),
        ("P170", "создатель", RelationPredicate::RelatedTo, false),
    ];

    let mut raw_claims = Vec::new();
    let Some(claims_obj) = entity["claims"].as_object() else {
        return (label, description, raw_claims);
    };

    for &(prop_id, prop_ru, predicate, reverse) in PROPERTY_MAP {
        let Some(statements) = claims_obj.get(prop_id).and_then(|v| v.as_array()) else {
            continue;
        };
        let mut taken = 0usize;
        for stmt in statements {
            if taken >= 3 || raw_claims.len() >= 18 {
                break;
            }
            if stmt["rank"].as_str() == Some("deprecated") {
                continue;
            }
            let Some(target_qid) = stmt["mainsnak"]["datavalue"]["value"]["id"].as_str() else {
                continue;
            };
            if !target_qid.starts_with('Q') {
                continue;
            }
            raw_claims.push(WikidataRawClaim {
                property_id: prop_id,
                property_ru: prop_ru,
                predicate,
                reverse,
                target_qid: target_qid.to_string(),
            });
            taken += 1;
        }
    }

    (label, description, raw_claims)
}

/// Parse a batch `wbgetentities` response into `QID -> preferred Russian/English label`.
pub(crate) fn parse_wikidata_batch_labels(json: &Value) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(entities) = json["entities"].as_object() else {
        return map;
    };
    for (qid, ent) in entities {
        let label = ent["labels"]["ru"]["value"]
            .as_str()
            .or_else(|| ent["labels"]["en"]["value"].as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Some(lbl) = label {
            map.insert(qid.clone(), lbl);
        }
    }
    map
}

/// Materialize clean `ExtractedFact`s and semantic neighbor links from Wikidata claims + batch labels.
pub(crate) fn build_wikidata_facts(
    topic: &str,
    topic_category: &str,
    qid: &str,
    raw_claims: &[WikidataRawClaim],
    label_map: &HashMap<String, String>,
) -> (Vec<ExtractedFact>, Vec<String>, Vec<String>) {
    let mut facts = Vec::new();
    let mut neighbors = Vec::new();
    let mut prose_lines = Vec::new();
    let mut seen_edges: HashSet<(String, &'static str, String)> = HashSet::new();
    let topic_key = normalize_concept_key(topic);

    for claim in raw_claims {
        let Some(raw_label) = label_map.get(&claim.target_qid) else {
            continue;
        };
        let lower_lbl = raw_label.to_lowercase();
        // Skip abstract Wikidata meta-ontology classes
        if lower_lbl.contains("wikimedia")
            || lower_lbl.contains("викимедиа")
            || matches!(
                lower_lbl.as_str(),
                "entity" | "сущность" | "class" | "класс" | "object" | "type" | "concept"
            )
        {
            continue;
        }
        let Some(cleaned) = clean_concept_phrase(raw_label) else {
            continue;
        };
        let target_name = canonicalize_cross_lingual_object(&cleaned);
        let target_key = normalize_concept_key(&target_name);
        if target_key.is_empty() || target_key == topic_key {
            continue;
        }

        let target_cat = infer_category(&target_name).to_string();
        let (subj, subj_cat, obj, obj_cat) = if claim.reverse {
            (
                target_name.clone(),
                target_cat.clone(),
                topic.to_string(),
                topic_category.to_string(),
            )
        } else {
            (
                topic.to_string(),
                topic_category.to_string(),
                target_name.clone(),
                target_cat.clone(),
            )
        };

        let edge_key = (
            normalize_concept_key(&subj),
            claim.predicate.as_str(),
            normalize_concept_key(&obj),
        );
        if seen_edges.insert(edge_key) {
            let excerpt = format!(
                "Wikidata ({}, {} — {}): «{}» {} «{}».",
                qid,
                claim.property_id,
                claim.property_ru,
                subj,
                claim.predicate.display_ru(),
                obj
            );
            prose_lines.push(format!("{} {} {}.", subj, claim.predicate.display_ru(), obj));
            facts.push(ExtractedFact {
                subject: subj,
                subject_category: subj_cat,
                predicate: claim.predicate,
                object: obj,
                object_category: obj_cat,
                frequency: 0.94,
                excerpt,
            });
            neighbors.push(target_name);
        }
    }

    (facts, neighbors, prose_lines)
}

fn fetch_wikidata(
    client: &PoliteHttpClient,
    topic: &str,
    category_hint: &str,
    en_query: &str,
) -> FetchOutcome {
    let mut reached = false;

    // 1. Search RU first, fallback to EN if empty
    let ru_url = format!(
        "https://www.wikidata.org/w/api.php?action=wbsearchentities&search={}&language=ru&uselang=ru&format=json&limit=3",
        urlencoding::encode(topic)
    );
    let mut qid = match client.get_json(&ru_url) {
        Ok(v) => {
            reached = true;
            parse_wikidata_search_qid(&v, topic)
        }
        Err(r) => {
            if r {
                reached = true;
            }
            None
        }
    };

    if qid.is_none() && !en_query.trim().is_empty() {
        let en_url = format!(
            "https://www.wikidata.org/w/api.php?action=wbsearchentities&search={}&language=en&uselang=ru&format=json&limit=3",
            urlencoding::encode(en_query)
        );
        match client.get_json(&en_url) {
            Ok(v) => {
                reached = true;
                qid = parse_wikidata_search_qid(&v, en_query);
            }
            Err(r) => {
                if r {
                    reached = true;
                }
            }
        }
    }

    let Some(qid) = qid else {
        return if reached {
            FetchOutcome::Empty
        } else {
            FetchOutcome::NetworkError
        };
    };

    // 2. Fetch entity labels, descriptions & structured claims
    let entity_url = format!(
        "https://www.wikidata.org/w/api.php?action=wbgetentities&ids={}&props=labels|descriptions|claims&languages=ru|en&format=json",
        urlencoding::encode(&qid)
    );
    let entity_json = match client.get_json(&entity_url) {
        Ok(v) => v,
        Err(r) => {
            return if r {
                FetchOutcome::Empty
            } else {
                FetchOutcome::NetworkError
            };
        }
    };

    let entity = &entity_json["entities"][&qid];
    let (label_opt, desc_opt, raw_claims) = parse_wikidata_entity_claims(entity);
    if raw_claims.is_empty() && desc_opt.is_none() {
        return FetchOutcome::Empty;
    }

    // 3. Resolve ALL referenced Q-ID labels in ONE single batch call!
    let mut unique_qids: Vec<String> = Vec::new();
    let mut seen_q: HashSet<String> = HashSet::new();
    for c in &raw_claims {
        if seen_q.insert(c.target_qid.clone()) {
            unique_qids.push(c.target_qid.clone());
        }
    }

    let label_map = if !unique_qids.is_empty() {
        let batch_ids = unique_qids.join("|");
        let batch_url = format!(
            "https://www.wikidata.org/w/api.php?action=wbgetentities&ids={}&props=labels&languages=ru|en&format=json",
            urlencoding::encode(&batch_ids)
        );
        match client.get_json(&batch_url) {
            Ok(v) => parse_wikidata_batch_labels(&v),
            Err(_) => HashMap::new(),
        }
    } else {
        HashMap::new()
    };

    let (structured_facts, neighbors, prose_lines) =
        build_wikidata_facts(topic, category_hint, &qid, &raw_claims, &label_map);
    if structured_facts.is_empty() && desc_opt.is_none() {
        return FetchOutcome::Empty;
    }

    let title = label_opt.unwrap_or_else(|| topic.to_string());
    let mut text_parts = Vec::new();
    if let Some(desc) = desc_opt {
        text_parts.push(format!("{} — {}.", title, desc));
    }
    text_parts.extend(prose_lines);
    let text = text_parts.join(" ");
    let is_russian = text.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));

    FetchOutcome::Hit(Box::new(FetchedSource {
        source_kind: SourceKind::Wikidata,
        source_label: format!("Wikidata ({})", qid),
        source_uri: format!("https://www.wikidata.org/wiki/{}", qid),
        title,
        text,
        lead_summary: None,
        is_russian,
        base_confidence: 0.72,
        structured_facts,
        discovered_links: neighbors,
        neighbor_priority_bonus: 6,
        en_langlink: None,
    }))
}

// ================================================================================================
// Mark II/III Source 2: OpenAlex Open Science API (250M+ Peer-Reviewed Works + Abstracts!)
// ================================================================================================

/// Reconstruct clean plain-text abstract from OpenAlex's `abstract_inverted_index` JSON map
/// (`{ "word": [pos0, pos1, ...], ... }`). Capped safely at 600 word positions.
pub(crate) fn reconstruct_openalex_abstract(val: &Value) -> Option<String> {
    let map = val.as_object()?;
    if map.is_empty() {
        return None;
    }
    let mut positioned: Vec<(usize, &str)> = Vec::new();
    for (word, positions) in map {
        let Some(arr) = positions.as_array() else {
            continue;
        };
        for pos_val in arr {
            if let Some(pos) = pos_val.as_u64() {
                if pos <= 600 {
                    positioned.push((pos as usize, word.as_str()));
                }
            }
        }
    }
    if positioned.is_empty() {
        return None;
    }
    positioned.sort_by_key(|(pos, _)| *pos);
    let rebuilt = positioned
        .into_iter()
        .map(|(_, w)| w)
        .collect::<Vec<_>>()
        .join(" ");
    let trimmed = rebuilt.trim();
    if trimmed.chars().count() < 25 {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Strictly select a title-relevant OpenAlex scholarly work, extract up to 3 high-score (`>= 0.45`)
/// scientific domain concepts, and reconstruct its peer-reviewed scientific abstract when present.
pub(crate) fn parse_openalex_relevant_work(
    json: &Value,
    topic: &str,
    en_query: &str,
) -> Option<OpenAlexWork> {
    let results = json["results"].as_array()?;
    let topic_key = normalize_concept_key(topic);
    let en_key = normalize_concept_key(en_query);

    let mut key_tokens = extract_content_tokens(en_query);
    key_tokens.retain(|t| !matches!(t.as_str(), "system" | "method" | "study" | "analysis"));
    if key_tokens.is_empty() {
        key_tokens = extract_content_tokens(en_query);
    }

    for work in results {
        let id = work["id"].as_str().unwrap_or("").trim();
        let title = work["title"].as_str().unwrap_or("").trim();
        if id.is_empty() || title.is_empty() {
            continue;
        }

        // Strict title relevance gate!
        let exact_hit =
            contains_whole_term(title, en_query) || contains_whole_term(title, topic);
        let token_hits = key_tokens
            .iter()
            .filter(|tok| contains_whole_term(title, tok))
            .count();
        let multi_token_hit =
            !key_tokens.is_empty() && (token_hits == key_tokens.len() || token_hits >= 2);
        if !exact_hit && !multi_token_hit {
            continue;
        }

        let publication_year = work["publication_year"].as_i64();
        let abstract_text = reconstruct_openalex_abstract(&work["abstract_inverted_index"]);
        let mut concepts: Vec<(String, f64)> = Vec::new();
        let mut seen = HashSet::new();
        seen.insert(topic_key.clone());
        seen.insert(en_key.clone());

        if let Some(concept_arr) = work["concepts"].as_array() {
            let mut scored: Vec<(f64, String)> = concept_arr
                .iter()
                .filter_map(|c| {
                    let name = c["display_name"].as_str()?.trim();
                    let score = c["score"].as_f64()?;
                    if score < 0.45 {
                        return None;
                    }
                    let clean = clean_concept_phrase(name)?;
                    Some((score, canonicalize_cross_lingual_object(&clean)))
                })
                .collect();
            scored.sort_by(|a, b| b.0.total_cmp(&a.0));

            for (score, name) in scored {
                if concepts.len() >= 3 {
                    break;
                }
                let k = normalize_concept_key(&name);
                if seen.insert(k) {
                    concepts.push((name, score));
                }
            }
        }

        if !concepts.is_empty() || abstract_text.is_some() {
            return Some(OpenAlexWork {
                id: id.to_string(),
                title: title.to_string(),
                publication_year,
                concepts,
                abstract_text,
            });
        }
    }

    None
}

fn fetch_openalex(
    client: &PoliteHttpClient,
    topic: &str,
    category_hint: &str,
    en_query: &str,
) -> FetchOutcome {
    let encoded = urlencoding::encode(en_query);
    let url = format!(
        "https://api.openalex.org/works?search={}&per-page=3&select=id,title,publication_year,concepts,abstract_inverted_index",
        encoded
    );
    let json = match client.get_json(&url) {
        Ok(v) => v,
        Err(reached) => {
            return if reached {
                FetchOutcome::Empty
            } else {
                FetchOutcome::NetworkError
            };
        }
    };

    let Some(work) = parse_openalex_relevant_work(&json, topic, en_query) else {
        return FetchOutcome::Empty;
    };

    let year_str = work
        .publication_year
        .map(|y| y.to_string())
        .unwrap_or_else(|| "n.d.".to_string());

    let mut structured_facts = Vec::new();
    let mut neighbors = Vec::new();
    let mut concept_names = Vec::new();

    for (concept_name, score) in &work.concepts {
        let freq = (0.78 + 0.16 * score.clamp(0.0, 1.0)).min(0.94);
        let excerpt = format!(
            "OpenAlex ({}): «{}» — научный концепт «{}» (релевантность {:.2}).",
            year_str, work.title, concept_name, score
        );
        structured_facts.push(ExtractedFact {
            subject: topic.to_string(),
            subject_category: category_hint.to_string(),
            predicate: RelationPredicate::RelatedTo,
            object: concept_name.clone(),
            object_category: infer_category(concept_name).to_string(),
            frequency: freq,
            excerpt,
        });
        neighbors.push(concept_name.clone());
        concept_names.push(concept_name.clone());
    }

    // Extract real scientific facts from the reconstructed OpenAlex abstract (strict topic guard!)
    if let Some(abs) = &work.abstract_text {
        let extracted = extract_facts_from_text_with_options(topic, category_hint, abs, true);
        for fact in extracted.facts.into_iter().take(6) {
            structured_facts.push(fact);
        }
        for (cname, _) in extracted.linked_concepts.into_iter().take(6) {
            neighbors.push(cname);
        }
    }

    let text = match &work.abstract_text {
        Some(abs) => format!("{} ({}). {}", work.title, year_str, abs),
        None => format!(
            "{} ({}): {} relates to {}.",
            work.title,
            year_str,
            en_query,
            concept_names.join(", ")
        ),
    };

    FetchOutcome::Hit(Box::new(FetchedSource {
        source_kind: SourceKind::OpenAlex,
        source_label: format!("OpenAlex ({})", year_str),
        source_uri: work.id,
        title: work.title,
        text,
        lead_summary: None,
        is_russian: false,
        base_confidence: 0.66,
        structured_facts,
        discovered_links: neighbors,
        neighbor_priority_bonus: 5,
        en_langlink: None,
    }))
}

// ================================================================================================
// Mark III Source 3: GitHub Public Open-Source Ecosystem Explorer
// ================================================================================================

/// Strictly parse relevant public GitHub repositories (`stargazers_count >= 50`, name or description
/// matching `topic` / `en_query`) for computing/software/protocol/AI/security/hardware topics.
pub(crate) fn parse_github_relevant_repos(
    json: &Value,
    topic: &str,
    en_query: &str,
) -> Vec<GitHubRepoInfo> {
    let Some(items) = json["items"].as_array() else {
        return Vec::new();
    };

    let mut key_tokens = extract_content_tokens(en_query);
    key_tokens.retain(|t| !matches!(t.as_str(), "system" | "library" | "framework" | "tool"));
    if key_tokens.is_empty() {
        key_tokens = extract_content_tokens(en_query);
    }

    let mut out = Vec::new();
    for item in items {
        if out.len() >= 2 {
            break;
        }
        let full_name = item["full_name"].as_str().unwrap_or("").trim();
        let repo_name = item["name"].as_str().unwrap_or("").trim();
        let html_url = item["html_url"].as_str().unwrap_or("").trim();
        let description = item["description"].as_str().unwrap_or("").trim();
        let stars = item["stargazers_count"].as_u64().unwrap_or(0);
        if full_name.is_empty() || html_url.is_empty() || stars < 50 {
            continue;
        }

        let combined_meta = format!("{} {}", repo_name, description);
        let exact_hit = contains_whole_term(&combined_meta, topic)
            || contains_whole_term(&combined_meta, en_query);
        let token_hits = key_tokens
            .iter()
            .filter(|tok| contains_whole_term(&combined_meta, tok))
            .count();
        let multi_hit =
            !key_tokens.is_empty() && (token_hits == key_tokens.len() || token_hits >= 2);
        if !exact_hit && !multi_hit {
            continue;
        }

        let language = item["language"]
            .as_str()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let topics = item["topics"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|t| t.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .take(5)
                    .collect()
            })
            .unwrap_or_default();

        out.push(GitHubRepoInfo {
            full_name: full_name.to_string(),
            html_url: html_url.to_string(),
            description: description.to_string(),
            language,
            stars,
            topics,
        });
    }
    out
}

fn fetch_github_repos(
    client: &PoliteHttpClient,
    topic: &str,
    category_hint: &str,
    en_query: &str,
) -> FetchOutcome {
    let search_q = format!("{} in:name,description", en_query);
    let url = format!(
        "https://api.github.com/search/repositories?q={}&sort=stars&per_page=2",
        urlencoding::encode(&search_q)
    );
    let json = match client.get_json_nonblocking(&url, Some("application/vnd.github+json")) {
        Ok(v) => v,
        Err(reached) => {
            return if reached {
                FetchOutcome::Empty
            } else {
                FetchOutcome::NetworkError
            };
        }
    };

    let repos = parse_github_relevant_repos(&json, topic, en_query);
    let Some(primary) = repos.first() else {
        return FetchOutcome::Empty;
    };

    let mut structured_facts = Vec::new();
    let mut neighbors = Vec::new();
    let mut text_lines = Vec::new();
    let topic_key = normalize_concept_key(topic);

    for repo in &repos {
        let lang_note = repo
            .language
            .as_deref()
            .map(|l| format!(", язык: {}", l))
            .unwrap_or_default();
        let desc_snippet = truncate_chars(&repo.description, 150);
        let excerpt = format!(
            "GitHub ({}, ★{}{}): {}",
            repo.full_name, repo.stars, lang_note, desc_snippet
        );

        // Relate topic to real open-source implementation ecosystem (language + clean topic tags)
        if let Some(lang) = &repo.language {
            if let Some(clean_lang) = clean_concept_phrase(lang) {
                if normalize_concept_key(&clean_lang) != topic_key {
                    structured_facts.push(ExtractedFact {
                        subject: topic.to_string(),
                        subject_category: category_hint.to_string(),
                        predicate: RelationPredicate::RelatedTo,
                        object: clean_lang.clone(),
                        object_category: "software".to_string(),
                        frequency: 0.86,
                        excerpt: excerpt.clone(),
                    });
                    neighbors.push(clean_lang);
                }
            }
        }

        for raw_tag in repo.topics.iter().take(3) {
            let spaced = raw_tag.replace('-', " ");
            if let Some(clean_tag) = clean_concept_phrase(&spaced) {
                let canon = canonicalize_cross_lingual_object(&clean_tag);
                if normalize_concept_key(&canon) != topic_key {
                    structured_facts.push(ExtractedFact {
                        subject: topic.to_string(),
                        subject_category: category_hint.to_string(),
                        predicate: RelationPredicate::RelatedTo,
                        object: canon.clone(),
                        object_category: infer_category(&canon).to_string(),
                        frequency: 0.84,
                        excerpt: format!("GitHub ({}, ★{}): тег экосистемы «{}».", repo.full_name, repo.stars, canon),
                    });
                    neighbors.push(canon);
                }
            }
        }

        if !repo.description.is_empty() {
            text_lines.push(format!("{}: {}", repo.full_name, repo.description));
            let extracted =
                extract_facts_from_text_with_options(topic, category_hint, &repo.description, true);
            for f in extracted.facts.into_iter().take(2) {
                structured_facts.push(f);
            }
        }
    }

    if structured_facts.is_empty() {
        return FetchOutcome::Empty;
    }

    FetchOutcome::Hit(Box::new(FetchedSource {
        source_kind: SourceKind::GitHubRepo,
        source_label: format!("GitHub ({})", primary.full_name),
        source_uri: primary.html_url.clone(),
        title: primary.full_name.clone(),
        text: text_lines.join(" "),
        lead_summary: None,
        is_russian: false,
        base_confidence: 0.68,
        structured_facts,
        discovered_links: neighbors,
        neighbor_priority_bonus: 4,
        en_langlink: None,
    }))
}

// ================================================================================================
// IETF RFC, arXiv & DuckDuckGo Sources
// ================================================================================================

/// Strict C2 IETF RFC relevance filter: ONLY accepts published `rfc<digits>` documents
/// (NEVER `slides-*`, `draft-*`, etc.) whose title contains at least one key topic token!
pub(crate) fn select_relevant_rfc_doc<'a>(
    objects: &'a [Value],
    topic: &str,
    en_query: &str,
) -> Option<&'a Value> {
    let mut key_tokens = extract_content_tokens(en_query);
    for t in extract_content_tokens(topic) {
        if !key_tokens.contains(&t) {
            key_tokens.push(t);
        }
    }
    key_tokens
        .retain(|t| !matches!(t.as_str(), "protocol" | "suite" | "system" | "internet" | "network"));
    if key_tokens.is_empty() {
        key_tokens = extract_content_tokens(en_query);
    }

    for doc in objects {
        let name = doc["name"].as_str().unwrap_or("").trim();
        let lower_name = name.to_lowercase();
        let Some(rest) = lower_name.strip_prefix("rfc") else {
            continue;
        };
        if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }

        let title = doc["title"].as_str().unwrap_or("").trim();
        if title.is_empty() {
            continue;
        }

        let title_matches = contains_whole_term(title, topic)
            || contains_whole_term(title, en_query)
            || key_tokens.iter().any(|tok| contains_whole_term(title, tok));
        if title_matches {
            return Some(doc);
        }
    }
    None
}

fn fetch_ietf_rfc(client: &PoliteHttpClient, topic: &str, en_query: &str) -> FetchOutcome {
    let encoded = urlencoding::encode(en_query);
    let url = format!(
        "https://datatracker.ietf.org/api/v1/doc/document/?name__startswith=rfc&search={}&limit=5&format=json",
        encoded
    );
    let json = match client.get_json(&url) {
        Ok(v) => v,
        Err(reached) => {
            return if reached {
                FetchOutcome::Empty
            } else {
                FetchOutcome::NetworkError
            };
        }
    };

    let Some(objects) = json["objects"].as_array() else {
        return FetchOutcome::Empty;
    };

    let Some(doc) = select_relevant_rfc_doc(objects, topic, en_query) else {
        return FetchOutcome::Empty;
    };

    let name = doc["name"].as_str().unwrap_or("").trim();
    let title = doc["title"].as_str().unwrap_or("").trim();
    let abstract_text = doc["abstract"].as_str().unwrap_or("").trim();
    if name.is_empty() || title.is_empty() {
        return FetchOutcome::Empty;
    }

    let combined = if abstract_text.is_empty() {
        format!("IETF standard {} ({}).", name.to_uppercase(), title)
    } else {
        format!(
            "IETF standard {} ({}). {}",
            name.to_uppercase(),
            title,
            abstract_text
        )
    };

    FetchOutcome::Hit(Box::new(FetchedSource {
        source_kind: SourceKind::RfcStandard,
        source_label: format!("IETF {}", name.to_uppercase()),
        source_uri: format!("https://datatracker.ietf.org/doc/{}/", name),
        title: title.to_string(),
        text: combined,
        lead_summary: None,
        is_russian: false,
        base_confidence: 0.72,
        structured_facts: Vec::new(),
        discovered_links: Vec::new(),
        neighbor_priority_bonus: 0,
        en_langlink: None,
    }))
}

/// Strict C2 arXiv relevance filter: paper `<title>` MUST contain the exact `en_query` or `topic`
/// whole-word/phrase (eliminating off-topic papers like VR sensory illusions for `"GPU"`!).
pub(crate) fn select_relevant_arxiv_entry(
    entries: &[ArxivEntry],
    topic: &str,
    en_query: &str,
) -> Option<ArxivEntry> {
    for entry in entries {
        if contains_whole_term(&entry.title, en_query) || contains_whole_term(&entry.title, topic) {
            return Some(entry.clone());
        }
    }
    None
}

fn fetch_arxiv(client: &PoliteHttpClient, topic: &str, en_query: &str) -> FetchOutcome {
    let quoted_query = format!("ti:\"{}\"", en_query.replace('"', ""));
    let encoded = urlencoding::encode(&quoted_query);
    let url = format!(
        "https://export.arxiv.org/api/query?search_query={}&max_results=3",
        encoded
    );
    let xml = match client.get_text(&url) {
        Ok(s) => s,
        Err(reached) => {
            return if reached {
                FetchOutcome::Empty
            } else {
                FetchOutcome::NetworkError
            };
        }
    };

    let entries = parse_arxiv_atom_xml(&xml);
    let Some(chosen) = select_relevant_arxiv_entry(&entries, topic, en_query) else {
        return FetchOutcome::Empty;
    };

    let combined = format!("{}. {}", chosen.title, chosen.summary);
    FetchOutcome::Hit(Box::new(FetchedSource {
        source_kind: SourceKind::ArxivPaper,
        source_label: "arXiv".to_string(),
        source_uri: chosen.id,
        title: chosen.title,
        text: combined,
        lead_summary: None,
        is_russian: false,
        base_confidence: 0.65,
        structured_facts: Vec::new(),
        discovered_links: Vec::new(),
        neighbor_priority_bonus: 0,
        en_langlink: None,
    }))
}

fn fetch_duckduckgo(
    client: &PoliteHttpClient,
    en_query: &str,
    already_has_en_wiki: bool,
) -> FetchOutcome {
    let encoded = urlencoding::encode(en_query);
    let url = format!(
        "https://api.duckduckgo.com/?q={}&format=json&no_html=1&skip_disambig=1",
        encoded
    );
    let json = match client.get_json(&url) {
        Ok(v) => v,
        Err(reached) => {
            return if reached {
                FetchOutcome::Empty
            } else {
                FetchOutcome::NetworkError
            };
        }
    };

    let abstract_text = json["AbstractText"].as_str().unwrap_or("").trim();
    let abstract_source = json["AbstractSource"].as_str().unwrap_or("").trim();
    let abstract_url = json["AbstractURL"].as_str().unwrap_or("").trim();
    let heading = json["Heading"].as_str().unwrap_or(en_query).trim();

    if abstract_text.chars().count() < 30 {
        return FetchOutcome::Empty;
    }

    if already_has_en_wiki
        && (abstract_source.eq_ignore_ascii_case("Wikipedia")
            || abstract_url.contains("wikipedia.org"))
    {
        return FetchOutcome::Empty;
    }

    let source_uri = if !abstract_url.is_empty() {
        abstract_url.to_string()
    } else {
        format!("https://duckduckgo.com/?q={}", encoded)
    };
    let label = if abstract_source.is_empty() {
        "DuckDuckGo Instant Answer".to_string()
    } else {
        format!("DuckDuckGo ({})", abstract_source)
    };

    FetchOutcome::Hit(Box::new(FetchedSource {
        source_kind: SourceKind::TechnicalDoc,
        source_label: label,
        source_uri,
        title: heading.to_string(),
        text: abstract_text.to_string(),
        lead_summary: None,
        is_russian: false,
        base_confidence: 0.48,
        structured_facts: Vec::new(),
        discovered_links: Vec::new(),
        neighbor_priority_bonus: 0,
        en_langlink: None,
    }))
}

fn extract_wiki_search_titles(json: &Value) -> Vec<String> {
    json["query"]["search"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item["title"].as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn parse_wiki_deep_extract_langlink_and_links(
    json: &Value,
) -> (Option<String>, Option<String>, Vec<String>) {
    let Some(pages) = json["query"]["pages"].as_object() else {
        return (None, None, Vec::new());
    };
    let mut extract = None;
    let mut en_langlink = None;
    let mut links = Vec::new();
    for page in pages.values() {
        if extract.is_none() {
            extract = page["extract"]
                .as_str()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
        }
        if en_langlink.is_none() {
            en_langlink = page["langlinks"]
                .as_array()
                .and_then(|arr| arr.first())
                .and_then(|item| item["*"].as_str())
                .map(|s| s.trim().to_string());
        }
        if let Some(arr) = page["links"].as_array() {
            for link in arr {
                if let Some(t) = link["title"].as_str() {
                    links.push(t.trim().to_string());
                }
            }
        }
    }
    (extract, en_langlink, links)
}

#[cfg(test)]
fn parse_wiki_langlink_and_links(json: &Value) -> (Option<String>, Vec<String>) {
    let (_, en, links) = parse_wiki_deep_extract_langlink_and_links(json);
    (en, links)
}

/// Pure-Rust zero-dependency Atom XML parser for arXiv API `<entry>` elements.
pub(crate) fn parse_arxiv_atom_xml(xml: &str) -> Vec<ArxivEntry> {
    let mut entries = Vec::new();
    let mut cursor = xml;
    while let Some(start) = cursor.find("<entry>") {
        let after_start = &cursor[start + "<entry>".len()..];
        let Some(end) = after_start.find("</entry>") else {
            break;
        };
        let block = &after_start[..end];
        let id = extract_xml_tag(block, "id").unwrap_or_default();
        let title = extract_xml_tag(block, "title").unwrap_or_default();
        let summary = extract_xml_tag(block, "summary").unwrap_or_default();
        if !id.is_empty() && !title.is_empty() && !summary.is_empty() {
            entries.push(ArxivEntry { id, title, summary });
        }
        cursor = &after_start[end + "</entry>".len()..];
    }
    entries
}

fn extract_xml_tag(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{}", tag);
    let close = format!("</{}>", tag);
    let open_pos = block.find(&open)?;
    let after_open = &block[open_pos + open.len()..];
    let gt_pos = after_open.find('>')?;
    let content_start = &after_open[gt_pos + 1..];
    let close_pos = content_start.find(&close)?;
    let raw = &content_start[..close_pos];
    let unescaped = raw
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    let collapsed: String = unescaped.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mark2_per_host_rate_limiter_spaces_same_host_and_allows_parallel_hosts() {
        let limiter = Mutex::new(HashMap::new());
        let t0 = Instant::now();

        // Parallel workers hitting DIFFERENT hosts get 0ms wait!
        assert_eq!(reserve_host_slot(&limiter, "ru.wikipedia.org", t0), Duration::ZERO);
        assert_eq!(reserve_host_slot(&limiter, "www.wikidata.org", t0), Duration::ZERO);
        assert_eq!(reserve_host_slot(&limiter, "api.openalex.org", t0), Duration::ZERO);

        // Second request to SAME host must wait >= 220ms
        let wait_same = reserve_host_slot(&limiter, "ru.wikipedia.org", t0);
        assert_eq!(wait_same, Duration::from_millis(PER_HOST_MIN_SPACING_MS));

        // Third request to SAME host queues cleanly at 440ms
        let wait_third = reserve_host_slot(&limiter, "ru.wikipedia.org", t0);
        assert_eq!(wait_third, Duration::from_millis(PER_HOST_MIN_SPACING_MS * 2));

        // Exponential 429/503 backoff applies ONLY to the throttled host (3s -> 5s -> 8s)
        let b1 = record_host_throttle(&limiter, "ru.wikipedia.org", t0, None);
        let b2 = record_host_throttle(&limiter, "ru.wikipedia.org", t0, None);
        let b3 = record_host_throttle(&limiter, "ru.wikipedia.org", t0, None);
        assert_eq!(b1, Duration::from_secs(3));
        assert_eq!(b2, Duration::from_secs(5));
        assert_eq!(b3, Duration::from_secs(8));

        // Other hosts stay completely unaffected!
        assert_eq!(
            reserve_host_slot(&limiter, "api.openalex.org", t0 + Duration::from_millis(250)),
            Duration::ZERO
        );

        // Retry-After header is respected within [3s, 8s]
        let b_hdr = record_host_throttle(&limiter, "en.wikipedia.org", t0, Some(6));
        assert_eq!(b_hdr, Duration::from_secs(6));
        let b_clamped = record_host_throttle(&limiter, "en.wikipedia.org", t0, Some(120));
        assert_eq!(b_clamped, Duration::from_secs(8));

        // Success resets throttle count cleanly
        record_host_success(&limiter, "ru.wikipedia.org");
        let b_reset = record_host_throttle(&limiter, "ru.wikipedia.org", t0, None);
        assert_eq!(b_reset, Duration::from_secs(3));

        assert_eq!(extract_host("https://www.wikidata.org/w/api.php?a=1"), "www.wikidata.org");
        assert_eq!(extract_host("https://api.openalex.org:443/works"), "api.openalex.org");
    }

    #[test]
    fn mark2_parses_wikidata_claims_and_batch_labels_offline() {
        let search_json = serde_json::json!({
            "search": [
                { "id": "Q111", "label": "DNS", "description": "страница значений в проекте Викимедиа" },
                { "id": "Q8768", "label": "DNS", "description": "распределённая система доменных имён" }
            ]
        });
        assert_eq!(
            parse_wikidata_search_qid(&search_json, "DNS").as_deref(),
            Some("Q8768")
        );

        let entity_json = serde_json::json!({
            "labels": { "ru": { "value": "DNS" } },
            "descriptions": { "ru": { "value": "компьютерная распределённая система для получения информации о доменах" } },
            "claims": {
                "P31": [{ "rank": "normal", "mainsnak": { "datavalue": { "value": { "id": "Q132364" } } } }],
                "P361": [{ "rank": "normal", "mainsnak": { "datavalue": { "value": { "id": "Q75" } } } }],
                "P527": [{ "rank": "normal", "mainsnak": { "datavalue": { "value": { "id": "Q11161" } } } }],
                "P2283": [{ "rank": "normal", "mainsnak": { "datavalue": { "value": { "id": "Q11163" } } } }],
                "P170": [{ "rank": "normal", "mainsnak": { "datavalue": { "value": { "id": "Q92616" } } } }]
            }
        });
        let (lbl, desc, raw_claims) = parse_wikidata_entity_claims(&entity_json);
        assert_eq!(lbl.as_deref(), Some("DNS"));
        assert!(desc.is_some());
        assert_eq!(raw_claims.len(), 5);

        let batch_json = serde_json::json!({
            "entities": {
                "Q132364": { "labels": { "ru": { "value": "сетевой протокол" } } },
                "Q75": { "labels": { "ru": { "value": "Интернет" } } },
                "Q11161": { "labels": { "ru": { "value": "Ресурсная запись" } } },
                "Q11163": { "labels": { "en": { "value": "UDP" } } },
                "Q92616": { "labels": { "ru": { "value": "Пол Мокапетрис" } } }
            }
        });
        let labels = parse_wikidata_batch_labels(&batch_json);
        let (facts, neighbors, _) =
            build_wikidata_facts("DNS", "protocol", "Q8768", &raw_claims, &labels);

        assert!(facts
            .iter()
            .any(|f| f.predicate == RelationPredicate::IsA && f.object == "Сетевой протокол"));
        assert!(facts
            .iter()
            .any(|f| f.predicate == RelationPredicate::PartOf && f.subject == "DNS" && f.object == "Интернет"));
        assert!(facts
            .iter()
            .any(|f| f.predicate == RelationPredicate::PartOf && f.subject == "Ресурсная запись" && f.object == "DNS"));
        assert!(facts
            .iter()
            .any(|f| f.predicate == RelationPredicate::Uses && f.object == "UDP"));
        assert!(facts
            .iter()
            .any(|f| f.predicate == RelationPredicate::RelatedTo && f.object == "Пол Мокапетрис"));
        assert!(neighbors.len() >= 5);
    }

    #[test]
    fn mark2_parses_openalex_work_and_enforces_title_relevance_offline() {
        let json = serde_json::json!({
            "results": [
                {
                    "id": "https://openalex.org/W000001",
                    "title": "Completely Unrelated Agricultural Soil Study",
                    "publication_year": 2022,
                    "concepts": [
                        { "display_name": "Agronomy", "score": 0.91 }
                    ]
                },
                {
                    "id": "https://openalex.org/W2741809807",
                    "title": "Scalable Graphics Processing Unit Architectures for Deep Learning",
                    "publication_year": 2024,
                    "concepts": [
                        { "display_name": "Parallel computing", "score": 0.89 },
                        { "display_name": "Computer architecture", "score": 0.72 },
                        { "display_name": "Machine learning", "score": 0.61 },
                        { "display_name": "Low score noise", "score": 0.21 }
                    ]
                }
            ]
        });

        let work = parse_openalex_relevant_work(&json, "GPU", "Graphics processing unit")
            .expect("should pick title-relevant OpenAlex work");
        assert_eq!(work.id, "https://openalex.org/W2741809807");
        assert_eq!(work.publication_year, Some(2024));
        assert_eq!(work.concepts.len(), 3);
        assert!(work
            .concepts
            .iter()
            .all(|(name, score)| *score >= 0.45 && name != "Low score noise"));
        assert!(work
            .concepts
            .iter()
            .any(|(name, _)| name == "Параллельные вычисления"));
    }

    #[test]
    fn mark2_ranks_exact_slash_and_versioned_wiki_titles_first() {
        let titles = vec![
            "HTTP".to_string(),
            "QUIC".to_string(),
            "HTTP/3".to_string(),
            "HTTP/2".to_string(),
        ];
        let ranked_h3 = rank_wiki_search_titles("HTTP/3", titles.clone());
        assert_eq!(ranked_h3.first().map(|s| s.as_str()), Some("HTTP/3"));

        let ranked_h2 = rank_wiki_search_titles("HTTP/2", titles);
        assert_eq!(ranked_h2.first().map(|s| s.as_str()), Some("HTTP/2"));

        let tls_titles = vec![
            "Transport Layer Security".to_string(),
            "TLS 1.3 handshake".to_string(),
            "TLS 1.3".to_string(),
        ];
        let ranked_tls = rank_wiki_search_titles("TLS 1.3", tls_titles);
        assert_eq!(ranked_tls[0], "TLS 1.3");
        assert_eq!(ranked_tls[1], "TLS 1.3 handshake");
    }

    #[test]
    fn c2_rejects_slides_and_drafts_in_ietf_rfc_filter() {
        let objects = vec![
            serde_json::json!({
                "name": "slides-100-6lo-ipv6-over-nfc",
                "title": "IPv6 over NFC slides",
                "abstract": ""
            }),
            serde_json::json!({
                "name": "draft-ietf-dnsop-something-01",
                "title": "Domain Name System operational draft",
                "abstract": ""
            }),
            serde_json::json!({
                "name": "rfc1035",
                "title": "Domain names - implementation and specification",
                "abstract": "This RFC describes the details of the Domain Name System."
            }),
        ];

        assert!(select_relevant_rfc_doc(&objects[..2], "DNS", "Domain Name System").is_none());

        let picked = select_relevant_rfc_doc(&objects, "DNS", "Domain Name System")
            .expect("should pick rfc1035");
        assert_eq!(picked["name"].as_str(), Some("rfc1035"));

        assert!(select_relevant_rfc_doc(&objects[2..], "HTTP", "HTTP").is_none());
    }

    #[test]
    fn c2_rejects_off_topic_arxiv_papers_and_guards_abstract_rebind() {
        let entries = vec![
            ArxivEntry {
                id: "http://arxiv.org/abs/2401.99999v1".to_string(),
                title: "Sensory Illusions in Virtual Reality Environments".to_string(),
                summary: "Redirected walking is a sensory illusion experienced in VR. A GPU renders frames.".to_string(),
            },
            ArxivEntry {
                id: "http://arxiv.org/abs/2401.11111v1".to_string(),
                title: "Graphics Processing Unit Architecture for Parallel Matrix Operations".to_string(),
                summary: "This paper studies GPU scheduling. A Graphics Processing Unit is a specialized processor for parallel workloads.".to_string(),
            },
        ];

        assert!(select_relevant_arxiv_entry(&entries[..1], "GPU", "Graphics processing unit").is_none());

        let picked = select_relevant_arxiv_entry(&entries, "GPU", "Graphics processing unit")
            .expect("should pick exact title match");
        assert_eq!(picked.id, "http://arxiv.org/abs/2401.11111v1");

        let strict_res = extract_facts_from_text_with_options(
            "GPU",
            "hardware",
            "Redirected walking is a sensory illusion. A Graphics Processing Unit is a specialized processor.",
            true,
        );
        assert!(
            !strict_res
                .facts
                .iter()
                .any(|f| f.object.to_lowercase().contains("sensory illusion")),
            "strict arXiv extractor must NEVER bind 'sensory illusion' to GPU: {:?}",
            strict_res.facts
        );
    }

    #[test]
    fn c2_bundle_never_cross_corroborates_unsupported_objects_and_ingests_cleanly() {
        let sources = vec![
            FetchedSource {
                source_kind: SourceKind::WikipediaRu,
                source_label: "Википедия (RU)".to_string(),
                source_uri: "https://ru.wikipedia.org/wiki/GPU".to_string(),
                title: "Графический процессор".to_string(),
                text: "Графический процессор (GPU) — отдельное устройство персонального компьютера или игровой приставки, выполняющее графический рендеринг.".to_string(),
                lead_summary: None,
                is_russian: true,
                base_confidence: 0.52,
                structured_facts: Vec::new(),
                discovered_links: vec!["CUDA".to_string(), "VRAM".to_string()],
                neighbor_priority_bonus: 0,
                en_langlink: Some("Graphics processing unit".to_string()),
            },
            FetchedSource {
                source_kind: SourceKind::WikipediaEn,
                source_label: "Wikipedia (EN)".to_string(),
                source_uri: "https://en.wikipedia.org/wiki/Graphics_processing_unit".to_string(),
                title: "Graphics processing unit".to_string(),
                text: "A graphics processing unit (GPU) is a specialized electronic circuit designed to accelerate computer graphics.".to_string(),
                lead_summary: None,
                is_russian: false,
                base_confidence: 0.54,
                structured_facts: Vec::new(),
                discovered_links: Vec::new(),
                neighbor_priority_bonus: 0,
                en_langlink: None,
            },
        ];

        let bundle = build_topic_bundle_from_sources(
            "GPU".to_string(),
            "hardware".to_string(),
            sources,
            true,
        );
        assert!(!bundle.prepared_assertions.is_empty());

        let mut mind = MuqaMind::open_in_memory().expect("in-memory mind");
        let report = ingest_topic_web_bundle(&mut mind, bundle).expect("ingest bundle");
        assert_eq!(report.sources_checked, 2);
        assert!(report.facts_ingested >= 2);
        assert!(!report.conflict_detected);
    }

    #[test]
    fn parses_arxiv_atom_entries_offline() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <entry>
    <id>http://arxiv.org/abs/2301.00001v1</id>
    <title>Hyperdimensional Computing
      for Autonomous Reasoning</title>
    <summary>Hyperdimensional computing is a brain-inspired computing paradigm that uses high-dimensional vectors &amp; algebraic operations.</summary>
  </entry>
</feed>"#;
        let entries = parse_arxiv_atom_xml(xml);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "http://arxiv.org/abs/2301.00001v1");
        assert_eq!(
            entries[0].title,
            "Hyperdimensional Computing for Autonomous Reasoning"
        );
        assert!(entries[0].summary.contains("& algebraic"));
    }

    #[test]
    fn parses_wikipedia_langlinks_and_links_offline() {
        let json: Value = serde_json::json!({
            "query": {
                "pages": {
                    "12345": {
                        "langlinks": [{ "lang": "en", "*": "Domain Name System" }],
                        "links": [
                            { "title": "UDP" },
                            { "title": "TCP/IP" },
                            { "title": "IPv4" }
                        ]
                    }
                }
            }
        });
        let (en, links) = parse_wiki_langlink_and_links(&json);
        assert_eq!(en.as_deref(), Some("Domain Name System"));
        assert_eq!(links, vec!["UDP", "TCP/IP", "IPv4"]);
    }

    #[test]
    fn c3_lock_free_claim_bundle_ingests_corroboration_and_refutation_offline() {
        let mut mind = MuqaMind::open_in_memory().expect("in-memory mind");

        let topics = extract_claim_candidate_topics(
            "DNS используется для преобразования доменных имён в IP-адреса",
        );
        assert_eq!(topics.first().map(|s| s.as_str()), Some("DNS"));
        assert!(!topics.iter().any(|t| t == "используется"));

        let refute_bundle = WebClaimBundle {
            claim: "Земля плоская".to_string(),
            primary_topic: "Земля".to_string(),
            parsed_triple: parse_claim_triple("Земля плоская"),
            topic_bundles: Vec::new(),
            direct_evaluations: vec![
                DirectClaimEvaluation {
                    source_kind: SourceKind::WikipediaRu,
                    source_label: "Википедия (RU)".to_string(),
                    source_uri: "https://ru.wikipedia.org/wiki/Земля".to_string(),
                    eval_freq: 0.08,
                    base_confidence: 0.52,
                    excerpt: "Земля имеет шарообразную форму геоида; плоская Земля — опровергнутый миф.".to_string(),
                },
                DirectClaimEvaluation {
                    source_kind: SourceKind::WikipediaEn,
                    source_label: "Wikipedia (EN)".to_string(),
                    source_uri: "https://en.wikipedia.org/wiki/Earth".to_string(),
                    eval_freq: 0.10,
                    base_confidence: 0.54,
                    excerpt: "Earth is an oblate spheroid and roughly spherical.".to_string(),
                },
            ],
        };

        let report = ingest_claim_web_bundle(&mut mind, refute_bundle).expect("ingest claim");
        assert_eq!(report.status, TruthStatus::Refuted);
        assert!(!report.proof_chain.is_empty());
    }

    #[test]
    fn mark3_reconstructs_openalex_inverted_index_abstract_offline() {
        let inv = serde_json::json!({
            "Hyperdimensional": [0],
            "computing": [1, 6],
            "is": [2],
            "a": [3],
            "robust": [4],
            "brain-inspired": [5],
            "paradigm": [7],
            "using": [8],
            "vectors.": [9]
        });
        let rebuilt = reconstruct_openalex_abstract(&inv).expect("should rebuild abstract");
        assert_eq!(
            rebuilt,
            "Hyperdimensional computing is a robust brain-inspired computing paradigm using vectors."
        );
    }

    #[test]
    fn mark3_parses_github_repos_and_enforces_github_rate_spacing() {
        let limiter = Mutex::new(HashMap::new());
        let t0 = Instant::now();
        assert_eq!(reserve_host_slot(&limiter, "api.github.com", t0), Duration::ZERO);
        assert_eq!(
            reserve_host_slot(&limiter, "api.github.com", t0),
            Duration::from_millis(GITHUB_MIN_SPACING_MS)
        );
        // Other hosts still stay at 220ms independently!
        assert_eq!(reserve_host_slot(&limiter, "ru.wikipedia.org", t0), Duration::ZERO);

        let gh_json = serde_json::json!({
            "items": [
                {
                    "full_name": "toy/noise",
                    "name": "noise",
                    "html_url": "https://github.com/toy/noise",
                    "description": "Random unrelated toy",
                    "language": "Python",
                    "stargazers_count": 5,
                    "topics": []
                },
                {
                    "full_name": "cloudflare/quiche",
                    "name": "quiche",
                    "html_url": "https://github.com/cloudflare/quiche",
                    "description": "Savoury implementation of the QUIC transport protocol and HTTP/3.",
                    "language": "Rust",
                    "stargazers_count": 9800,
                    "topics": ["quic", "http3", "networking"]
                }
            ]
        });
        let repos = parse_github_relevant_repos(&gh_json, "QUIC", "QUIC");
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].full_name, "cloudflare/quiche");
        assert_eq!(repos[0].language.as_deref(), Some("Rust"));
        assert!(repos[0].topics.contains(&"quic".to_string()));
    }

    #[test]
    fn mark3_c1_github_try_reserve_is_nonblocking_and_capped_wait_skips_backoff() {
        let limiter = Mutex::new(HashMap::new());
        let t0 = Instant::now();

        // First worker acquires api.github.com slot cleanly
        assert!(try_reserve_host_slot(&limiter, "api.github.com", t0));

        // 2nd, 3rd, 4th, 5th concurrent workers IMMEDIATELY return false without sleeping or advancing next_allowed!
        assert!(!try_reserve_host_slot(&limiter, "api.github.com", t0));
        assert!(!try_reserve_host_slot(
            &limiter,
            "api.github.com",
            t0 + Duration::from_millis(1000)
        ));
        assert!(!try_reserve_host_slot(
            &limiter,
            "api.github.com",
            t0 + Duration::from_millis(6499)
        ));

        // Crucially, next_allowed was NOT pushed forward by the skipped calls, so at t0 + 6500ms it opens immediately!
        assert!(try_reserve_host_slot(
            &limiter,
            "api.github.com",
            t0 + Duration::from_millis(GITHUB_MIN_SPACING_MS)
        ));

        // Test capped wait (MAX_BLOCKING_WAIT_MS = 1200ms): normal 220ms wait is allowed
        let max_wait = Duration::from_millis(MAX_BLOCKING_WAIT_MS);
        assert_eq!(
            reserve_host_slot_capped(&limiter, "ru.wikipedia.org", t0, max_wait),
            Some(Duration::ZERO)
        );
        assert_eq!(
            reserve_host_slot_capped(&limiter, "ru.wikipedia.org", t0, max_wait),
            Some(Duration::from_millis(PER_HOST_MIN_SPACING_MS))
        );

        // Once a host enters 429/503 exponential backoff (3s > 1200ms), capped wait returns None immediately (skip!)
        let backoff = record_host_throttle(&limiter, "ru.wikipedia.org", t0, None);
        assert_eq!(backoff, Duration::from_secs(3));
        assert_eq!(
            reserve_host_slot_capped(&limiter, "ru.wikipedia.org", t0, max_wait),
            None,
            "host in 3s backoff must be skipped immediately instead of blocking > 1200ms"
        );
    }
}
