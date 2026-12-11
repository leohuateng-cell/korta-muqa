//! Pei Wang NARS (Non-Axiomatic Reasoning System) Truth Value calculus.
//!
//! Implements evidence-weighted truth values `(frequency, confidence)`,
//! evidence pooling (`revision`), syllogistic inference (`deduction`,
//! `induction`, `abduction`), contradiction scoring (`conflict_score`),
//! and epistemic status classification (`TruthStatus`).

use serde::{Deserialize, Serialize};

/// Minimum conflict score required to flag an edge as contested.
pub const CONFLICT_THRESHOLD: f64 = 0.30;

/// Evidential horizon parameter `k` in Pei Wang's NARS (`c = w / (w + k)`).
const EVIDENCE_HORIZON: f64 = 1.0;

/// Maximum allowable confidence (NARS never reaches absolute certainty 1.0).
const MAX_CONFIDENCE: f64 = 0.99;

/// A Pei Wang NARS truth value pair `(frequency, confidence)`.
///
/// - `frequency` (`f` in `[0.0, 1.0]`): ratio of positive evidence `w+ / w`.
/// - `confidence` (`c` in `[0.0, 0.99]`): total evidence weight mapped via `w / (w + k)`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TruthValue {
    pub frequency: f64,
    pub confidence: f64,
}

impl TruthValue {
    /// Creates a new `TruthValue`, clamping `frequency` to `0.0..=1.0`
    /// and `confidence` to `0.0..=0.99`. Non-finite values default safely.
    pub fn new(frequency: f64, confidence: f64) -> Self {
        let f = if frequency.is_finite() {
            frequency.clamp(0.0, 1.0)
        } else {
            0.5
        };
        let c = if confidence.is_finite() {
            confidence.clamp(0.0, MAX_CONFIDENCE)
        } else {
            0.0
        };
        Self {
            frequency: f,
            confidence: c,
        }
    }

    /// Default prior for a freshly encountered unverified hypothesis.
    pub fn default_hypothesis() -> Self {
        Self::new(0.75, 0.35)
    }

    /// Converts confidence to total evidence weight `w = k * c / (1 - c)`.
    #[inline]
    pub fn evidence_weight(&self) -> f64 {
        let c = self.confidence.clamp(0.0, MAX_CONFIDENCE);
        EVIDENCE_HORIZON * c / (1.0 - c)
    }

    /// Epistemic uncertainty `1.0 - confidence`.
    #[inline]
    pub fn uncertainty(&self) -> f64 {
        (1.0 - self.confidence.clamp(0.0, MAX_CONFIDENCE)).clamp(0.0, 1.0)
    }

    /// NARS decision-making expectation: `e = c * (f - 0.5) + 0.5`.
    #[inline]
    pub fn expectation(&self) -> f64 {
        self.confidence * (self.frequency - 0.5) + 0.5
    }

    /// NARS revision rule: pools two independent bodies of evidence.
    ///
    /// Uses evidence weights `w_i = c_i / (1 - c_i)`:
    /// - `w = w1 + w2`
    /// - `f = (w1 * f1 + w2 * f2) / w`
    /// - `c = w / (w + 1)`
    pub fn revision(self, other: Self) -> Self {
        let a = Self::new(self.frequency, self.confidence);
        let b = Self::new(other.frequency, other.confidence);

        let w1 = a.evidence_weight();
        let w2 = b.evidence_weight();
        let w = w1 + w2;

        if w <= 1e-12 {
            return Self::new(0.5 * (a.frequency + b.frequency), 0.0);
        }

        let f = (w1 * a.frequency + w2 * b.frequency) / w;
        let c = w / (w + EVIDENCE_HORIZON);
        Self::new(f, c)
    }

    /// NARS strong syllogistic deduction: from `A -> B` and `B -> C`, infer `A -> C`.
    ///
    /// - `f = f_ab * f_bc`
    /// - `c = f_ab * f_bc * c_ab * c_bc`
    pub fn deduction(ab: Self, bc: Self) -> Self {
        let ab = Self::new(ab.frequency, ab.confidence);
        let bc = Self::new(bc.frequency, bc.confidence);

        let f = ab.frequency * bc.frequency;
        let c = f * ab.confidence * bc.confidence;
        Self::new(f, c)
    }

    /// NARS weak syllogistic induction: from `M -> P` and `M -> S`, infer `S -> P`.
    ///
    /// - `w+ = f_mp * f_ms * c_mp * c_ms`
    /// - `w  = f_ms * c_mp * c_ms`
    /// - `f  = w+ / w`
    /// - `c  = w / (w + k)`
    pub fn induction(mp: Self, ms: Self) -> Self {
        let mp = Self::new(mp.frequency, mp.confidence);
        let ms = Self::new(ms.frequency, ms.confidence);

        let w_pos = mp.frequency * ms.frequency * mp.confidence * ms.confidence;
        let w = ms.frequency * mp.confidence * ms.confidence;
        if w <= 1e-12 {
            return Self::new(0.5, 0.0);
        }

        let f = w_pos / w;
        let c = w / (w + EVIDENCE_HORIZON);
        Self::new(f, c)
    }

    /// NARS weak syllogistic abduction: from `P -> M` and `S -> M`, infer `S -> P`.
    ///
    /// - `w+ = f_pm * f_sm * c_pm * c_sm`
    /// - `w  = f_pm * c_pm * c_sm`
    /// - `f  = w+ / w`
    /// - `c  = w / (w + k)`
    pub fn abduction(pm: Self, sm: Self) -> Self {
        let pm = Self::new(pm.frequency, pm.confidence);
        let sm = Self::new(sm.frequency, sm.confidence);

        let w_pos = pm.frequency * sm.frequency * pm.confidence * sm.confidence;
        let w = pm.frequency * pm.confidence * sm.confidence;
        if w <= 1e-12 {
            return Self::new(0.5, 0.0);
        }

        let f = w_pos / w;
        let c = w / (w + EVIDENCE_HORIZON);
        Self::new(f, c)
    }

    /// Computes evidential conflict score between two truth values:
    /// `|f1 - f2| * min(c1, c2)`.
    pub fn conflict_score(self, other: Self) -> f64 {
        let a = Self::new(self.frequency, self.confidence);
        let b = Self::new(other.frequency, other.confidence);
        (a.frequency - b.frequency).abs() * a.confidence.min(b.confidence)
    }
}

impl Default for TruthValue {
    fn default() -> Self {
        Self::default_hypothesis()
    }
}

/// Epistemic classification of a concept or relation under NARS Truth Mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TruthStatus {
    VerifiedFact,
    StrongBelief,
    Hypothesis,
    ContestedConflict,
    Refuted,
}

impl TruthStatus {
    /// Classifies epistemic status from NARS truth, independent evidence count,
    /// and unresolved contradiction flag.
    pub fn classify(truth: TruthValue, evidence_count: u32, has_conflict: bool) -> TruthStatus {
        let t = TruthValue::new(truth.frequency, truth.confidence);

        if has_conflict {
            return TruthStatus::ContestedConflict;
        }
        if t.frequency <= 0.25 && t.confidence >= 0.55 {
            return TruthStatus::Refuted;
        }
        if (t.confidence >= 0.72 && evidence_count >= 2 && t.frequency >= 0.65)
            || (t.confidence >= 0.84 && t.frequency >= 0.75)
        {
            return TruthStatus::VerifiedFact;
        }
        if t.confidence >= 0.55 && t.frequency >= 0.55 {
            return TruthStatus::StrongBelief;
        }
        TruthStatus::Hypothesis
    }

    /// Stable machine-readable string identifier for SQLite storage.
    pub fn as_str(&self) -> &'static str {
        match self {
            TruthStatus::VerifiedFact => "VerifiedFact",
            TruthStatus::StrongBelief => "StrongBelief",
            TruthStatus::Hypothesis => "Hypothesis",
            TruthStatus::ContestedConflict => "ContestedConflict",
            TruthStatus::Refuted => "Refuted",
        }
    }

    /// Parses a stored status string lossily, defaulting to `Hypothesis`.
    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim() {
            "VerifiedFact" | "verified_fact" | "verified" => TruthStatus::VerifiedFact,
            "StrongBelief" | "strong_belief" | "strong" => TruthStatus::StrongBelief,
            "ContestedConflict" | "contested_conflict" | "conflict" => {
                TruthStatus::ContestedConflict
            }
            "Refuted" | "refuted" => TruthStatus::Refuted,
            _ => TruthStatus::Hypothesis,
        }
    }

    /// Clean Russian human-readable label for UI and answers.
    pub fn display_ru(&self) -> &'static str {
        match self {
            TruthStatus::VerifiedFact => "Подтверждённый факт",
            TruthStatus::StrongBelief => "Устойчивое убеждение",
            TruthStatus::Hypothesis => "Гипотеза",
            TruthStatus::ContestedConflict => "Спорное противоречие",
            TruthStatus::Refuted => "Опровергнуто",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_frequency_and_confidence() {
        let t1 = TruthValue::new(1.5, 1.0);
        assert_eq!(t1.frequency, 1.0);
        assert_eq!(t1.confidence, 0.99);

        let t2 = TruthValue::new(-0.3, -0.5);
        assert_eq!(t2.frequency, 0.0);
        assert_eq!(t2.confidence, 0.0);

        let t3 = TruthValue::new(f64::NAN, f64::INFINITY);
        assert_eq!(t3.frequency, 0.5);
        assert_eq!(t3.confidence, 0.0);
    }

    #[test]
    fn expectation_matches_formula() {
        let neutral = TruthValue::new(0.9, 0.0);
        assert!((neutral.expectation() - 0.5).abs() < 1e-12);

        let strong = TruthValue::new(0.9, 0.8);
        assert!((strong.expectation() - (0.8 * 0.4 + 0.5)).abs() < 1e-12);
    }

    #[test]
    fn revision_pools_independent_evidence_commutatively() {
        let a = TruthValue::new(0.9, 0.6);
        let b = TruthValue::new(0.85, 0.6);

        let r1 = a.revision(b);
        let r2 = b.revision(a);

        assert!((r1.frequency - r2.frequency).abs() < 1e-12);
        assert!((r1.confidence - r2.confidence).abs() < 1e-12);
        // w1 = 1.5, w2 = 1.5 => w = 3.0 => c = 3/4 = 0.75
        assert!((r1.confidence - 0.75).abs() < 1e-12);
        assert!((r1.frequency - 0.875).abs() < 1e-12);
    }

    #[test]
    fn revision_of_opposing_evidence_averages_frequency_and_raises_confidence() {
        let pos = TruthValue::new(0.95, 0.6);
        let neg = TruthValue::new(0.05, 0.6);
        let rev = pos.revision(neg);

        assert!((rev.frequency - 0.5).abs() < 1e-12);
        assert!((rev.confidence - 0.75).abs() < 1e-12);
        assert!((pos.conflict_score(neg) - 0.54).abs() < 1e-12);
    }

    #[test]
    fn syllogistic_deduction_induction_abduction() {
        let ab = TruthValue::new(0.9, 0.8);
        let bc = TruthValue::new(0.8, 0.75);

        let ded = TruthValue::deduction(ab, bc);
        assert!((ded.frequency - 0.72).abs() < 1e-12);
        assert!((ded.confidence - (0.72 * 0.8 * 0.75)).abs() < 1e-12);
        assert!(ded.confidence < ab.confidence && ded.confidence < bc.confidence);

        let ind = TruthValue::induction(ab, bc);
        assert!((ind.frequency - 0.9).abs() < 1e-12);
        // Weak inference confidence stays strictly below 0.5
        assert!(ind.confidence > 0.0 && ind.confidence < 0.5);

        let abd = TruthValue::abduction(ab, bc);
        assert!((abd.frequency - 0.8).abs() < 1e-12);
        assert!(abd.confidence > 0.0 && abd.confidence < 0.5);
    }

    #[test]
    fn truth_status_classification_covers_all_variants() {
        // Conflict always dominates
        assert_eq!(
            TruthStatus::classify(TruthValue::new(0.95, 0.95), 5, true),
            TruthStatus::ContestedConflict
        );

        // Refuted
        assert_eq!(
            TruthStatus::classify(TruthValue::new(0.15, 0.65), 2, false),
            TruthStatus::Refuted
        );

        // Verified via multi-source corroboration
        assert_eq!(
            TruthStatus::classify(TruthValue::new(0.80, 0.75), 2, false),
            TruthStatus::VerifiedFact
        );

        // Verified via direct high-precision hardware sensor (single source, c >= 0.84, f >= 0.75)
        assert_eq!(
            TruthStatus::classify(TruthValue::new(0.95, 0.88), 1, false),
            TruthStatus::VerifiedFact
        );

        // Single-source c=0.75 is NOT yet VerifiedFact (needs >=2 sources or c>=0.84) -> StrongBelief
        assert_eq!(
            TruthStatus::classify(TruthValue::new(0.85, 0.75), 1, false),
            TruthStatus::StrongBelief
        );

        // Low confidence -> Hypothesis
        assert_eq!(
            TruthStatus::classify(TruthValue::new(0.85, 0.40), 1, false),
            TruthStatus::Hypothesis
        );
        assert!((CONFLICT_THRESHOLD - 0.30).abs() < 1e-12);
    }
}
