//! Non-LLM Causal & Associative Q&A and Claim Verification Engine.
//!
//! Answers Russian and English natural questions strictly from learned facts in
//! the SQLite causal hypergraph and 4096-bit HDC associative memory — zero LLM
//! hallucinations, full proof chains, explicit provenance, and transparent doubt.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::graph::MuqaMind;
use crate::hdc::HyperVector;
use crate::nars::{TruthStatus, TruthValue, CONFLICT_THRESHOLD};
use crate::types::{
    normalize_concept_key, AnswerReport, ConceptNode, ProofStep, RelationEdge, RelationPredicate,
};

impl MuqaMind {
    /// Finds up to `limit` nearest associative concepts in 4096-bit HDC Hamming space.
    ///
    /// - If `query` matches an existing concept exactly, compares that concept's
    ///   context-enriched `hdc_composite` against all other concepts' `hdc_composite`
    ///   vectors (associative & structural neighbors).
    /// - Otherwise, constructs a composite query hypervector from the query phrase,
    ///   its tokens, and any token-matched concepts in memory.
    pub fn hdc_nearest(&self, query: &str, limit: usize) -> Vec<(String, f64)> {
        if limit == 0 {
            return Vec::new();
        }
        let q_key = normalize_concept_key(query);
        if q_key.is_empty() {
            return Vec::new();
        }

        let all = self.load_all_concepts_with_hdc();
        if all.is_empty() {
            return Vec::new();
        }

        let exact = all.iter().find(|(n, _, _)| n.canonical == q_key);
        let mut scored: Vec<(String, f64)> = if let Some((q_node, _, q_comp)) = exact {
            all.iter()
                .filter(|(n, _, _)| n.id != q_node.id)
                .map(|(n, _, comp)| (n.display_name.clone(), q_comp.similarity(comp)))
                .collect()
        } else {
            let mut query_parts = vec![HyperVector::from_seed(&q_key)];
            let tokens = tokenize_words(&q_key);
            for tok in &tokens {
                query_parts.push(HyperVector::from_seed(tok));
                if let Some((_, _, matched_comp)) = all.iter().find(|(n, _, _)| {
                    fold_yo(&n.canonical) == fold_yo(tok)
                }) {
                    query_parts.push(*matched_comp);
                }
            }
            let q_hv = HyperVector::bundle(&query_parts);

            all.iter()
                .map(|(n, base, comp)| {
                    let sim = q_hv.similarity(comp).max(q_hv.similarity(base));
                    (n.display_name.clone(), sim)
                })
                .collect()
        };

        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        scored.truncate(limit);
        scored
    }

    /// Answers a natural Russian or English question strictly grounded in MUQA's
    /// learned causal hypergraph, NARS truth values, and 4096-bit HDC associations.
    pub fn answer_question(&self, question: &str) -> AnswerReport {
        let trimmed = question.trim();
        let lower = fold_yo(&trimmed.to_lowercase());

        if trimmed.is_empty() {
            return AnswerReport {
                question: String::new(),
                answer: "Задайте вопрос о понятии, связи между понятиями или состоянии знаний KORTA-MUQA.".to_string(),
                confidence: 0.0,
                status: TruthStatus::Hypothesis,
                proof_chain: Vec::new(),
                hdc_associations: Vec::new(),
                unresolved_conflicts: Vec::new(),
            };
        }

        // 1. Meta-question: Conflicts / Doubts
        if is_conflict_meta_question(&lower) {
            return self.answer_conflicts_meta(trimmed);
        }

        // 2. Meta-question: Local PC / Host knowledge
        if is_host_meta_question(&lower) {
            return self.answer_host_meta(trimmed);
        }

        // 3. Meta-question: Global inventory / what do you know?
        if is_inventory_meta_question(&lower) {
            return self.answer_inventory_meta(trimmed);
        }

        // 4. Connection / Path question: "как связан X и Y?" / "connection between X and Y"
        if let Some((raw_a, raw_b)) = extract_connection_pair(trimmed) {
            return self.answer_connection_question(trimmed, &raw_a, &raw_b);
        }

        // 5. Concept / Entity question: "что такое X?", "расскажи про X", or bare concept name
        let cleaned_topic = strip_question_prefix(trimmed);
        if let Some(concept) = self.find_best_concept(&cleaned_topic)
            .or_else(|| self.find_best_concept(trimmed))
        {
            return self.answer_concept_report(trimmed, &concept);
        }

        // 6. Unknown concept — honest epistemic admission (zero hallucination!)
        let display_topic = if cleaned_topic.is_empty() {
            trimmed
        } else {
            cleaned_topic.as_str()
        };
        let hdc_associations: Vec<(String, f64)> = self
            .hdc_nearest(display_topic, 5)
            .into_iter()
            .filter(|(_, sim)| *sim >= 0.54)
            .collect();

        let assoc_hint = if hdc_associations.is_empty() {
            String::new()
        } else {
            let list = hdc_associations
                .iter()
                .map(|(name, sim)| format!("«{}» ({:.0}%)", name, sim * 100.0))
                .collect::<Vec<_>>()
                .join(", ");
            format!(" Ближайшие ассоциации в HDC-памяти: {list}.")
        };

        AnswerReport {
            question: trimmed.to_string(),
            answer: format!(
                "Я ещё не изучил понятие «{display_topic}» — в моей памяти пока нет подтверждённых фактов об этом. Добавьте тему в очередь любопытства или запустите исследование по открытым источникам, чтобы я её изучил.{assoc_hint}"
            ),
            confidence: 0.0,
            status: TruthStatus::Hypothesis,
            proof_chain: Vec::new(),
            hdc_associations,
            unresolved_conflicts: Vec::new(),
        }
    }

    /// Evaluates a user claim against MUQA's causal graph and NARS truth model,
    /// returning structured alignment, refutation, conflict, or epistemic uncertainty.
    pub fn verify_claim(&mut self, claim: &str) -> AnswerReport {
        let trimmed = claim.trim();
        if trimmed.is_empty() {
            return AnswerReport {
                question: String::new(),
                answer: "Передайте утверждение для проверки (например: «Rust является языком программирования» или «HTTP/3 использует TCP»).".to_string(),
                confidence: 0.0,
                status: TruthStatus::Hypothesis,
                proof_chain: Vec::new(),
                hdc_associations: Vec::new(),
                unresolved_conflicts: Vec::new(),
            };
        }

        let parsed = parse_claim_structure(trimmed);
        let claim_polarity_f = if parsed.is_negated { 0.10 } else { 0.90 };
        let claim_truth = TruthValue::new(claim_polarity_f, 0.70);

        let subj_concept = parsed
            .subject
            .as_deref()
            .and_then(|s| self.find_best_concept(s));
        let obj_concept = parsed
            .object
            .as_deref()
            .and_then(|o| self.find_best_concept(o));

        // Fallback: detect any two distinct concepts mentioned in the claim text.
        let (subj_opt, obj_opt) = match (subj_concept, obj_concept) {
            (Some(s), Some(o)) if s.id != o.id => (Some(s), Some(o)),
            (s_opt, o_opt) => {
                let mentioned = self.find_concepts_mentioned_in(trimmed);
                if mentioned.len() >= 2 {
                    (Some(mentioned[0].clone()), Some(mentioned[1].clone()))
                } else if s_opt.is_some() {
                    (s_opt, o_opt)
                } else if o_opt.is_some() {
                    (o_opt, None)
                } else if let Some(first) = mentioned.into_iter().next() {
                    (Some(first), None)
                } else {
                    (None, None)
                }
            }
        };

        let report = match (subj_opt, obj_opt) {
            (Some(subj), Some(obj)) => {
                self.evaluate_pair_claim(trimmed, &subj, &obj, parsed.predicate, parsed.is_negated, claim_truth)
            }
            (Some(single), None) => {
                self.evaluate_single_concept_claim(trimmed, &single, parsed.object.as_deref(), parsed.is_negated)
            }
            _ => {
                let hdc = self
                    .hdc_nearest(trimmed, 5)
                    .into_iter()
                    .filter(|(_, s)| *s >= 0.54)
                    .collect();
                AnswerReport {
                    question: trimmed.to_string(),
                    answer: format!(
                        "Недостаточно данных для проверки утверждения «{trimmed}»: упомянутые понятия ещё не изучены в графе знаний. Рекомендую выполнить веб-проверку по независимым источникам."
                    ),
                    confidence: 0.0,
                    status: TruthStatus::Hypothesis,
                    proof_chain: Vec::new(),
                    hdc_associations: hdc,
                    unresolved_conflicts: Vec::new(),
                }
            }
        };

        let _ = self.log_thought(
            "verify",
            "verify",
            &format!(
                "Проверка утверждения «{}» → {} (уверенность {:.0}%).",
                truncate_chars(trimmed, 80),
                report.status.display_ru(),
                report.confidence * 100.0
            ),
            None,
        );

        report
    }

    // -------------------------------------------------------------------------
    // Meta-question handlers
    // -------------------------------------------------------------------------

    fn answer_conflicts_meta(&self, question: &str) -> AnswerReport {
        let all_edges = self.load_all_edges();
        let conflicts: Vec<&RelationEdge> = all_edges
            .iter()
            .filter(|e| e.status == TruthStatus::ContestedConflict || e.conflict_note.is_some())
            .collect();
        let weak_hyps: Vec<&RelationEdge> = all_edges
            .iter()
            .filter(|e| e.status == TruthStatus::Hypothesis)
            .take(5)
            .collect();

        if conflicts.is_empty() && weak_hyps.is_empty() {
            return AnswerReport {
                question: question.to_string(),
                answer: "На данный момент явных противоречий между источниками не зафиксировано, а неподтверждённых гипотез нет.".to_string(),
                confidence: 0.85,
                status: TruthStatus::StrongBelief,
                proof_chain: Vec::new(),
                hdc_associations: Vec::new(),
                unresolved_conflicts: Vec::new(),
            };
        }

        let mut proof_chain = Vec::new();
        let mut unresolved_conflicts = Vec::new();
        let mut lines = Vec::new();

        if !conflicts.is_empty() {
            lines.push(format!(
                "Обнаружено {} открытых противоречий между источниками:",
                conflicts.len()
            ));
            for edge in conflicts.iter().take(8) {
                let stmt = format_edge_statement(edge);
                let note = edge
                    .conflict_note
                    .clone()
                    .unwrap_or_else(|| format!("Спорная связь: {stmt}"));
                lines.push(format!("• {stmt} — {note}"));
                unresolved_conflicts.push(format!("{stmt} ({note})"));
                proof_chain.push(edge_to_proof_step(edge));
            }
        } else {
            lines.push("Явных противоречий между источниками сейчас нет.".to_string());
        }

        if !weak_hyps.is_empty() {
            lines.push(format!(
                "Также есть гипотезы с низкой уверенностью, требующие перепроверки ({}):",
                weak_hyps.len()
            ));
            for edge in &weak_hyps {
                lines.push(format!(
                    "• {} (f={:.2}, c={:.2})",
                    format_edge_statement(edge),
                    edge.truth.frequency,
                    edge.truth.confidence
                ));
                proof_chain.push(edge_to_proof_step(edge));
            }
        }

        let status = if !conflicts.is_empty() {
            TruthStatus::ContestedConflict
        } else {
            TruthStatus::Hypothesis
        };
        let avg_conf = if proof_chain.is_empty() {
            0.0
        } else {
            proof_chain.iter().map(|p| p.truth.confidence).sum::<f64>() / (proof_chain.len() as f64)
        };

        AnswerReport {
            question: question.to_string(),
            answer: lines.join("\n"),
            confidence: avg_conf,
            status,
            proof_chain,
            hdc_associations: Vec::new(),
            unresolved_conflicts,
        }
    }

    fn answer_host_meta(&self, question: &str) -> AnswerReport {
        let host_edges = self.load_host_sensor_edges(16);

        if host_edges.is_empty() {
            return AnswerReport {
                question: question.to_string(),
                answer: "Я ещё не провёл первичное сканирование локального ПК. Запустите фазу самодиагностики (read-only), чтобы собрать прямые измерения системы.".to_string(),
                confidence: 0.0,
                status: TruthStatus::Hypothesis,
                proof_chain: Vec::new(),
                hdc_associations: Vec::new(),
                unresolved_conflicts: Vec::new(),
            };
        }

        let mut lines = vec![format!(
            "По результатам прямых датчиков локального ПК зафиксировано {} фактов:",
            host_edges.len()
        )];
        let mut proof_chain = Vec::new();
        let mut unresolved = Vec::new();

        for edge in &host_edges {
            let stmt = format_edge_statement(edge);
            lines.push(format!(
                "• {} [{}] (f={:.2}, c={:.2})",
                stmt,
                edge.status.display_ru(),
                edge.truth.frequency,
                edge.truth.confidence
            ));
            if edge.status == TruthStatus::ContestedConflict {
                unresolved.push(stmt);
            }
            proof_chain.push(edge_to_proof_step(edge));
        }

        let avg_conf =
            proof_chain.iter().map(|p| p.truth.confidence).sum::<f64>() / (proof_chain.len() as f64);
        let status = TruthStatus::classify(
            TruthValue::new(0.95, avg_conf),
            host_edges.len() as u32,
            !unresolved.is_empty(),
        );

        AnswerReport {
            question: question.to_string(),
            answer: lines.join("\n"),
            confidence: avg_conf,
            status,
            proof_chain,
            hdc_associations: Vec::new(),
            unresolved_conflicts: unresolved,
        }
    }

    fn answer_inventory_meta(&self, question: &str) -> AnswerReport {
        let stats = self.stats();
        if stats.concept_count == 0 {
            return AnswerReport {
                question: question.to_string(),
                answer: "Моя память сейчас пуста (Tabula Rasa: 0 понятий, 0 связей). Запустите автономное познание или добавьте факты.".to_string(),
                confidence: 0.0,
                status: TruthStatus::Hypothesis,
                proof_chain: Vec::new(),
                hdc_associations: Vec::new(),
                unresolved_conflicts: Vec::new(),
            };
        }

        let all_edges = self.load_all_edges();
        let top_edges: Vec<&RelationEdge> = all_edges
            .iter()
            .filter(|e| e.status != TruthStatus::ContestedConflict)
            .take(8)
            .collect();
        let conflicts: Vec<String> = all_edges
            .iter()
            .filter(|e| e.status == TruthStatus::ContestedConflict)
            .map(format_edge_statement)
            .collect();

        let mut lines = vec![format!(
            "В памяти KORTA-MUQA сейчас {} понятий и {} связей ({} подтверждённых фактов, {} гипотез, {} противоречий, {} циклов сна, средняя уверенность {:.0}%).",
            stats.concept_count,
            stats.relation_count,
            stats.verified_facts,
            stats.hypotheses,
            stats.contested_conflicts,
            stats.dream_cycles,
            stats.avg_confidence * 100.0
        )];

        if !top_edges.is_empty() {
            lines.push("Ключевые знания:".to_string());
            for edge in &top_edges {
                lines.push(format!(
                    "• {} [{}] (f={:.2}, c={:.2})",
                    format_edge_statement(edge),
                    edge.status.display_ru(),
                    edge.truth.frequency,
                    edge.truth.confidence
                ));
            }
        }

        let proof_chain = top_edges.iter().map(|e| edge_to_proof_step(e)).collect();
        let status = if stats.verified_facts > 0 {
            TruthStatus::VerifiedFact
        } else if stats.avg_confidence >= 0.55 {
            TruthStatus::StrongBelief
        } else {
            TruthStatus::Hypothesis
        };

        AnswerReport {
            question: question.to_string(),
            answer: lines.join("\n"),
            confidence: stats.avg_confidence,
            status,
            proof_chain,
            hdc_associations: Vec::new(),
            unresolved_conflicts: conflicts,
        }
    }

    // -------------------------------------------------------------------------
    // Connection / BFS shortest-path handler
    // -------------------------------------------------------------------------

    fn answer_connection_question(
        &self,
        question: &str,
        raw_a: &str,
        raw_b: &str,
    ) -> AnswerReport {
        let concept_a = self.find_best_concept(raw_a);
        let concept_b = self.find_best_concept(raw_b);

        match (concept_a, concept_b) {
            (Some(a), Some(b)) => {
                let hdc_sim = self.concept_hdc_similarity(a.id, b.id);
                let mut assoc = self.hdc_nearest(&a.canonical, 4);
                if let Some(sim) = hdc_sim {
                    if !assoc.iter().any(|(name, _)| name == &b.display_name) {
                        assoc.insert(0, (b.display_name.clone(), sim));
                    }
                }

                if a.id == b.id {
                    return self.answer_concept_report(question, &a);
                }

                if let Some(path) = self.bfs_shortest_path_with_direction(a.id, b.id, 6) {
                    let mut combined = path[0].0.truth;
                    for (step, _) in path.iter().skip(1) {
                        combined = TruthValue::deduction(combined, step.truth);
                    }

                    let mut unresolved = Vec::new();
                    let mut proof_chain = Vec::new();
                    let mut chain_lines = Vec::new();

                    for (idx, (edge, is_forward)) in path.iter().enumerate() {
                        let stmt = format_edge_statement(edge);
                        let dir_arrow = if *is_forward { "→" } else { "←" };
                        let rev_tag = if *is_forward { "" } else { " (обратная связь)" };
                        chain_lines.push(format!(
                            "{}. {} {}{} [{}] (f={:.2}, c={:.2})",
                            idx + 1,
                            dir_arrow,
                            stmt,
                            rev_tag,
                            edge.status.display_ru(),
                            edge.truth.frequency,
                            edge.truth.confidence
                        ));
                        if edge.status == TruthStatus::ContestedConflict {
                            unresolved.push(stmt);
                        }
                        proof_chain.push(edge_to_proof_step(edge));
                    }

                    let min_ev = path.iter().map(|(e, _)| e.evidence_count).min().unwrap_or(1);
                    let status = if !unresolved.is_empty() {
                        TruthStatus::ContestedConflict
                    } else if path.len() == 1 {
                        path[0].0.status
                    } else {
                        TruthStatus::classify(combined, min_ev, false)
                    };

                    let sim_note = hdc_sim
                        .map(|s| format!(" Ассоциативное сходство HDC: {:.0}%.", s * 100.0))
                        .unwrap_or_default();

                    let answer = format!(
                        "Найдена причинно-смысловая цепочка между «{}» и «{}» ({} шаг.):\n{}\nСовокупная уверенность NARS: {:.0}%.{}",
                        a.display_name,
                        b.display_name,
                        path.len(),
                        chain_lines.join("\n"),
                        combined.confidence * 100.0,
                        sim_note
                    );

                    AnswerReport {
                        question: question.to_string(),
                        answer,
                        confidence: combined.confidence,
                        status,
                        proof_chain,
                        hdc_associations: assoc,
                        unresolved_conflicts: unresolved,
                    }
                } else {
                    let sim_note = hdc_sim
                        .map(|s| format!(" Их текущее ассоциативное сходство в 4096-битном пространстве HDC составляет {:.0}%.", s * 100.0))
                        .unwrap_or_default();

                    AnswerReport {
                        question: question.to_string(),
                        answer: format!(
                            "Оба понятия — «{}» и «{}» — есть в моей памяти, но прямой или опосредованной связи между ними в графе пока не обнаружено.{}",
                            a.display_name, b.display_name, sim_note
                        ),
                        confidence: 0.0,
                        status: TruthStatus::Hypothesis,
                        proof_chain: Vec::new(),
                        hdc_associations: assoc,
                        unresolved_conflicts: Vec::new(),
                    }
                }
            }
            (Some(known), None) => AnswerReport {
                question: question.to_string(),
                answer: format!(
                    "Понятие «{}» есть в памяти, но понятие «{}» мне ещё неизвестно — я не могу построить путь между ними без изучения второго понятия.",
                    known.display_name, raw_b
                ),
                confidence: 0.0,
                status: TruthStatus::Hypothesis,
                proof_chain: Vec::new(),
                hdc_associations: self.hdc_nearest(&known.canonical, 5),
                unresolved_conflicts: Vec::new(),
            },
            (None, Some(known)) => AnswerReport {
                question: question.to_string(),
                answer: format!(
                    "Понятие «{}» есть в памяти, но понятие «{}» мне ещё неизвестно — я не могу построить путь между ними без изучения первого понятия.",
                    known.display_name, raw_a
                ),
                confidence: 0.0,
                status: TruthStatus::Hypothesis,
                proof_chain: Vec::new(),
                hdc_associations: self.hdc_nearest(&known.canonical, 5),
                unresolved_conflicts: Vec::new(),
            },
            (None, None) => AnswerReport {
                question: question.to_string(),
                answer: format!(
                    "Понятия «{raw_a}» и «{raw_b}» ещё не изучены в моей памяти. Добавьте их в исследование, чтобы обнаружить связи."
                ),
                confidence: 0.0,
                status: TruthStatus::Hypothesis,
                proof_chain: Vec::new(),
                hdc_associations: Vec::new(),
                unresolved_conflicts: Vec::new(),
            },
        }
    }

    // -------------------------------------------------------------------------
    // Single-concept grounded explanation
    // -------------------------------------------------------------------------

    fn answer_concept_report(&self, question: &str, concept: &ConceptNode) -> AnswerReport {
        let edges = self.load_edges_for_concept(concept.id);
        let hdc_associations = self.hdc_nearest(&concept.canonical, 5);

        let mut proof_chain = Vec::new();
        let mut unresolved_conflicts = Vec::new();
        let mut lines = Vec::new();

        lines.push(format!(
            "«{}» (категория: {}, статус: {}, NARS f={:.2}, c={:.2}).",
            concept.display_name,
            concept.category,
            concept.status.display_ru(),
            concept.truth.frequency,
            concept.truth.confidence
        ));

        if !concept.summary.trim().is_empty() {
            lines.push(concept.summary.trim().to_string());
        }

        if edges.is_empty() {
            lines.push(
                "Подтверждённых связей с другими понятиями пока нет — понятие ожидает дальнейшего изучения."
                    .to_string(),
            );
        } else {
            lines.push("Известные связи и факты:".to_string());
            for edge in edges.iter().take(12) {
                let stmt = format_edge_statement(edge);
                lines.push(format!(
                    "• {} [{}] (f={:.2}, c={:.2}, ист.: {})",
                    stmt,
                    edge.status.display_ru(),
                    edge.truth.frequency,
                    edge.truth.confidence,
                    edge.evidence_count
                ));
                if edge.status == TruthStatus::ContestedConflict {
                    let note = edge
                        .conflict_note
                        .clone()
                        .unwrap_or_else(|| "Расхождение между источниками".to_string());
                    unresolved_conflicts.push(format!("{stmt} — {note}"));
                }
                proof_chain.push(edge_to_proof_step(edge));
            }
        }

        if !unresolved_conflicts.is_empty() {
            lines.push(format!(
                "Внимание: зафиксированы спорные противоречия ({}), требуется дополнительная проверка.",
                unresolved_conflicts.len()
            ));
        }

        let best_conf = edges
            .iter()
            .filter(|e| e.status != TruthStatus::ContestedConflict)
            .map(|e| e.truth.confidence)
            .fold(concept.truth.confidence, f64::max);

        let overall_status = if !unresolved_conflicts.is_empty() {
            TruthStatus::ContestedConflict
        } else {
            concept.status
        };

        AnswerReport {
            question: question.to_string(),
            answer: lines.join("\n"),
            confidence: best_conf,
            status: overall_status,
            proof_chain,
            hdc_associations,
            unresolved_conflicts,
        }
    }

    // -------------------------------------------------------------------------
    // Claim evaluation helpers
    // -------------------------------------------------------------------------

    fn evaluate_pair_claim(
        &self,
        claim: &str,
        subj: &ConceptNode,
        obj: &ConceptNode,
        pred_hint: Option<RelationPredicate>,
        is_negated: bool,
        claim_truth: TruthValue,
    ) -> AnswerReport {
        let edges = self.load_edges_for_concept(subj.id);
        let hdc_associations = self.hdc_nearest(&subj.canonical, 5);

        // Search direct edge between subj and obj: always accept forward (subj -> obj),
        // and only accept reverse (obj -> subj) for symmetric predicates.
        let direct_edge = edges
            .iter()
            .filter(|e| {
                let forward = e.subject_id == subj.id && e.object_id == obj.id;
                let symmetric_reverse = e.subject_id == obj.id
                    && e.object_id == subj.id
                    && matches!(
                        e.predicate,
                        RelationPredicate::ConnectsTo
                            | RelationPredicate::RelatedTo
                            | RelationPredicate::Contradicts
                    );
                forward || symmetric_reverse
            })
            .max_by(|a, b| {
                let a_pref = (
                    pred_hint == Some(a.predicate),
                    a.subject_id == subj.id,
                    a.evidence_count,
                );
                let b_pref = (
                    pred_hint == Some(b.predicate),
                    b.subject_id == subj.id,
                    b.evidence_count,
                );
                a_pref
                    .cmp(&b_pref)
                    .then_with(|| a.truth.confidence.total_cmp(&b.truth.confidence))
            });

        if let Some(edge) = direct_edge {
            let proof = vec![edge_to_proof_step(edge)];
            let stmt = format_edge_statement(edge);

            if edge.status == TruthStatus::ContestedConflict {
                let note = edge
                    .conflict_note
                    .clone()
                    .unwrap_or_else(|| "Источники расходятся во мнениях.".to_string());
                return AnswerReport {
                    question: claim.to_string(),
                    answer: format!(
                        "Утверждение «{claim}» спорно: в памяти уже зафиксировано противоречие по связи «{stmt}» ({note})."
                    ),
                    confidence: edge.truth.confidence,
                    status: TruthStatus::ContestedConflict,
                    proof_chain: proof,
                    hdc_associations,
                    unresolved_conflicts: vec![format!("{stmt} — {note}")],
                };
            }

            // Explicit Contradicts edge means the two concepts contradict each other.
            let effective_edge_truth = if edge.predicate == RelationPredicate::Contradicts {
                TruthValue::new(1.0 - edge.truth.frequency, edge.truth.confidence)
            } else {
                edge.truth
            };

            let c_score = claim_truth.conflict_score(effective_edge_truth);
            let agrees = (!is_negated && effective_edge_truth.frequency >= 0.60)
                || (is_negated && effective_edge_truth.frequency <= 0.35);
            let refuted_in_memory = !is_negated
                && effective_edge_truth.frequency <= 0.25
                && effective_edge_truth.confidence >= 0.45;

            if (c_score >= CONFLICT_THRESHOLD && !agrees) || refuted_in_memory {
                if !is_negated && effective_edge_truth.frequency <= 0.35 {
                    let verdict_status = if (effective_edge_truth.frequency <= 0.25
                        && effective_edge_truth.confidence >= 0.45)
                        || effective_edge_truth.confidence >= 0.55
                    {
                        TruthStatus::Refuted
                    } else {
                        TruthStatus::ContestedConflict
                    };
                    return AnswerReport {
                        question: claim.to_string(),
                        answer: format!(
                            "Утверждение «{claim}» опровергнуто доказательствами: «{stmt}» (f={:.2}, c={:.2}, статус: {}).",
                            edge.truth.frequency,
                            edge.truth.confidence,
                            edge.status.display_ru()
                        ),
                        confidence: edge.truth.confidence,
                        status: verdict_status,
                        proof_chain: proof,
                        hdc_associations,
                        unresolved_conflicts: vec![format!(
                            "Опровергнуто доказательствами: «{stmt}» (f={:.2}, c={:.2})",
                            edge.truth.frequency, edge.truth.confidence
                        )],
                    };
                }

                let verdict_status = if effective_edge_truth.confidence >= 0.55 {
                    TruthStatus::Refuted
                } else {
                    TruthStatus::ContestedConflict
                };
                return AnswerReport {
                    question: claim.to_string(),
                    answer: format!(
                        "Утверждение «{claim}» противоречит имеющимся данным (индекс конфликта {:.2}). В памяти зафиксировано: «{stmt}» (f={:.2}, c={:.2}, статус: {}).",
                        c_score,
                        edge.truth.frequency,
                        edge.truth.confidence,
                        edge.status.display_ru()
                    ),
                    confidence: edge.truth.confidence,
                    status: verdict_status,
                    proof_chain: proof,
                    hdc_associations,
                    unresolved_conflicts: vec![format!(
                        "Утверждение пользователя противоречит подтверждённой связи «{stmt}» (f={:.2}, c={:.2})",
                        edge.truth.frequency, edge.truth.confidence
                    )],
                };
            }

            if agrees {
                let verdict = if is_negated && edge.status == TruthStatus::Refuted {
                    TruthStatus::VerifiedFact
                } else {
                    edge.status
                };
                return AnswerReport {
                    question: claim.to_string(),
                    answer: format!(
                        "Утверждение «{claim}» согласуется с графом знаний: «{stmt}» (статус: {}, f={:.2}, c={:.2}, источников: {}).",
                        verdict.display_ru(),
                        edge.truth.frequency,
                        edge.truth.confidence,
                        edge.evidence_count
                    ),
                    confidence: edge.truth.confidence,
                    status: verdict,
                    proof_chain: proof,
                    hdc_associations,
                    unresolved_conflicts: Vec::new(),
                };
            }
        }

        // Check strictly DIRECTED positive causal/taxonomic path (subject -> ... -> object) up to depth 3.
        // Never traverses backwards across shared hubs (e.g. A —IsA→ Hub ←IsA— B —Uses→ C)
        // and never uses refuted or contested edges as support.
        if let Some(path) = self.bfs_directed_support_path(subj.id, obj.id, 3) {
            let mut combined = path[0].truth;
            for step in path.iter().skip(1) {
                combined = TruthValue::deduction(combined, step.truth);
            }
            let proof_chain: Vec<ProofStep> = path.iter().map(edge_to_proof_step).collect();
            let chain_text = path
                .iter()
                .map(format_edge_statement)
                .collect::<Vec<_>>()
                .join(" → ");

            let status = if is_negated && combined.frequency >= 0.60 && combined.confidence >= 0.45 {
                TruthStatus::ContestedConflict
            } else {
                TruthStatus::classify(combined, 1, false)
            };

            let answer = if is_negated {
                format!(
                    "Утверждение «{claim}» ставится под сомнение направленной цепочкой в графе: {chain_text} (совокупная NARS f={:.2}, c={:.2}).",
                    combined.frequency, combined.confidence
                )
            } else {
                format!(
                    "Обнаружена косвенная поддержка утверждения «{claim}» через направленную цепочку: {chain_text} (совокупная NARS f={:.2}, c={:.2}).",
                    combined.frequency, combined.confidence
                )
            };

            return AnswerReport {
                question: claim.to_string(),
                answer,
                confidence: combined.confidence,
                status,
                proof_chain,
                hdc_associations,
                unresolved_conflicts: Vec::new(),
            };
        }

        // Check alternative mutually exclusive measurement/type facts for subject.
        if let Some(p) = pred_hint {
            if matches!(p, RelationPredicate::MeasuredAs | RelationPredicate::Uses) {
                let alternatives: Vec<&RelationEdge> = edges
                    .iter()
                    .filter(|e| {
                        e.subject_id == subj.id
                            && e.predicate == p
                            && e.object_id != obj.id
                            && e.truth.frequency >= 0.70
                            && e.truth.confidence >= 0.65
                    })
                    .collect();

                if !alternatives.is_empty() && !is_negated {
                    let alt_text = alternatives
                        .iter()
                        .map(|e| format_edge_statement(e))
                        .collect::<Vec<_>>()
                        .join("; ");
                    return AnswerReport {
                        question: claim.to_string(),
                        answer: format!(
                            "Прямой связи между «{}» и «{}» не найдено, однако для «{}» зафиксированы иные подтверждённые значения: {alt_text}. Требуется перепроверка.",
                            subj.display_name, obj.display_name, subj.display_name
                        ),
                        confidence: alternatives[0].truth.confidence * 0.5,
                        status: TruthStatus::Hypothesis,
                        proof_chain: alternatives.iter().map(|e| edge_to_proof_step(e)).collect(),
                        hdc_associations,
                        unresolved_conflicts: Vec::new(),
                    };
                }
            }
        }

        AnswerReport {
            question: claim.to_string(),
            answer: format!(
                "Понятия «{}» и «{}» известны, но связь между ними ещё не подтверждена и не опровергнута в графе знаний (статус: Гипотеза).",
                subj.display_name, obj.display_name
            ),
            confidence: 0.20,
            status: TruthStatus::Hypothesis,
            proof_chain: Vec::new(),
            hdc_associations,
            unresolved_conflicts: Vec::new(),
        }
    }

    fn evaluate_single_concept_claim(
        &self,
        claim: &str,
        concept: &ConceptNode,
        missing_target: Option<&str>,
        _is_negated: bool,
    ) -> AnswerReport {
        let edges = self.load_edges_for_concept(concept.id);
        let proof_chain: Vec<ProofStep> = edges.iter().take(6).map(edge_to_proof_step).collect();
        let hdc_associations = self.hdc_nearest(&concept.canonical, 5);

        let extra = match missing_target {
            Some(t) if !t.trim().is_empty() => format!(
                " Вторая часть утверждения («{}») ещё не изучена в графе.",
                t.trim()
            ),
            _ => String::new(),
        };

        let known_summary = if edges.is_empty() {
            "По этому понятию пока нет подтверждённых связей.".to_string()
        } else {
            let items = edges
                .iter()
                .take(4)
                .map(format_edge_statement)
                .collect::<Vec<_>>()
                .join("; ");
            format!("Известные факты о «{}»: {items}.", concept.display_name)
        };

        AnswerReport {
            question: claim.to_string(),
            answer: format!(
                "Недостаточно данных для окончательной верификации утверждения «{claim}».{extra} {known_summary}"
            ),
            confidence: 0.25,
            status: TruthStatus::Hypothesis,
            proof_chain,
            hdc_associations,
            unresolved_conflicts: Vec::new(),
        }
    }

    // -------------------------------------------------------------------------
    // Graph search & concept matching helpers
    // -------------------------------------------------------------------------

    /// Exploratory undirected BFS shortest path for `"как связаны X и Y?"` queries.
    /// Returns each hop paired with `is_forward` (`true` for `subject -> object`,
    /// `false` for reverse traversal `object -> subject`).
    fn bfs_shortest_path_with_direction(
        &self,
        start_id: i64,
        goal_id: i64,
        max_depth: usize,
    ) -> Option<Vec<(RelationEdge, bool)>> {
        if start_id == goal_id {
            return Some(Vec::new());
        }

        let all_edges = self.load_all_edges();
        let mut adj: HashMap<i64, Vec<(i64, usize, bool)>> = HashMap::new();
        // Push forward hops first so directed paths are preferred on ties.
        for (idx, edge) in all_edges.iter().enumerate() {
            adj.entry(edge.subject_id)
                .or_default()
                .push((edge.object_id, idx, true));
        }
        for (idx, edge) in all_edges.iter().enumerate() {
            adj.entry(edge.object_id)
                .or_default()
                .push((edge.subject_id, idx, false));
        }

        let mut visited: HashSet<i64> = HashSet::new();
        let mut parent: HashMap<i64, (i64, usize, bool)> = HashMap::new();
        let mut queue: VecDeque<(i64, usize)> = VecDeque::new();

        visited.insert(start_id);
        queue.push_back((start_id, 0));

        while let Some((curr, depth)) = queue.pop_front() {
            if depth >= max_depth {
                continue;
            }
            let Some(neighbors) = adj.get(&curr) else {
                continue;
            };
            for &(next, edge_idx, is_forward) in neighbors {
                if visited.insert(next) {
                    parent.insert(next, (curr, edge_idx, is_forward));
                    if next == goal_id {
                        let mut path_steps = Vec::new();
                        let mut trace = goal_id;
                        while let Some(&(prev, e_idx, fwd)) = parent.get(&trace) {
                            path_steps.push((e_idx, fwd));
                            trace = prev;
                            if trace == start_id {
                                break;
                            }
                        }
                        path_steps.reverse();
                        return Some(
                            path_steps
                                .into_iter()
                                .map(|(i, fwd)| (all_edges[i].clone(), fwd))
                                .collect(),
                        );
                    }
                    queue.push_back((next, depth + 1));
                }
            }
        }

        None
    }

    /// Strictly directed forward BFS for `verify_claim` evidential support.
    /// Follows ONLY outgoing edges (`edge.subject_id == curr`) with positive support
    /// (`frequency >= 0.55`) and non-refuted, non-contested status.
    fn bfs_directed_support_path(
        &self,
        start_id: i64,
        goal_id: i64,
        max_depth: usize,
    ) -> Option<Vec<RelationEdge>> {
        if start_id == goal_id {
            return Some(Vec::new());
        }

        let all_edges = self.load_all_edges();
        let mut adj: HashMap<i64, Vec<(i64, usize)>> = HashMap::new();
        for (idx, edge) in all_edges.iter().enumerate() {
            if edge.truth.frequency < 0.55
                || edge.predicate == RelationPredicate::Contradicts
                || edge.status == TruthStatus::Refuted
                || edge.status == TruthStatus::ContestedConflict
            {
                continue;
            }
            adj.entry(edge.subject_id)
                .or_default()
                .push((edge.object_id, idx));
        }

        let mut visited: HashSet<i64> = HashSet::new();
        let mut parent: HashMap<i64, (i64, usize)> = HashMap::new();
        let mut queue: VecDeque<(i64, usize)> = VecDeque::new();

        visited.insert(start_id);
        queue.push_back((start_id, 0));

        while let Some((curr, depth)) = queue.pop_front() {
            if depth >= max_depth {
                continue;
            }
            let Some(neighbors) = adj.get(&curr) else {
                continue;
            };
            for &(next, edge_idx) in neighbors {
                if visited.insert(next) {
                    parent.insert(next, (curr, edge_idx));
                    if next == goal_id {
                        let mut path_indices = Vec::new();
                        let mut trace = goal_id;
                        while let Some(&(prev, e_idx)) = parent.get(&trace) {
                            path_indices.push(e_idx);
                            trace = prev;
                            if trace == start_id {
                                break;
                            }
                        }
                        path_indices.reverse();
                        return Some(
                            path_indices
                                .into_iter()
                                .map(|i| all_edges[i].clone())
                                .collect(),
                        );
                    }
                    queue.push_back((next, depth + 1));
                }
            }
        }

        None
    }

    fn concept_hdc_similarity(&self, id_a: i64, id_b: i64) -> Option<f64> {
        let all = self.load_all_concepts_with_hdc();
        let hv_a = all.iter().find(|(n, _, _)| n.id == id_a).map(|(_, _, c)| *c)?;
        let hv_b = all.iter().find(|(n, _, _)| n.id == id_b).map(|(_, _, c)| *c)?;
        Some(hv_a.similarity(&hv_b))
    }

    fn find_best_concept(&self, raw_query: &str) -> Option<ConceptNode> {
        let key = normalize_concept_key(raw_query);
        if key.is_empty() {
            return None;
        }

        if let Some(exact) = self.load_concept_by_canonical(&key) {
            return Some(exact);
        }

        let key_yo = fold_yo(&key);
        let q_tokens: Vec<String> = tokenize_words(&key_yo);
        let all = self.load_all_concepts_with_hdc();

        // 1. Exact ё-folded match
        if let Some((node, _, _)) = all.iter().find(|(n, _, _)| fold_yo(&n.canonical) == key_yo) {
            return Some(node.clone());
        }

        // 2. Best token/substring overlap match
        let mut best: Option<(f64, ConceptNode)> = None;
        for (node, _, _) in all {
            let c_yo = fold_yo(&node.canonical);
            if c_yo.is_empty() {
                continue;
            }

            let mut score = 0.0f64;

            // Whole-word / boundary containment
            if contains_phrase(&key_yo, &c_yo) {
                // Prefer longer concept matches over short substrings
                score = 0.85 + 0.02 * (c_yo.chars().count().min(20) as f64 / 20.0);
            } else if contains_phrase(&c_yo, &key_yo) && key_yo.chars().count() >= 3 {
                score = 0.78;
            } else if !q_tokens.is_empty() {
                let c_tokens = tokenize_words(&c_yo);
                if !c_tokens.is_empty() {
                    let mut matched = 0usize;
                    for qt in &q_tokens {
                        if c_tokens.iter().any(|ct| stem_match(qt, ct)) {
                            matched += 1;
                        }
                    }
                    if matched > 0 {
                        let precision = matched as f64 / c_tokens.len() as f64;
                        let recall = matched as f64 / q_tokens.len() as f64;
                        let f1 = 2.0 * precision * recall / (precision + recall);
                        if f1 >= 0.55 {
                            score = f1 * 0.75;
                        }
                    }
                }
            }

            if score > 0.0 {
                let replace = match &best {
                    None => true,
                    Some((best_score, _)) => score > *best_score,
                };
                if replace {
                    best = Some((score, node));
                }
            }
        }

        best.map(|(_, node)| node)
    }

    fn find_concepts_mentioned_in(&self, text: &str) -> Vec<ConceptNode> {
        let folded = fold_yo(&text.to_lowercase());
        let all = self.load_all_concepts_with_hdc();
        let mut matches: Vec<(usize, usize, ConceptNode)> = Vec::new();

        for (node, _, _) in all {
            let c_yo = fold_yo(&node.canonical);
            if c_yo.chars().count() < 2 {
                continue;
            }
            if let Some(pos) = find_phrase_pos(&folded, &c_yo) {
                matches.push((pos, c_yo.len(), node));
            }
        }

        // Sort by appearance position, preferring longer matches at the same start
        matches.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));

        let mut out = Vec::new();
        let mut seen_ids = HashSet::new();
        for (_, _, node) in matches {
            if seen_ids.insert(node.id) {
                out.push(node);
            }
        }
        out
    }
}

// -----------------------------------------------------------------------------
// Pure NLP parsing helpers (Russian & English, zero LLM)
// -----------------------------------------------------------------------------

struct ParsedClaim {
    subject: Option<String>,
    predicate: Option<RelationPredicate>,
    object: Option<String>,
    is_negated: bool,
}

fn parse_claim_structure(claim: &str) -> ParsedClaim {
    let trimmed = claim.trim().trim_end_matches(['.', '!', '?']);
    let lower = fold_yo(&trimmed.to_lowercase());

    // Ordered from most specific (including negated forms) to general.
    let patterns: &[(&str, RelationPredicate, bool)] = &[
        (" не используется для ", RelationPredicate::Uses, true),
        (" не применяется для ", RelationPredicate::Uses, true),
        (" не предназначен для ", RelationPredicate::Uses, true),
        (" не предназначена для ", RelationPredicate::Uses, true),
        (" не служит для ", RelationPredicate::Uses, true),
        (" не является ", RelationPredicate::IsA, true),
        (" не использует ", RelationPredicate::Uses, true),
        (" не вызывает ", RelationPredicate::Causes, true),
        (" не работает на ", RelationPredicate::RunsOn, true),
        (" не связан с ", RelationPredicate::ConnectsTo, true),
        (" не относится к ", RelationPredicate::RelatedTo, true),
        (" is not used for ", RelationPredicate::Uses, true),
        (" is not a ", RelationPredicate::IsA, true),
        (" is not an ", RelationPredicate::IsA, true),
        (" is not ", RelationPredicate::IsA, true),
        (" does not use ", RelationPredicate::Uses, true),
        (" doesn't use ", RelationPredicate::Uses, true),
        (" does not cause ", RelationPredicate::Causes, true),
        (" does not run on ", RelationPredicate::RunsOn, true),
        (" используется для ", RelationPredicate::Uses, false),
        (" применяется для ", RelationPredicate::Uses, false),
        (" предназначен для ", RelationPredicate::Uses, false),
        (" предназначена для ", RelationPredicate::Uses, false),
        (" служит для ", RelationPredicate::Uses, false),
        (" является частью ", RelationPredicate::PartOf, false),
        (" входит в ", RelationPredicate::PartOf, false),
        (" часть ", RelationPredicate::PartOf, false),
        (" является ", RelationPredicate::IsA, false),
        (" — это ", RelationPredicate::IsA, false),
        (" - это ", RelationPredicate::IsA, false),
        (" это ", RelationPredicate::IsA, false),
        (" использует ", RelationPredicate::Uses, false),
        (" применяет ", RelationPredicate::Uses, false),
        (" вызывает ", RelationPredicate::Causes, false),
        (" приводит к ", RelationPredicate::Causes, false),
        (" работает на ", RelationPredicate::RunsOn, false),
        (" выполняется на ", RelationPredicate::RunsOn, false),
        (" связан с ", RelationPredicate::ConnectsTo, false),
        (" подключается к ", RelationPredicate::ConnectsTo, false),
        (" измерено как ", RelationPredicate::MeasuredAs, false),
        (" противоречит ", RelationPredicate::Contradicts, false),
        (" is used for ", RelationPredicate::Uses, false),
        (" used for ", RelationPredicate::Uses, false),
        (" is part of ", RelationPredicate::PartOf, false),
        (" part of ", RelationPredicate::PartOf, false),
        (" is a ", RelationPredicate::IsA, false),
        (" is an ", RelationPredicate::IsA, false),
        (" is ", RelationPredicate::IsA, false),
        (" uses ", RelationPredicate::Uses, false),
        (" causes ", RelationPredicate::Causes, false),
        (" runs on ", RelationPredicate::RunsOn, false),
        (" connects to ", RelationPredicate::ConnectsTo, false),
        (" measured as ", RelationPredicate::MeasuredAs, false),
        (" contradicts ", RelationPredicate::Contradicts, false),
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
                return ParsedClaim {
                    subject: Some(left.to_string()),
                    predicate: Some(pred),
                    object: Some(right.to_string()),
                    is_negated: negated,
                };
            }
        }
    }

    let is_negated = lower.contains(" не ")
        || lower.starts_with("не ")
        || lower.contains(" not ")
        || lower.contains(" never ");

    ParsedClaim {
        subject: None,
        predicate: None,
        object: None,
        is_negated,
    }
}

fn is_conflict_meta_question(lower: &str) -> bool {
    let cues = [
        "противореч",
        "конфликт",
        "сомнева",
        "спорн",
        "неуверен",
        "conflict",
        "contradict",
        "doubt",
        "uncertain",
        "contested",
    ];
    cues.iter().any(|c| lower.contains(c))
}

fn is_host_meta_question(lower: &str) -> bool {
    // Do not hijack explicit two-concept connection questions like "как связан X и мой ПК?"
    if lower.starts_with("как связан")
        || lower.starts_with("связь между")
        || lower.starts_with("какая связь между")
        || lower.starts_with("how is ")
        || lower.starts_with("how are ")
        || lower.starts_with("connection between ")
    {
        return false;
    }

    let direct_host_cues = [
        "из чего состоит мой пк",
        "из чего состоит компьютер",
        "мой пк",
        "моем компьютере",
        "о моем пк",
        "моем пк",
        "характеристики пк",
        "характеристики компьютера",
        "my pc",
        "my computer",
    ];
    if direct_host_cues.iter().any(|c| lower.contains(c)) {
        return true;
    }

    let has_meta = lower.contains("что ты узнал")
        || lower.contains("что ты знаешь")
        || lower.contains("расскажи")
        || lower.contains("покажи")
        || lower.contains("из чего состоит")
        || lower.contains("характеристики")
        || lower.contains("what do you know")
        || lower.contains("what did you learn");
    let has_host = lower.contains("пк")
        || lower.contains("компьютер")
        || lower.contains("моей систем")
        || lower.contains("моем железе")
        || lower.contains("local host")
        || lower.contains("host machine");
    has_meta && has_host
}

fn is_inventory_meta_question(lower: &str) -> bool {
    let cleaned = lower.trim_matches(|c: char| c.is_whitespace() || matches!(c, '?' | '!' | '.'));
    matches!(
        cleaned,
        "что ты знаешь"
            | "сколько ты знаешь"
            | "что в твоей памяти"
            | "расскажи о себе"
            | "твой статус"
            | "статус"
            | "what do you know"
            | "how much do you know"
            | "status"
            | "summary"
            | "stats"
    ) || cleaned.starts_with("что ты уже знаешь")
        || cleaned.starts_with("что ты узнал вообще")
}

fn extract_connection_pair(question: &str) -> Option<(String, String)> {
    let cleaned = question
        .trim()
        .trim_end_matches(['?', '!', '.'])
        .trim();
    let lower = fold_yo(&cleaned.to_lowercase());

    let prefixes = [
        "как связаны ",
        "как связан ",
        "как связана ",
        "как связано ",
        "связь между ",
        "какая связь между ",
        "что общего между ",
        "как соотносятся ",
        "how is ",
        "how are ",
        "connection between ",
        "relation between ",
        "relationship between ",
        "link between ",
    ];

    let rest = prefixes.iter().find_map(|p| {
        lower.strip_prefix(p).map(|stripped| {
            if lower.len() == cleaned.len() && cleaned.is_char_boundary(p.len()) {
                &cleaned[p.len()..]
            } else {
                stripped
            }
        })
    })?;

    let rest_lower = fold_yo(&rest.to_lowercase());
    let separators = [
        " connected to ",
        " related to ",
        " linked to ",
        " and ",
        " with ",
        " и ",
        " с ",
        " со ",
    ];

    for sep in separators {
        if let Some(pos) = rest_lower.find(sep) {
            let end = pos + sep.len();
            let (a, b) = if rest_lower.len() == rest.len()
                && rest.is_char_boundary(pos)
                && rest.is_char_boundary(end)
            {
                (rest[..pos].trim(), rest[end..].trim())
            } else {
                (rest_lower[..pos].trim(), rest_lower[end..].trim())
            };
            if !a.is_empty() && !b.is_empty() {
                return Some((a.to_string(), b.to_string()));
            }
        }
    }
    None
}

fn strip_question_prefix(question: &str) -> String {
    let cleaned = question
        .trim()
        .trim_end_matches(['?', '!', '.'])
        .trim();
    let lower = fold_yo(&cleaned.to_lowercase());

    let prefixes = [
        "что ты знаешь про ",
        "что ты знаешь о ",
        "что ты знаешь об ",
        "что ты узнал про ",
        "что ты узнал о ",
        "что такое ",
        "кто такой ",
        "кто такая ",
        "расскажи про ",
        "расскажи мне про ",
        "расскажи о ",
        "расскажи об ",
        "объясни что такое ",
        "объясни ",
        "как работает ",
        "зачем нужен ",
        "зачем нужна ",
        "зачем нужно ",
        "what do you know about ",
        "tell me about ",
        "what is a ",
        "what is an ",
        "what is ",
        "what are ",
        "who is ",
        "explain ",
        "describe ",
        "how does ",
    ];

    for p in prefixes {
        if let Some(stripped) = lower.strip_prefix(p) {
            let tail = if lower.len() == cleaned.len() && cleaned.is_char_boundary(p.len()) {
                &cleaned[p.len()..]
            } else {
                stripped
            };
            return tail.trim().to_string();
        }
    }
    cleaned.to_string()
}

fn fold_yo(s: &str) -> String {
    s.replace('ё', "е")
}

fn tokenize_words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric() && !matches!(c, '+' | '#' | '/' | '_' | '-'))
        .filter(|w| w.chars().count() >= 2)
        .map(str::to_string)
        .collect()
}

/// Lightweight Russian/English stem prefix matcher (handles basic case inflections
/// like "языком" / "язык", "процессора" / "процессор") without external NLP libs.
fn stem_match(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    if ac.len() < 4 || bc.len() < 4 {
        return false;
    }
    let min_len = ac.len().min(bc.len());
    let max_len = ac.len().max(bc.len());
    if max_len - min_len > 3 {
        return false;
    }
    let common = ac.iter().zip(bc.iter()).take_while(|(x, y)| x == y).count();
    common >= 4 && (common as f64 / max_len as f64) >= 0.65
}

fn find_phrase_pos(haystack: &str, needle: &str) -> Option<usize> {
    let mut start = 0;
    while let Some(rel) = haystack[start..].find(needle) {
        let pos = start + rel;
        let end = pos + needle.len();
        let left_ok = pos == 0
            || haystack[..pos]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric());
        let right_ok = end == haystack.len()
            || haystack[end..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_alphanumeric());
        if left_ok && right_ok {
            return Some(pos);
        }
        start = pos + needle.chars().next().map_or(1, char::len_utf8);
        if start >= haystack.len() {
            break;
        }
    }
    None
}

fn contains_phrase(haystack: &str, needle: &str) -> bool {
    find_phrase_pos(haystack, needle).is_some()
}

fn format_edge_statement(edge: &RelationEdge) -> String {
    format!(
        "{} {} {}",
        edge.subject_name,
        edge.predicate.display_ru(),
        edge.object_name
    )
}

fn edge_to_proof_step(edge: &RelationEdge) -> ProofStep {
    ProofStep {
        statement: format_edge_statement(edge),
        truth: edge.truth,
        status: edge.status,
        sources: edge.sources.clone(),
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use crate::graph::MuqaMind;
    use crate::nars::{TruthStatus, TruthValue};
    use crate::types::{FactAssertion, RelationPredicate, SourceKind};

    fn seed_demo_mind() -> MuqaMind {
        let mut mind = MuqaMind::open_in_memory().unwrap();

        // Host PC sensor facts
        mind.assert_fact(FactAssertion {
            subject: "Этот ПК".into(),
            subject_category: "host".into(),
            predicate: RelationPredicate::Uses,
            object: "AMD Ryzen 5".into(),
            object_category: "hardware".into(),
            truth: TruthValue::new(0.98, 0.90),
            source_kind: SourceKind::DirectHostSensor,
            source_uri: "host://cpu".into(),
            excerpt: "CPU: AMD Ryzen 5".into(),
        })
        .unwrap();

        // Programming languages & shared context for HDC + BFS path
        for (src, uri) in [
            (SourceKind::WikipediaRu, "https://ru.wikipedia.org/wiki/Rust"),
            (SourceKind::WikipediaEn, "https://en.wikipedia.org/wiki/Rust"),
        ] {
            mind.assert_fact(FactAssertion {
                subject: "Rust".into(),
                subject_category: "software".into(),
                predicate: RelationPredicate::IsA,
                object: "Язык программирования".into(),
                object_category: "concept".into(),
                truth: TruthValue::new(0.95, 0.72),
                source_kind: src,
                source_uri: uri.into(),
                excerpt: "Rust is a programming language".into(),
            })
            .unwrap();
        }
        mind.assert_fact(FactAssertion {
            subject: "Rust".into(),
            subject_category: "software".into(),
            predicate: RelationPredicate::Uses,
            object: "LLVM".into(),
            object_category: "software".into(),
            truth: TruthValue::new(0.92, 0.80),
            source_kind: SourceKind::TechnicalDoc,
            source_uri: "https://rustc-dev-guide.rust-lang.org".into(),
            excerpt: "rustc uses LLVM".into(),
        })
        .unwrap();
        mind.assert_fact(FactAssertion {
            subject: "LLVM".into(),
            subject_category: "software".into(),
            predicate: RelationPredicate::RunsOn,
            object: "AMD Ryzen 5".into(),
            object_category: "hardware".into(),
            truth: TruthValue::new(0.90, 0.75),
            source_kind: SourceKind::TechnicalDoc,
            source_uri: "https://llvm.org/docs".into(),
            excerpt: "LLVM compiles to x86_64 CPUs".into(),
        })
        .unwrap();
        mind.assert_fact(FactAssertion {
            subject: "C++".into(),
            subject_category: "software".into(),
            predicate: RelationPredicate::IsA,
            object: "Язык программирования".into(),
            object_category: "concept".into(),
            truth: TruthValue::new(0.95, 0.75),
            source_kind: SourceKind::WikipediaEn,
            source_uri: "https://en.wikipedia.org/wiki/C++".into(),
            excerpt: "C++ is a programming language".into(),
        })
        .unwrap();
        mind.assert_fact(FactAssertion {
            subject: "C++".into(),
            subject_category: "software".into(),
            predicate: RelationPredicate::Uses,
            object: "LLVM".into(),
            object_category: "software".into(),
            truth: TruthValue::new(0.90, 0.75),
            source_kind: SourceKind::TechnicalDoc,
            source_uri: "https://clang.llvm.org".into(),
            excerpt: "Clang C++ uses LLVM".into(),
        })
        .unwrap();

        // Contested conflict on HTTP/3
        mind.assert_fact(FactAssertion {
            subject: "HTTP/3".into(),
            subject_category: "protocol".into(),
            predicate: RelationPredicate::Uses,
            object: "TCP".into(),
            object_category: "protocol".into(),
            truth: TruthValue::new(0.90, 0.60),
            source_kind: SourceKind::UserClaim,
            source_uri: "user://claim/http3".into(),
            excerpt: "Claim HTTP/3 uses TCP".into(),
        })
        .unwrap();
        mind.assert_fact(FactAssertion {
            subject: "HTTP/3".into(),
            subject_category: "protocol".into(),
            predicate: RelationPredicate::Uses,
            object: "TCP".into(),
            object_category: "protocol".into(),
            truth: TruthValue::new(0.05, 0.85),
            source_kind: SourceKind::RfcStandard,
            source_uri: "https://datatracker.ietf.org/doc/html/rfc9114".into(),
            excerpt: "RFC 9114: HTTP/3 uses QUIC/UDP".into(),
        })
        .unwrap();

        mind
    }

    #[test]
    fn answers_concept_meta_connection_and_unknown_questions() {
        let mind = seed_demo_mind();

        // Concept question
        let ans = mind.answer_question("Что такое Rust?");
        assert_eq!(ans.status, TruthStatus::VerifiedFact);
        assert!(!ans.proof_chain.is_empty());
        assert!(ans.answer.contains("Rust"));
        assert!(!ans.hdc_associations.is_empty());

        // HDC nearest neighbors should place C++ (shared context!) near Rust
        let nearest = mind.hdc_nearest("Rust", 5);
        assert!(
            nearest.iter().any(|(name, sim)| name == "C++" && *sim > 0.56),
            "expected C++ in HDC nearest of Rust, got {nearest:?}"
        );

        // Connection / BFS shortest path question: Rust -> LLVM -> AMD Ryzen 5
        let path_ans = mind.answer_question("Как связан Rust и AMD Ryzen 5?");
        assert_eq!(path_ans.proof_chain.len(), 2);
        assert!(path_ans.confidence > 0.30);
        assert!(path_ans.answer.contains("LLVM"));

        // Meta: conflicts
        let conf_ans = mind.answer_question("Какие противоречия ты нашёл?");
        assert_eq!(conf_ans.status, TruthStatus::ContestedConflict);
        assert!(!conf_ans.unresolved_conflicts.is_empty());

        // Meta: host PC
        let host_ans = mind.answer_question("Что ты узнал о моём ПК?");
        assert!(host_ans.answer.contains("AMD Ryzen 5"));
        assert!(!host_ans.proof_chain.is_empty());

        // Meta: inventory
        let inv_ans = mind.answer_question("Что ты знаешь?");
        assert!(inv_ans.answer.contains("понятий"));

        // Unknown concept: honest admission, zero hallucination
        let unk = mind.answer_question("Что такое Флогистон-9999?");
        assert_eq!(unk.confidence, 0.0);
        assert_eq!(unk.status, TruthStatus::Hypothesis);
        assert!(unk.proof_chain.is_empty());
        assert!(unk.answer.contains("ещё не изучил"));
    }

    #[test]
    fn verify_claim_supports_confirms_refutes_and_flags_conflicts() {
        let mut mind = seed_demo_mind();

        // Confirmed claim
        let ok = mind.verify_claim("Rust является Язык программирования");
        assert_eq!(ok.status, TruthStatus::VerifiedFact);
        assert!(ok.confidence > 0.72);
        assert!(!ok.proof_chain.is_empty());

        // Contradicted / refuted claim (negated verified fact)
        let bad = mind.verify_claim("Rust не является Язык программирования");
        assert_eq!(bad.status, TruthStatus::Refuted);
        assert!(!bad.unresolved_conflicts.is_empty());

        // Already contested claim
        let contested = mind.verify_claim("HTTP/3 использует TCP");
        assert_eq!(contested.status, TruthStatus::ContestedConflict);
        assert!(!contested.unresolved_conflicts.is_empty());

        // Unknown claim
        let unknown = mind.verify_claim("Марс состоит из мармелада");
        assert_eq!(unknown.status, TruthStatus::Hypothesis);
        assert_eq!(unknown.confidence, 0.0);
    }

    #[test]
    fn handles_english_queries_empty_mind_and_tricky_unicode_without_panicking() {
        let mut empty = MuqaMind::open_in_memory().unwrap();
        let inv = empty.answer_question("What do you know?");
        assert_eq!(inv.confidence, 0.0);
        assert!(inv.answer.contains("Tabula Rasa"));

        // Turkish dotted I changes UTF-8 byte length on `.to_lowercase()` — must never panic!
        let _ = empty.answer_question("What is İstanbul?");
        let _ = empty.answer_question("Connection between İstanbul and Ankara?");
        let _ = empty.verify_claim("İstanbul is a city");

        let mind = seed_demo_mind();
        let en_path = mind.answer_question("How is Rust connected to AMD Ryzen 5?");
        assert_eq!(en_path.proof_chain.len(), 2);
        let en_concept = mind.answer_question("What is Rust?");
        assert_eq!(en_concept.status, TruthStatus::VerifiedFact);
    }

    #[test]
    fn host_meta_question_works_for_any_direct_host_sensor_uri_scheme() {
        for uri in ["host://local-telemetry", "local://host-telemetry"] {
            let mut mind = MuqaMind::open_in_memory().unwrap();
            mind.assert_fact(FactAssertion {
                subject: "Локальный хост".into(),
                subject_category: "host".into(),
                predicate: RelationPredicate::MeasuredAs,
                object: "16 ГБ ОЗУ".into(),
                object_category: "telemetry".into(),
                truth: TruthValue::new(0.98, 0.90),
                source_kind: SourceKind::DirectHostSensor,
                source_uri: uri.into(),
                excerpt: "RAM: 16 GB".into(),
            })
            .unwrap();

            for q in [
                "что ты узнал о моём компьютере?",
                "из чего состоит мой ПК?",
                "характеристики ПК",
            ] {
                let ans = mind.answer_question(q);
                assert!(
                    !ans.proof_chain.is_empty(),
                    "empty proof_chain for uri={uri}, q={q}"
                );
                assert!(
                    ans.confidence > 0.5,
                    "expected confidence > 0.5 for uri={uri}, q={q}, got {}",
                    ans.confidence
                );
                assert!(
                    ans.answer.contains("16 ГБ ОЗУ"),
                    "missing telemetry fact in answer for uri={uri}, q={q}: {}",
                    ans.answer
                );
            }
        }
    }

    #[test]
    fn verify_claim_rejects_sibling_hub_fallacy_parses_russian_purpose_and_formats_refuted() {
        // 1. Parse Russian purpose/usage claim patterns
        let parsed = super::parse_claim_structure(
            "DNS используется для преобразования доменных имён в IP-адреса",
        );
        assert_eq!(parsed.subject.as_deref(), Some("DNS"));
        assert_eq!(parsed.predicate, Some(RelationPredicate::Uses));
        assert_eq!(
            parsed.object.as_deref(),
            Some("преобразования доменных имён в IP-адреса")
        );
        assert!(!parsed.is_negated);

        for phrase in [
            "TLS применяется для шифрования трафика",
            "QUIC предназначен для ускорения передачи",
            "Кэш предназначена для снижения задержек",
            "ARP служит для определения MAC-адреса",
        ] {
            let p = super::parse_claim_structure(phrase);
            assert_eq!(p.predicate, Some(RelationPredicate::Uses), "failed: {phrase}");
            assert!(p.subject.is_some() && p.object.is_some());
        }

        // 2. Sibling-hub fallacy guard: HTTP/3 —IsA→ RFC ←IsA— Сетевой стек —Uses→ TCP
        let mut mind = MuqaMind::open_in_memory().unwrap();
        mind.assert_fact(FactAssertion {
            subject: "HTTP/3".into(),
            subject_category: "network".into(),
            predicate: RelationPredicate::IsA,
            object: "Стандарт IETF RFC".into(),
            object_category: "concept".into(),
            truth: TruthValue::new(0.95, 0.85),
            source_kind: SourceKind::RfcStandard,
            source_uri: "https://datatracker.ietf.org/doc/html/rfc9114".into(),
            excerpt: "HTTP/3 is an IETF RFC".into(),
        })
        .unwrap();
        mind.assert_fact(FactAssertion {
            subject: "Сетевой стек".into(),
            subject_category: "network".into(),
            predicate: RelationPredicate::IsA,
            object: "Стандарт IETF RFC".into(),
            object_category: "concept".into(),
            truth: TruthValue::new(0.90, 0.80),
            source_kind: SourceKind::TechnicalDoc,
            source_uri: "https://doc.example/netstack".into(),
            excerpt: "Network stack standardized by RFC".into(),
        })
        .unwrap();
        mind.assert_fact(FactAssertion {
            subject: "Сетевой стек".into(),
            subject_category: "network".into(),
            predicate: RelationPredicate::Uses,
            object: "TCP".into(),
            object_category: "network".into(),
            truth: TruthValue::new(0.95, 0.85),
            source_kind: SourceKind::TechnicalDoc,
            source_uri: "https://doc.example/netstack-tcp".into(),
            excerpt: "Network stack uses TCP".into(),
        })
        .unwrap();

        let claim_res = mind.verify_claim("HTTP/3 использует TCP");
        assert!(
            !claim_res.answer.contains("косвенная поддержка"),
            "sibling-hub fallacy triggered false indirect support: {}",
            claim_res.answer
        );
        assert_eq!(claim_res.status, TruthStatus::Hypothesis);
        assert!(claim_res.proof_chain.is_empty());

        // Exploratory connection question STILL explains the undirected link & labels reverse hop with ←
        let conn = mind.answer_question("Как связан HTTP/3 и TCP?");
        assert_eq!(conn.proof_chain.len(), 3);
        assert!(
            conn.answer.contains('←'),
            "expected reverse hop arrow ← in connection explanation: {}",
            conn.answer
        );

        // 3. Refuted edge (f=0.10, c=0.50) must return Refuted with clear wording (never "противоречит факту")
        mind.assert_fact(FactAssertion {
            subject: "Земля".into(),
            subject_category: "science".into(),
            predicate: RelationPredicate::IsA,
            object: "плоская".into(),
            object_category: "concept".into(),
            truth: TruthValue::new(0.10, 0.50),
            source_kind: SourceKind::WikipediaRu,
            source_uri: "https://ru.wikipedia.org/wiki/Земля".into(),
            excerpt: "Земля имеет форму геоида, а не плоская".into(),
        })
        .unwrap();

        let flat = mind.verify_claim("Земля является плоская");
        assert_eq!(flat.status, TruthStatus::Refuted);
        assert!(
            flat.answer.contains("опровергнуто доказательствами"),
            "unexpected refuted wording: {}",
            flat.answer
        );
        assert!(
            !flat.answer.contains("противоречит факту"),
            "confusing refuted wording still present: {}",
            flat.answer
        );
        assert!(flat
            .unresolved_conflicts
            .iter()
            .all(|c| !c.contains("противоречит факту")));
    }
}
