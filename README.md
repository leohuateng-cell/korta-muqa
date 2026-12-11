# KORTA-MUQA (`кортамукъа` — Free Mind)

![Rust](https://img.shields.io/badge/Rust-Pure_Rust-18181b?style=flat-square&logo=rust&logoColor=white)
![License: MIT](https://img.shields.io/badge/License-MIT-18181b?style=flat-square)
![GPU](https://img.shields.io/badge/GPU-0%25_VRAM-18181b?style=flat-square)
![Recall](https://img.shields.io/badge/Recall_p50-1.33ms-18181b?style=flat-square)
![MCP](https://img.shields.io/badge/Protocol-MCP_%2B_REST-18181b?style=flat-square)

**Zero-GPU, Single-Binary Rust Memory & Contradiction-Detection Engine for AI Agents (MCP + REST + Live Observatory).**

Give **Claude Code**, **Cursor**, **Antigravity**, **Windsurf**, or any custom agent persistent, scoped, truth-checked memory that catches hallucinations and conflicting project decisions in **milliseconds** — with **0% GPU**, **zero Docker**, **zero Python**, and **$0 LLM API cost per memory write**.

![KORTA-MUQA Overview — Live Contradiction Detection and Knowledge Domains](docs/preview-overview.png)

![KORTA-MUQA Connect — Live Contradiction Playground and 0.41 ms Recall](docs/preview-connect.png)

---

## Why KORTA-MUQA?

Most AI agent memory tools wrap a heavy Python stack, vector database containers, and extra LLM calls just to store a single sentence — and silently overwrite or blend contradictory facts.

**KORTA-MUQA** takes a fundamentally different, non-LLM cognitive systems approach in pure Rust:

| Capability | KORTA-MUQA (Pure Rust) | Typical Python / Docker / LLM Memory Stacks |
| --- | --- | --- |
| **Runtime footprint** | Single ~5–6 MB release binary, ~17–46 MB RAM | Multi-GB Docker images + Python + vector DB |
| **GPU requirement** | **0% GPU** (`0 MiB` VRAM) | Often requires GPU embeddings or remote APIs |
| **Cost per memory write** | **$0** (zero LLM calls to parse, index, or check) | Extra LLM extraction + embedding calls per turn |
| **Local recall speed** | **1.33 ms p50 / 1.70 ms p95** (engine), **2.94 ms p50** over HTTP | Tens to hundreds of ms (network + embedding hops) |
| **Contradiction detection** | **Built-in NARS Truth Calculus** (`ContestedConflict` alerts on negation or value replacement) | Silently stores both or relies on LLM prompt luck |
| **Associative memory** | **4096-bit Hyperdimensional Computing (`[u64; 64]`)** with CPU `POPCNT` Hamming similarity | Dense float embeddings requiring external models |
| **Memory consolidation** | **Offline Dream Cycle** (noise pruning, syllogistic deduction, cross-domain analogies) | Manual compaction or raw append-only logs |
| **Live visibility** | **Built-in Web Observatory** (`http://127.0.0.1:7777`) syncing live via SQLite WAL | Separate dashboards or raw DB inspection |

---

## Verified v1.0 Benchmarks

Measured directly on release builds during our v1.0 QA audit (50-query live recall benchmark + concurrent `muqa-mcp` & `muqa-server` stress test on Windows x86_64):

| Metric | Measured Result |
| --- | --- |
| **Engine recall latency (50-query benchmark)** | **1.33 ms p50** / **1.70 ms p95** |
| **HTTP `/api/v1/recall` latency (end-to-end)** | **2.94 ms p50** / **3.74 ms p95** |
| **MCP stdio associative recall (`muqa_recall`)** | **0.83 ms** |
| **Release binary sizes** | **5.20 MB** (`muqa-mcp`) / **6.26 MB** (`muqa-server`) |
| **Idle server memory footprint (20k+ concepts)** | **17.6 MB RAM** |
| **GPU VRAM usage (`nvidia-smi`)** | **0 MiB** (0% GPU) |
| **Graceful server shutdown** | **239 ms** (exit code 0) |
| **Concurrent `muqa-mcp` + `muqa-server` WAL load** | **0 SQLite lock errors** |

Reproduce on your own machine via `cargo test --release -j 4` or interactively inside the Observatory's **Connect** tab.

---

## Architecture

Both `muqa-mcp` (stdio MCP server for AI agents) and `muqa-server` (REST API + Web Observatory) share the exact same persistent **SQLite WAL** brain (`%LOCALAPPDATA%\Muqa\muqa_mind.db` on Windows or `$XDG_DATA_HOME/Muqa/muqa_mind.db` on Linux/macOS, overrideable via `MUQA_DB_PATH`). Memories written by Claude or Cursor via MCP appear **live** in the Observatory UI automatically.

```text
+------------------------------------------+        +------------------------------------------+
|  AI Agent (Claude Code / Cursor /        |        |  Human / Scripts / Browser               |
|  Antigravity / Windsurf)                 |        |  http://127.0.0.1:7777                   |
+--------------------+---------------------+        +--------------------+---------------------+
                     | stdio (JSON-RPC 2.0)                              | HTTP (REST v1 + UI)
                     v                                                   v
          +---------------------+                             +---------------------+
          |      muqa-mcp       |                             |     muqa-server     |
          |  7 MCP Tools        |                             |  REST API v1        |
          |  Zero stdout noise  |                             |  Overdrive x5 Pool  |
          +----------+----------+                             |  Live Observatory   |
                     |                                        +----------+----------+
                     |              Shared SQLite WAL Database           |
                     +------------------------>+<------------------------+
                                               |
                                               v
                   +-------------------------------------------------------+
                   |                 muqa-core (Pure Rust)                 |
                   |  • 4096-bit HDC Hypervectors (XOR / Bundle / POPCNT)  |
                   |  • Pei Wang NARS Truth Calculus (f, c) & Conflicts    |
                   |  • Scoped Causal Hypergraph + Evidence Ledger         |
                   |  • Offline Dream Cycle & Emergent Analogies           |
                   |  • Active Inference Curiosity + Plain Digest Engine   |
                   +-------------------------------------------------------+
                                               ^
                                               | (optional autonomous exploration & lab)
                   +-------------------------------------------------------+
                   |                muqa-sensors (Pure Rust)               |
                   |  • Read-only Host Telemetry & Live Empirical Lab      |
                   |  • Polite Open-Web Cross-Check (Wiki/Wikidata/arXiv)  |
                   +-------------------------------------------------------+
```

---

## 30-Second Quickstart

### 1. Build Release Binaries

```bash
cargo build --release -j 4
```

This produces two standalone binaries:
- `target/release/muqa-mcp` (`muqa-mcp.exe` on Windows) — MCP stdio server for AI coding agents
- `target/release/muqa-server` (`muqa-server.exe` on Windows) — REST API v1 + Live Observatory UI

### 2. Connect via MCP (Claude Code / Claude Desktop / Cursor / Antigravity / Windsurf)

Add `korta-muqa` to your MCP client config:

```json
{
  "mcpServers": {
    "korta-muqa": {
      "command": "/absolute/path/to/target/release/muqa-mcp",
      "args": [],
      "env": {}
    }
  }
}
```

*(On Windows, use `"C:\\path\\to\\target\\release\\muqa-mcp.exe"`. Optional env var: `"MUQA_DB_PATH"` to pin a custom SQLite path.)*

#### Available MCP Tools (7)

| Tool | Purpose |
| --- | --- |
| `muqa_remember` | Store a structured fact (`subject`/`predicate`/`object`) or free-form `text` with `scope` and automatic NARS contradiction detection |
| `muqa_recall` | Retrieve relevant memories, proof chains, 4096-bit HDC associations, and conflict alerts in `<5 ms` |
| `muqa_check_truth` | Verify any claim against persistent memory (and optionally independent open-web sources with `verify_web: true`) |
| `muqa_contradictions` | List all unresolved contradictions (`ContestedConflict`) detected across memory |
| `muqa_dream` | Run an offline Dream Cycle consolidation pass (noise pruning, NARS deduction/induction, HDC analogies) |
| `muqa_digest` | Return a structured human-readable summary of learned domains, conclusions, insights, and source trust |
| `muqa_forget` | Cleanly delete an outdated concept and its incident relations from memory |

### 3. Start the REST API & Live Observatory

```bash
./target/release/muqa-server
```

Open **`http://127.0.0.1:7777`** in your browser:
- **Обзор (Overview):** Unified search & truth verification bar, domain summaries, self-deduced conclusions, cross-domain analogies, empirical checks, and source trust ratings.
- **Граф (Graph):** Full-viewport interactive 2D Canvas knowledge graph (auto-freezes at 0% CPU when settled) with full-database search and slide-over node inspector.
- **Подключение (Connect):** Interactive memory & contradiction tester with millisecond latency readout, plus copy-ready MCP, REST (`curl`), and Python configuration snippets.

### 4. REST API v1 Examples

#### `curl`

```bash
# 1. Remember a project fact (returns contradiction_detected: false)
curl -X POST http://127.0.0.1:7777/api/v1/remember \
  -H "Content-Type: application/json" \
  -d '{"text": "SmartStock uses PostgreSQL", "scope": "my-project"}'

# 2. Assert a contradicting statement (returns contradiction_detected: true + warning!)
curl -X POST http://127.0.0.1:7777/api/v1/remember \
  -H "Content-Type: application/json" \
  -d '{"text": "SmartStock does not use PostgreSQL", "scope": "my-project"}'

# 3. Recall memory in <5 ms with proof steps and conflict alerts
curl -X POST http://127.0.0.1:7777/api/v1/recall \
  -H "Content-Type: application/json" \
  -d '{"query": "SmartStock", "scope": "my-project", "limit": 8}'

# 4. List all unresolved contradictions
curl http://127.0.0.1:7777/api/v1/contradictions

# 5. Get full human digest or trigger offline Dream Cycle
curl http://127.0.0.1:7777/api/digest
curl -X POST http://127.0.0.1:7777/api/action \
  -H "Content-Type: application/json" \
  -d '{"action": "dream"}'

# 6. Forget an outdated concept
curl -X DELETE http://127.0.0.1:7777/api/v1/forget \
  -H "Content-Type: application/json" \
  -d '{"concept": "SmartStock"}'
```

#### Python

```python
import requests

BASE = "http://127.0.0.1:7777"

# Store a scoped rule and check for contradictions
res = requests.post(f"{BASE}/api/v1/remember", json={
    "subject": "AuthService",
    "predicate": "Uses",
    "object": "Ed25519 JWT",
    "scope": "payments",
    "source": "adr-012",
}).json()
print("Contradiction detected:", res["contradiction_detected"])

# Recall in <5 ms
mem = requests.post(f"{BASE}/api/v1/recall", json={
    "query": "AuthService",
    "scope": "payments",
    "limit": 8,
}).json()
print(f"Recalled in {mem['latency_ms']:.2f} ms:", mem["direct_answer"]["answer"])
```

---

## Configuration Environment Variables

| Variable | Default | Description |
| --- | --- | --- |
| `MUQA_DB_PATH` | `%LOCALAPPDATA%\Muqa\muqa_mind.db` | Custom SQLite file path or `:memory:` for ephemeral testing |
| `MUQA_HOST` | `127.0.0.1` | Bind interface for `muqa-server` |
| `MUQA_PORT` | `7777` | HTTP port for `muqa-server` |
| `MUQA_WORKERS` | `5` (`1..=8`) | Max parallel workers in Overdrive exploration mode |
| `MUQA_WEB_INTERVAL_MS` | `2500` | Inter-hop pacing interval for Calm exploration mode |

---

## Development & Verification

```bash
# Run full workspace unit test suite (CPU-polite -j 4)
cargo test -j 4

# Strict zero-warning Clippy audit
cargo clippy -j 4 --workspace --all-targets -- -D warnings
```

---

## О проекте на русском

**KORTA-MUQA** (от ингушского *«кортамукъа»* — «свободный разум») — это быстрый локальный движок долговременной памяти и проверки фактов на чистом **Rust** без нейросетей, без Docker и без нагрузки на видеокарту (**0% GPU**, ~25–50 МБ ОЗУ).

- **Память для ИИ-агентов (MCP + REST):** подключите `muqa-mcp` к Claude Code, Cursor, Antigravity или Windsurf — агент сможет запоминать архитектуру и правила проектов, мгновенно (<5 мс) вспоминать их и **автоматически ловить противоречия**, если новая фраза спорит с уже известным фактом.
- **Живая панель (`http://127.0.0.1:7777`):**
  - **Обзор** — поиск по памяти и проверка утверждений, сводка по сферам знаний, собственные выводы, аналогии, живые опыты и рейтинг источников.
  - **Граф** — полноэкранная интерактивная 2D-карта связей с поиском по всей базе на диске и инспектором понятий.
  - **Подключение** — интерактивная проверка памяти и противоречий + готовые конфиги MCP, REST и Python.
- **Полная приватность и безопасность:** чтение характеристик ПК строго read-only, выход в сеть отключён при старте до вашей явной команды, а вся память хранится локально в одном файле SQLite.

---

## License

MIT License — see [LICENSE](LICENSE).
