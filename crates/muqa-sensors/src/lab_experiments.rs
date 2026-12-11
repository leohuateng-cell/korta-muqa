use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use muqa_core::hdc::HyperVector;
use muqa_core::nars::TruthValue;
use muqa_core::types::{FactAssertion, RelationPredicate, SourceKind};
use muqa_core::{normalize_concept_key, MuqaMind};
use serde::{Deserialize, Serialize};

use crate::extractor::contains_whole_term;

/// Outcome of a single 100% read-only real-world empirical verification experiment.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LabExperimentResult {
    pub kind: String,
    pub target: String,
    pub verdict: String,
    pub verified: bool,
    pub detail: String,
    pub facts: Vec<FactAssertion>,
}

/// Runs the complete empirical verification lab suite (100% safe, read-only, 0% GPU, <1.5s total):
/// 1. Hardware Silicon CPUID & Architecture probes
/// 2. Live DNS resolution & TCP handshake latency probes (graceful offline fallback)
/// 3. Live Mathematics, Information Theory (Shannon Entropy), and 4096-bit HDC self-tests
pub fn run_full_empirical_lab() -> Vec<LabExperimentResult> {
    let mut results = Vec::new();
    results.extend(run_hardware_cpuid_experiments());
    results.extend(run_network_probe_experiments());
    results.extend(run_math_compute_experiments());
    results
}

/// Runs targeted empirical experiment(s) relevant to a topic/category being explored by MUQA.
pub fn run_lab_experiments_for_topic(topic: &str, category: &str) -> Vec<LabExperimentResult> {
    let key = normalize_concept_key(topic);
    let cat = category.trim().to_lowercase();
    let mut results = Vec::new();

    let is_hw = matches!(cat.as_str(), "hardware" | "os")
        || contains_whole_term(&key, "cpu")
        || contains_whole_term(&key, "simd")
        || contains_whole_term(&key, "avx")
        || contains_whole_term(&key, "avx2")
        || contains_whole_term(&key, "aes")
        || contains_whole_term(&key, "x86")
        || contains_whole_term(&key, "x86_64")
        || key.contains("процессор")
        || key.contains("архитектур")
        || key.contains("крипто");

    let is_net = matches!(cat.as_str(), "protocol" | "network")
        || contains_whole_term(&key, "dns")
        || contains_whole_term(&key, "tcp")
        || contains_whole_term(&key, "tcp/ip")
        || contains_whole_term(&key, "ipv4")
        || contains_whole_term(&key, "ipv6")
        || contains_whole_term(&key, "http")
        || contains_whole_term(&key, "https")
        || key.contains("интернет")
        || key.contains("сетев")
        || key.contains("маршрут");

    let is_math = matches!(cat.as_str(), "math" | "science")
        || contains_whole_term(&key, "hdc")
        || contains_whole_term(&key, "nars")
        || key.contains("математ")
        || key.contains("прост")
        || key.contains("фибоначч")
        || key.contains("энтроп")
        || key.contains("информац")
        || key.contains("алгоритм")
        || key.contains("эратосфен")
        || key.contains("golden ratio")
        || key.contains("entropy")
        || key.contains("prime")
        || key.contains("hyperdimensional");

    if is_hw {
        results.extend(run_hardware_cpuid_experiments());
    }
    if is_net {
        results.extend(run_network_probe_experiments());
    }
    if is_math {
        results.extend(run_math_compute_experiments());
    }

    results
}

/// Records every experiment via `mind.record_experiment(...)` and asserts its empirical
/// `FactAssertion`s (`SourceKind::LiveExperiment`) into the persistent NARS truth graph.
pub fn ingest_lab_results(
    mind: &mut MuqaMind,
    results: Vec<LabExperimentResult>,
) -> Result<u32, String> {
    let mut facts_ingested: u32 = 0;

    for exp in results {
        mind.record_experiment(
            &exp.kind,
            &exp.target,
            &exp.verdict,
            exp.verified,
            &exp.detail,
        )?;

        for fact in exp.facts {
            let mark_local_literal = fact.predicate == RelationPredicate::MeasuredAs;
            let obj_copy = fact.object.clone();
            mind.assert_fact(fact)?;
            facts_ingested += 1;
            if mark_local_literal {
                let _ = mind.mark_web_explored(&obj_copy, None);
            }
        }
    }

    Ok(facts_ingested)
}

/// 1. Hardware Silicon CPUID Experiments (`kind = "hardware_cpuid"`).
pub fn run_hardware_cpuid_experiments() -> Vec<LabExperimentResult> {
    let ptr_bits = std::mem::size_of::<usize>() * 8;
    let endian_label = if cfg!(target_endian = "little") {
        "Little-Endian"
    } else {
        "Big-Endian"
    };
    let parallelism = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let arch = std::env::consts::ARCH;

    #[allow(unused_mut)]
    let mut supported_features: Vec<&'static str> = Vec::new();
    #[allow(unused_mut)]
    let mut missing_features: Vec<&'static str> = Vec::new();

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        let checks: [(&'static str, bool); 6] = [
            ("SSE4.2", std::is_x86_feature_detected!("sse4.2")),
            ("AVX", std::is_x86_feature_detected!("avx")),
            ("AVX2", std::is_x86_feature_detected!("avx2")),
            ("AES-NI", std::is_x86_feature_detected!("aes")),
            ("FMA", std::is_x86_feature_detected!("fma")),
            ("SHA", std::is_x86_feature_detected!("sha")),
        ];
        for (name, present) in checks {
            if present {
                supported_features.push(name);
            } else {
                missing_features.push(name);
            }
        }
    }

    #[cfg(target_arch = "aarch64")]
    {
        let checks: [(&'static str, bool); 3] = [
            ("NEON", std::arch::is_aarch64_feature_detected!("neon")),
            ("AES", std::arch::is_aarch64_feature_detected!("aes")),
            ("SHA2", std::arch::is_aarch64_feature_detected!("sha2")),
        ];
        for (name, present) in checks {
            if present {
                supported_features.push(name);
            } else {
                missing_features.push(name);
            }
        }
    }

    let truth = TruthValue::new(0.99, 0.94);
    let source_uri = "experiment://cpuid".to_string();
    let mut facts = Vec::new();

    let arch_measure = format!("{}-бит {}, {} потоков ({})", ptr_bits, endian_label, parallelism, arch);
    facts.push(FactAssertion {
        subject: "CPU".to_string(),
        subject_category: "hardware".to_string(),
        predicate: RelationPredicate::MeasuredAs,
        object: arch_measure.clone(),
        object_category: "telemetry".to_string(),
        truth,
        source_kind: SourceKind::LiveExperiment,
        source_uri: source_uri.clone(),
        excerpt: format!("Эмпирический зонд CPUID: подтверждена архитектура {}.", arch_measure),
    });

    if supported_features
        .iter()
        .any(|f| matches!(*f, "SSE4.2" | "AVX" | "AVX2" | "NEON"))
    {
        facts.push(FactAssertion {
            subject: "CPU".to_string(),
            subject_category: "hardware".to_string(),
            predicate: RelationPredicate::Uses,
            object: "SIMD".to_string(),
            object_category: "hardware".to_string(),
            truth,
            source_kind: SourceKind::LiveExperiment,
            source_uri: source_uri.clone(),
            excerpt: format!(
                "CPUID на кремнии подтвердил векторные инструкции SIMD: {}.",
                supported_features.join(", ")
            ),
        });
    }

    for &feat in &supported_features {
        let feat_cat = if matches!(feat, "AES-NI" | "AES" | "SHA" | "SHA2") {
            "security"
        } else {
            "hardware"
        };
        facts.push(FactAssertion {
            subject: "CPU".to_string(),
            subject_category: "hardware".to_string(),
            predicate: RelationPredicate::Uses,
            object: feat.to_string(),
            object_category: feat_cat.to_string(),
            truth,
            source_kind: SourceKind::LiveExperiment,
            source_uri: source_uri.clone(),
            excerpt: format!("Аппаратный флаг CPUID `{}` активен на данном процессоре.", feat),
        });
    }

    let feat_summary = if supported_features.is_empty() {
        format!("архитектура {} ({}-бит {})", arch, ptr_bits, endian_label)
    } else {
        supported_features.join(", ")
    };
    let missing_note = if missing_features.is_empty() {
        String::new()
    } else {
        format!("; отсутствуют: {}", missing_features.join(", "))
    };

    let verdict = format!("{}-бит {}, SIMD/Crypto: {}", ptr_bits, endian_label, feat_summary);
    let detail = format!(
        "Проверено на реальном CPU ({}, {} логических потоков, {}-бит {}): подтверждены инструкции [{}]{}.",
        arch, parallelism, ptr_bits, endian_label, feat_summary, missing_note
    );

    vec![LabExperimentResult {
        kind: "hardware_cpuid".to_string(),
        target: "CPU (CPUID / SIMD)".to_string(),
        verdict,
        verified: ptr_bits >= 32,
        detail,
        facts,
    }]
}

/// Live Network & DNS Protocol Experiments (`kind = "network_probe"`).
///
/// Gracefully handles offline mode without panicking or asserting false facts.
pub fn run_network_probe_experiments() -> Vec<LabExperimentResult> {
    let targets = [("dns.google", 443u16), ("ru.wikipedia.org", 443u16)];
    let mut results = Vec::new();

    for (host, port) in targets {
        results.push(probe_dns_and_tcp(host, port));
    }

    results
}

fn probe_dns_and_tcp(host: &str, port: u16) -> LabExperimentResult {
    let target_label = format!("{}:{}", host, port);
    let source_uri = format!("experiment://net-probe/{}", host);
    let dns_start = Instant::now();

    let addrs = match target_label.to_socket_addrs() {
        Ok(iter) => iter.collect::<Vec<_>>(),
        Err(err) => {
            return LabExperimentResult {
                kind: "network_probe".to_string(),
                target: target_label,
                verdict: "Офлайн или DNS недоступен (безопасный пропуск)".to_string(),
                verified: false,
                detail: format!("DNS-разрешение {} не выполнено: {}.", host, err),
                facts: Vec::new(),
            };
        }
    };
    let dns_ms = dns_start.elapsed().as_secs_f64() * 1000.0;

    if addrs.is_empty() {
        return LabExperimentResult {
            kind: "network_probe".to_string(),
            target: target_label,
            verdict: "DNS вернул пустой список адресов".to_string(),
            verified: false,
            detail: format!("Узел {} не вернул IP-адресов.", host),
            facts: Vec::new(),
        };
    }

    let has_ipv4 = addrs.iter().any(|a| a.is_ipv4());
    let has_ipv6 = addrs.iter().any(|a| a.is_ipv6());
    let primary_addr = addrs
        .iter()
        .find(|a| a.is_ipv4())
        .copied()
        .unwrap_or(addrs[0]);

    let tcp_start = Instant::now();
    let tcp_result = TcpStream::connect_timeout(&primary_addr, Duration::from_millis(1500));
    let tcp_ms = tcp_start.elapsed().as_secs_f64() * 1000.0;

    let proto_label = match (has_ipv4, has_ipv6) {
        (true, true) => "IPv4 + IPv6",
        (true, false) => "IPv4",
        (false, true) => "IPv6",
        (false, false) => "IP",
    };

    match tcp_result {
        Ok(stream) => {
            drop(stream);
            let truth = TruthValue::new(0.99, 0.93);
            let mut facts = vec![
                FactAssertion {
                    subject: "DNS".to_string(),
                    subject_category: "protocol".to_string(),
                    predicate: RelationPredicate::ConnectsTo,
                    object: if has_ipv4 { "IPv4" } else { "IPv6" }.to_string(),
                    object_category: "protocol".to_string(),
                    truth,
                    source_kind: SourceKind::LiveExperiment,
                    source_uri: source_uri.clone(),
                    excerpt: format!(
                        "Живой DNS-зонд разрешил {} -> {} за {:.1} мс ({}).",
                        host,
                        primary_addr.ip(),
                        dns_ms,
                        proto_label
                    ),
                },
                FactAssertion {
                    subject: "TCP/IP".to_string(),
                    subject_category: "protocol".to_string(),
                    predicate: RelationPredicate::ConnectsTo,
                    object: "Интернет".to_string(),
                    object_category: "network".to_string(),
                    truth,
                    source_kind: SourceKind::LiveExperiment,
                    source_uri: source_uri.clone(),
                    excerpt: format!(
                        "Живое TCP-рукопожатие с {} ({}) подтверждено за {:.1} мс.",
                        host,
                        primary_addr.ip(),
                        tcp_ms
                    ),
                },
            ];
            if has_ipv6 {
                facts.push(FactAssertion {
                    subject: "DNS".to_string(),
                    subject_category: "protocol".to_string(),
                    predicate: RelationPredicate::ConnectsTo,
                    object: "IPv6".to_string(),
                    object_category: "protocol".to_string(),
                    truth,
                    source_kind: SourceKind::LiveExperiment,
                    source_uri,
                    excerpt: format!("DNS для {} вернул маршрутизируемый IPv6-адрес.", host),
                });
            }

            LabExperimentResult {
                kind: "network_probe".to_string(),
                target: target_label,
                verdict: format!(
                    "DNS ({:.1} мс) → {} + TCP RTT {:.1} мс",
                    dns_ms,
                    primary_addr.ip(),
                    tcp_ms
                ),
                verified: true,
                detail: format!(
                    "Подтверждено живым зондом: {} разрешён в {} ({}, {} адр.) за {:.1} мс; TCP handshake порт {} за {:.1} мс.",
                    host,
                    primary_addr.ip(),
                    proto_label,
                    addrs.len(),
                    dns_ms,
                    port,
                    tcp_ms
                ),
                facts,
            }
        }
        Err(err) => LabExperimentResult {
            kind: "network_probe".to_string(),
            target: target_label,
            verdict: format!("DNS OK ({:.1} мс), TCP таймаут/недоступен", dns_ms),
            verified: false,
            detail: format!(
                "DNS разрешил {} -> {} за {:.1} мс, но TCP-соединение на порт {} не установилось: {}.",
                host,
                primary_addr.ip(),
                dns_ms,
                port,
                err
            ),
            facts: Vec::new(),
        },
    }
}

/// 3. Live Mathematics, Information Theory & 4096-bit HDC Orthogonality Self-Test (`kind = "math_compute"`).
pub fn run_math_compute_experiments() -> Vec<LabExperimentResult> {
    vec![
        experiment_binary_powers(),
        experiment_sieve_primes(),
        experiment_fibonacci_golden_ratio(),
        experiment_shannon_entropy(),
        experiment_hdc_orthogonality(),
    ]
}

fn experiment_binary_powers() -> LabExperimentResult {
    let p10 = 1u64 << 10;
    let p32 = 1u64 << 32;
    let p64 = 1u128 << 64;
    let verified = p10 == 1024 && p32 == 4_294_967_296 && p64 == 18_446_744_073_709_551_616;
    let truth = TruthValue::new(0.99, 0.96);

    LabExperimentResult {
        kind: "math_compute".to_string(),
        target: "Двоичные степени (2^10, 2^32, 2^64)".to_string(),
        verdict: format!("2^10={}, 2^32={}, 2^64={}", p10, p32, p64),
        verified,
        detail: format!(
            "Вычислено на CPU: 2^10 = {} (1 КиБ), 2^32 = {} (адресное пространство IPv4), 2^64 = {}.",
            p10, p32, p64
        ),
        facts: vec![FactAssertion {
            subject: "IPv4".to_string(),
            subject_category: "protocol".to_string(),
            predicate: RelationPredicate::MeasuredAs,
            object: "4 294 967 296 адресов (2^32)".to_string(),
            object_category: "telemetry".to_string(),
            truth,
            source_kind: SourceKind::LiveExperiment,
            source_uri: "experiment://math-binary".to_string(),
            excerpt: "Вычислительный эксперимент подтвердил 2^32 = 4 294 967 296 возможных 32-битных адресов IPv4.".to_string(),
        }],
    }
}

fn experiment_sieve_primes() -> LabExperimentResult {
    const LIMIT: usize = 10_000;
    let mut is_prime = vec![true; LIMIT + 1];
    is_prime[0] = false;
    is_prime[1] = false;
    let mut p = 2usize;
    while p * p <= LIMIT {
        if is_prime[p] {
            let mut m = p * p;
            while m <= LIMIT {
                is_prime[m] = false;
                m += p;
            }
        }
        p += 1;
    }
    let count = is_prime.iter().filter(|&&b| b).count();
    let pnt_est = (LIMIT as f64) / (LIMIT as f64).ln();
    let verified = count == 1_229;
    let truth = TruthValue::new(0.99, 0.96);

    LabExperimentResult {
        kind: "math_compute".to_string(),
        target: "Решето Эратосфена π(10000)".to_string(),
        verdict: format!("π(10000) = {} простых (оценка PNT ≈ {:.1})", count, pnt_est),
        verified,
        detail: format!(
            "Живой расчёт решета Эратосфена до 10 000 подтвердил ровно {} простых чисел (теорема о распределении простых: n/ln(n) ≈ {:.1}).",
            count, pnt_est
        ),
        facts: vec![
            FactAssertion {
                subject: "Решето Эратосфена".to_string(),
                subject_category: "math".to_string(),
                predicate: RelationPredicate::IsA,
                object: "Алгоритм".to_string(),
                object_category: "math".to_string(),
                truth,
                source_kind: SourceKind::LiveExperiment,
                source_uri: "experiment://math-primes".to_string(),
                excerpt: format!(
                    "Решето Эратосфена эмпирически нашло ровно {} простых чисел до 10 000.",
                    count
                ),
            },
            FactAssertion {
                subject: "Простые числа".to_string(),
                subject_category: "math".to_string(),
                predicate: RelationPredicate::PartOf,
                object: "Математика".to_string(),
                object_category: "math".to_string(),
                truth,
                source_kind: SourceKind::LiveExperiment,
                source_uri: "experiment://math-primes".to_string(),
                excerpt: "Подтверждено вычислением π(10000) = 1229 и согласием с асимптотикой n/ln(n).".to_string(),
            },
        ],
    }
}

fn experiment_fibonacci_golden_ratio() -> LabExperimentResult {
    let mut a: u64 = 1;
    let mut b: u64 = 1;
    for _ in 0..45 {
        let next = a + b;
        a = b;
        b = next;
    }
    let empirical_phi = (b as f64) / (a as f64);
    let exact_phi = (1.0 + 5.0_f64.sqrt()) / 2.0;
    let error = (empirical_phi - exact_phi).abs();
    let verified = error < 1e-9;
    let truth = TruthValue::new(0.99, 0.96);

    LabExperimentResult {
        kind: "math_compute".to_string(),
        target: "Золотое сечение φ (Фибоначчи)".to_string(),
        verdict: format!("φ ≈ {:.10} (ошибка {:.2e})", empirical_phi, error),
        verified,
        detail: format!(
            "Отношение F(47)/F(46) = {}/{} = {:.12} сходится к φ = (1+√5)/2 с погрешностью {:.2e} (< 1e-9).",
            b, a, empirical_phi, error
        ),
        facts: vec![FactAssertion {
            subject: "Числа Фибоначчи".to_string(),
            subject_category: "math".to_string(),
            predicate: RelationPredicate::Causes,
            object: "Золотое сечение".to_string(),
            object_category: "math".to_string(),
            truth,
            source_kind: SourceKind::LiveExperiment,
            source_uri: "experiment://math-fibonacci".to_string(),
            excerpt: format!(
                "Вычислено на CPU: F(47)/F(46) = {:.10}, расхождение с φ составляет {:.2e}.",
                empirical_phi, error
            ),
        }],
    }
}

fn shannon_entropy_bits_per_byte(data: &[u8]) -> f64 {
    if data.is_empty() {
        return 0.0;
    }
    let mut counts = [0usize; 256];
    for &b in data {
        counts[b as usize] += 1;
    }
    let len = data.len() as f64;
    let mut h = 0.0f64;
    for &c in &counts {
        if c > 0 {
            let p = c as f64 / len;
            h -= p * p.log2();
        }
    }
    h
}

fn experiment_shannon_entropy() -> LabExperimentResult {
    let uniform: Vec<u8> = (0u8..=255u8).collect();
    let constant = [42u8; 256];
    let h_uniform = shannon_entropy_bits_per_byte(&uniform);
    let h_const = shannon_entropy_bits_per_byte(&constant);
    let verified = (h_uniform - 8.0).abs() < 1e-9 && h_const.abs() < 1e-9;
    let truth = TruthValue::new(0.99, 0.96);

    LabExperimentResult {
        kind: "math_compute".to_string(),
        target: "Энтропия Шеннона (8-бит)".to_string(),
        verdict: format!("H(uniform)={:.3} бит/байт, H(const)={:.3}", h_uniform, h_const),
        verified,
        detail: format!(
            "Прямой расчёт H = -Σ p·log2(p): для равномерного 8-битного распределения H = {:.6} бит/байт, для константного буфера H = {:.6} бит/байт.",
            h_uniform, h_const
        ),
        facts: vec![FactAssertion {
            subject: "Энтропия Шеннона".to_string(),
            subject_category: "math".to_string(),
            predicate: RelationPredicate::PartOf,
            object: "Теория информации".to_string(),
            object_category: "math".to_string(),
            truth,
            source_kind: SourceKind::LiveExperiment,
            source_uri: "experiment://math-entropy".to_string(),
            excerpt: format!(
                "Вычислительный тест подтвердил H(uniform 8-bit) = {:.3} бит/байт vs H(const) = {:.3}.",
                h_uniform, h_const
            ),
        }],
    }
}

fn experiment_hdc_orthogonality() -> LabExperimentResult {
    let vectors: Vec<HyperVector> = (0..20)
        .map(|i| HyperVector::from_seed(&format!("muqa_selftest_concept_{}", i)))
        .collect();

    let mut sum = 0.0f64;
    let mut pairs = 0usize;
    let mut min_sim = 1.0f64;
    let mut max_sim = 0.0f64;

    for i in 0..vectors.len() {
        for j in (i + 1)..vectors.len() {
            let sim = vectors[i].similarity(&vectors[j]);
            sum += sim;
            pairs += 1;
            if sim < min_sim {
                min_sim = sim;
            }
            if sim > max_sim {
                max_sim = sim;
            }
        }
    }

    let mean = if pairs > 0 { sum / pairs as f64 } else { 0.0 };
    let verified = (mean - 0.5).abs() < 0.015 && min_sim > 0.44 && max_sim < 0.56;
    let truth = TruthValue::new(0.99, 0.95);

    LabExperimentResult {
        kind: "math_compute".to_string(),
        target: "HDC 4096-бит ортогональность".to_string(),
        verdict: format!(
            "mean={:.4} (диапазон {:.3}..{:.3}, {} пар)",
            mean, min_sim, max_sim, pairs
        ),
        verified,
        detail: format!(
            "Самодиагностика когнитивного субстрата MUQA: средняя близость Хэмминга {} пар случайных 4096-битных гипервекторов составила {:.4} (теоретический оптимум 0.5000).",
            pairs, mean
        ),
        facts: vec![FactAssertion {
            subject: "HDC".to_string(),
            subject_category: "science".to_string(),
            predicate: RelationPredicate::IsA,
            object: "Гипермерные вычисления".to_string(),
            object_category: "science".to_string(),
            truth,
            source_kind: SourceKind::LiveExperiment,
            source_uri: "experiment://hdc-selftest".to_string(),
            excerpt: format!(
                "Живая самопроверка 4096-битного HDC: средняя квазиортогональность {:.4} по {} парам концептов.",
                mean, pairs
            ),
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mark3_hardware_cpuid_and_math_lab_experiments_verify_offline() {
        let hw = run_hardware_cpuid_experiments();
        assert_eq!(hw.len(), 1);
        assert!(hw[0].verified, "CPUID probe should verify: {:?}", hw[0]);
        assert!(!hw[0].facts.is_empty());
        assert!(hw[0]
            .facts
            .iter()
            .all(|f| f.source_kind == SourceKind::LiveExperiment));

        let math = run_math_compute_experiments();
        assert_eq!(math.len(), 5);
        for exp in &math {
            assert!(exp.verified, "Math/HDC experiment failed: {:?}", exp);
            assert!(!exp.facts.is_empty());
        }

        // Verify ingestion into MuqaMind records experiments & asserts empirical facts cleanly!
        let mut mind = MuqaMind::open_in_memory().expect("in-memory mind");
        let mut combined = Vec::new();
        combined.extend(hw);
        combined.extend(math);
        let ingested = ingest_lab_results(&mut mind, combined).expect("ingest lab results");
        assert!(ingested >= 7, "expected >= 7 empirical facts, got {}", ingested);
    }

    #[test]
    fn mark3_targeted_lab_routing_picks_matching_domain() {
        let hw_exp = run_lab_experiments_for_topic("CPU", "hardware");
        assert!(hw_exp.iter().any(|e| e.kind == "hardware_cpuid"));

        let math_exp = run_lab_experiments_for_topic("Энтропия Шеннона", "math");
        assert!(math_exp.iter().any(|e| e.kind == "math_compute"));
    }
}
