# KORTA-MUQA — Swiss-Watch QA Audit Checklist

Dedicated adversarial audit specification for Pass 1+ verification across `muqa-core`, `muqa-sensors`, and `muqa-server`.

> **Early Pre-Audit Defect Spotted (Defect #0):**
> `apps/muqa-server/Cargo.toml` lines 9–10 declare `muqa-core = { path = "../muqa-core" }` and `muqa-sensors = { path = "../muqa-sensors" }`, which resolve to `apps/muqa-core` instead of `../../crates/muqa-core` and `../../crates/muqa-sensors`. Fix before first workspace build.

---

## 1. Build, Workspace & Compiler Hygiene
- [ ] Fix workspace path dependencies in `apps/muqa-server/Cargo.toml` (`../../crates/muqa-core`, `../../crates/muqa-sensors`).
- [ ] `cargo build -j 4` succeeds with **0 errors** and **0 compiler warnings** (never exceed `-j 4`).
- [ ] `cargo test -j 4` passes **100%** across all workspace crates (and integration tests if added).
- [ ] `cargo clippy --workspace --all-targets -j 4` passes with **0 warnings / panic-prone lints**.
- [ ] Public API strictly matches `ARCHITECTURE_CONTRACT.md` (all structs, enums, field names, method signatures, and `muqa_core` re-exports).

## 2. NARS Mathematical Invariants & Evidence Deduplication (`nars.rs`, `graph.rs`)
- [ ] `TruthValue::new(f, c)` clamps `f` to `0.0..=1.0`, `c` to `0.0..=0.99`, and explicitly sanitizes `NaN` / `±Inf` (`.clamp()` alone propagates `NaN` in Rust!).
- [ ] `expectation()` computes `c * (f - 0.5) + 0.5` and stays strictly within `[0.0, 1.0]`.
- [ ] `revision(self, other)` converts `w = c / (1.0 - c)` safely (never divides by zero since `c <= 0.99`; handles `w1 + w2 == 0.0` without producing `0.0 / 0.0 = NaN`).
- [ ] `deduction`, `induction`, `abduction` preserve bounds `[0.0, 1.0]` / `[0.0, 0.99]`, never inflate confidence above premises in deduction, and never emit `NaN` / `Inf`.
- [ ] `conflict_score(self, other)` equals `|f1 - f2| * min(c1, c2)`, is symmetric, and triggers `ContestedConflict` + logs a `"conflict"` thought whenever `>= 0.30`.
- [ ] **Evidence Deduplication Guard:** Re-ingesting the same `(subject, predicate, object, source_uri)` does **not** repeatedly revise NARS evidence to artificially inflate confidence toward `0.99` (prevents circular self-reinforcement on re-scan or repeat web fetch).
- [ ] `TruthStatus::classify` deterministically maps `VerifiedFact`, `StrongBelief`, `Hypothesis`, `ContestedConflict`, and `Refuted` across boundary values (`evidence_count = 0, 1, 2+`, `has_conflict = true/false`).

## 3. HDC 4096-Bit Algebraic Invariants (`hdc.rs`)
- [ ] Exact dimensionality: `[u64; 64]` (4096 bits), `to_bytes()` always returns 512 bytes, `from_bytes()` round-trips losslessly and returns `None` for any length `!= 512`.
- [ ] Deterministic `from_seed(label)` across runs and Unicode/Cyrillic labels.
- [ ] Near-orthogonality: distinct seeds yield `similarity ∈ [0.44, 0.56]` (mean `≈ 0.50`).
- [ ] Symmetry & identity: `sim(a, a) == 1.0`, `sim(a, b) == sim(b, a)`, range `[0.0, 1.0]`.
- [ ] XOR `bind`: self-inverse (`a.bind(&b).bind(&b) == a`), commutative (`a.bind(&b) == b.bind(&a)`), bound vector near-orthogonal to operands.
- [ ] Cyclic `permute(shift)`: full 4096-bit wrap (`permute(0) == self`, `permute(4096) == self`), invertible via `permute(4096 - shift % 4096)`, **zero shift-overflow panic** when `shift == 0`, `shift % 64 == 0` (no `word >> 64`!), or `shift >= 4096`.
- [ ] `bundle(vectors)`: safe on empty slice `&[]` (no panic), `bundle(&[a]) == a`, deterministic tie-breaking on even vector counts, bundled vector maintains high similarity (`> 0.65`) to each constituent for small bundles.

## 4. SQLite WAL Concurrency, Locking & Persistence (`graph.rs`, `engine_loop.rs`, `main.rs`)
- [ ] SQLite opens with `PRAGMA journal_mode = WAL;`, `PRAGMA synchronous = NORMAL;`, `PRAGMA busy_timeout = 5000;`, and `PRAGMA foreign_keys = ON;`.
- [ ] `open_at(path)` creates missing parent directories automatically without failing.
- [ ] **Lock Contention / Starvation Audit:** Check how `Arc<Mutex<MuqaMind>>` is locked during `explore_topic_on_web` and `verify_claim_on_web`. Holding a global mutex across multi-second blocking HTTP requests will stall `/api/health`, `/api/state`, `/api/ask`, `/api/action pause`, and `/api/shutdown` — flag if lock is held across network I/O!
- [ ] **SQL Injection Safety:** 100% parameterized queries (`params![]`), zero formatted SQL strings with untrusted input.
- [ ] `reset_to_zero()` executes atomically (transaction), wipes all tables + resets any in-memory caches/HDC maps, and leaves `concept_count == 0`, `relation_count == 0`.
- [ ] Background threads check shutdown flag cleanly so `POST /api/shutdown` terminates process with exit code `0` without hanging or leaked threads.

## 5. UTF-8 Russian & Panic-Safety Audit (`extractor.rs`, `reasoner.rs`, `graph.rs`, `main.rs`)
- [ ] **Zero byte-index string slicing panics on Cyrillic/UTF-8:** Grep all `.rs` files for `[..`, `..]` or `.split_at(` on `&str` / `String`. Cyrillic characters are 2 bytes and emojis are 4 bytes — every truncation/windowing MUST use `.chars()`, `.char_indices()`, or `is_char_boundary`.
- [ ] **Zero `.unwrap()` / `.expect()` on untrusted inputs:** No panics on malformed JSON, empty POST body, invalid UTF-8 bytes, missing query params, unexpected HTTP/API JSON from Wikipedia/DDG/arXiv, or empty graph queries.
- [ ] `normalize_concept_key(raw)` handles Cyrillic/Unicode lowercase, trims punctuation/whitespace, collapses spaces, and handles empty/symbol-only strings safely.
- [ ] HTTP request body size cap prevents accidental OOM on huge POST bodies.

## 6. Web UI Security & XSS Audit (`apps/muqa-server/src/ui.html`, `main.rs`)
- [ ] **Zero XSS sinks:** Audit every `innerHTML`, `outerHTML`, `insertAdjacentHTML`, `document.write`, and template literal in `ui.html`. All server-returned strings (concept names, summaries, web excerpts, thought messages, proof steps, conflict notes, user questions) MUST use `textContent` or strict HTML escaping (`&`, `<`, `>`, `"`, `'`).
- [ ] **Safe URL rendering:** Any clickable `source_uri` validates `^https?://` before placing into `href` (blocks `javascript:` / `data:` payloads) and uses `rel="noopener noreferrer"`.
- [ ] Server binds strictly to loopback (`127.0.0.1:<port>`), not `0.0.0.0`.
- [ ] Correct UTF-8 headers: `Content-Type: text/html; charset=utf-8` on `/` and `application/json; charset=utf-8` on `/api/*`.
- [ ] Canvas rendering handles 0 nodes (genesis / post-reset), large node counts, and window resize without `NaN` coordinates or JS console errors.

## 7. Zero-GPU, Low-RAM, Read-Only Host & Polite Open-Web Ethics
- [ ] **Zero GPU usage:** No CUDA/WGPU/Vulkan/ML runtime dependencies; `nvidia-smi` confirms `0 MiB` VRAM used by `muqa-server.exe`.
- [ ] **RAM footprint:** Steady-state WorkingSet `< 40 MB`.
- [ ] **100% Read-Only Host Sensor (`host_sensor.rs`):** Only reads OS/hardware/network interface metadata via `sysinfo` or read-only OS APIs; zero file writes, zero registry edits, zero personal file/credential/browser scraping, zero process mutation.
- [ ] **Polite Open-Web Explorer (`web_explorer.rs`):**
  - Uses public knowledge APIs only (RU/EN Wikipedia, RFC/arXiv/DDG).
  - Sets a descriptive `User-Agent` header (Wikimedia API compliance).
  - Enforces explicit HTTP connect & read timeouts (no hung threads).
  - Enforces polite pacing/rate-limiting between requests (no rapid hammering/crawling loops, no intrusive probing, no self-replication).

## 8. Automated Live E2E Verification (`scripts/swiss_watch_e2e.ps1`)
Run after build (Windows PowerShell 5.1):
```powershell
powershell -ExecutionPolicy Bypass -File scripts\swiss_watch_e2e.ps1
```
- [ ] Clean launch on `MUQA_PORT=17777` + isolated `MUQA_DB_PATH` -> `GET /api/health` (`ok == true`).
- [ ] Zero-Knowledge Genesis: `concept_count == 0`, `relation_count == 0`, `mode == "Dormant"`.
- [ ] `GET /` returns HTTP 200 HTML containing `KORTA-MUQA`, `<canvas`, and zero raw template/panic errors.
- [ ] `scan_pc` -> `concept_count >= 10`, `verified_facts >= 5`, `curiosity_queue.Count >= 3`.
- [ ] `start_web` (~14s) -> `>= 1` real open-web concept explored & facts/evidence increased -> `pause`.
- [ ] `dream` -> `dream_cycles >= 1` & `dream_reports.Count >= 1`.
- [ ] Russian `/api/ask` (`"что ты узнал о моём компьютере?"` with proof chain, `"в чём ты сомневаешься?"`, plus malformed/empty/long UTF-8 stress payloads) -> zero crashes, zero panics.
- [ ] Truth Mode `/api/verify_claim` (`"DNS используется для преобразования доменных имён в IP-адреса"`) -> valid `AnswerReport`.
- [ ] `reset` -> clean return to `0 concepts, 0 relations`.
- [ ] `nvidia-smi` -> `0 MiB` GPU VRAM; WorkingSet RAM reported.
- [ ] `POST /api/shutdown` -> exit code `0`, zero panics in stderr, temp DB (`-wal`/`-shm`) cleaned up.
