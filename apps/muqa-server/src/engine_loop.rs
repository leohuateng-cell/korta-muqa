use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use muqa_core::agent_memory::{RecallResult, RememberInput, RememberResult};
use muqa_core::nars::{TruthStatus, TruthValue};
use muqa_core::types::{
    AnswerReport, ConceptNode, DreamReport, KnowledgeDigest, MindSnapshot, MindStats, RelationEdge,
};
use muqa_core::MuqaMind;
use serde::{Deserialize, Serialize};

const DEFAULT_WORKERS: usize = 5;
const MAX_WORKERS: usize = 8;
const OVERDRIVE_INTER_HOP_MS: u64 = 120;
const TURBO_INTER_HOP_MS: u64 = 250;
const CALM_INTER_HOP_MS: u64 = 2_500;
const AUTO_DREAM_EVERY_N_HOPS: u32 = 20;
const ROLLING_RATE_WINDOW: Duration = Duration::from_secs(60);
const EXTERNAL_WAL_REFRESH_INTERVAL: Duration = Duration::from_secs(2);

const SNAPSHOT_MAX_NODES: usize = 320;
const SNAPSHOT_MAX_EDGES: usize = 720;
const SNAPSHOT_MAX_THOUGHTS: usize = 180;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EngineMode {
    Dormant,
    ScanningHost,
    ExploringWeb,
    Dreaming,
    Paused,
}

impl EngineMode {
    pub fn as_ru_label(self) -> &'static str {
        match self {
            EngineMode::Dormant => "Ожидание (чистый старт)",
            EngineMode::ScanningHost => "Сканирование ПК",
            EngineMode::ExploringWeb => "Изучение сети",
            EngineMode::Dreaming => "Цикл сна",
            EngineMode::Paused => "Пауза",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpeedMode {
    Overdrive,
    Turbo,
    Calm,
}

impl SpeedMode {
    pub fn as_str(self) -> &'static str {
        match self {
            SpeedMode::Overdrive => "overdrive",
            SpeedMode::Turbo => "turbo",
            SpeedMode::Calm => "calm",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_lowercase().as_str() {
            "overdrive" | "форсаж" | "max" | "ludicrous" => Ok(SpeedMode::Overdrive),
            "turbo" | "турбо" | "fast" => Ok(SpeedMode::Turbo),
            "calm" | "спокойный" | "slow" => Ok(SpeedMode::Calm),
            other => Err(format!(
                "Неизвестный режим скорости '{}'. Используйте 'overdrive', 'turbo' или 'calm'.",
                other
            )),
        }
    }

    pub fn active_worker_budget(self, max_workers: usize) -> usize {
        let cap = max_workers.max(1);
        match self {
            SpeedMode::Overdrive => cap,
            SpeedMode::Turbo => cap.min(3),
            SpeedMode::Calm => 1,
        }
    }

    pub fn inter_hop_delay(self, custom_calm_interval: Duration) -> Duration {
        match self {
            SpeedMode::Overdrive => Duration::from_millis(OVERDRIVE_INTER_HOP_MS),
            SpeedMode::Turbo => Duration::from_millis(TURBO_INTER_HOP_MS),
            SpeedMode::Calm => custom_calm_interval,
        }
    }

    pub fn display_ru(self) -> &'static str {
        match self {
            SpeedMode::Overdrive => "Форсаж",
            SpeedMode::Turbo => "Турбо",
            SpeedMode::Calm => "Спокойный",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StateResponse {
    pub mode: EngineMode,
    pub speed_mode: String,
    pub configured_workers: usize,
    pub active_workers: usize,
    pub hops_completed: u64,
    pub topics_per_min: f64,
    pub active_mission: Option<String>,
    pub uptime_secs: u64,
    pub busy_task: Option<String>,
    pub web_explored_since_dream: u32,
    pub auto_dream_threshold: u32,
    pub last_error: Option<String>,
    pub snapshot: MindSnapshot,
}

#[derive(Debug, Clone, Serialize)]
pub struct HealthResponse {
    pub ok: bool,
    pub name: &'static str,
    pub mode: EngineMode,
    pub speed_mode: String,
    pub active_workers: usize,
    pub concepts: u32,
    pub relations: u32,
    pub uptime_secs: u64,
    pub mcp_binary_path: String,
}

#[derive(Debug)]
struct ControlState {
    mode: EngineMode,
    speed_mode: SpeedMode,
    pending_host_scan: bool,
    dream_in_progress: bool,
    busy_task: Option<String>,
    last_error: Option<String>,
    /// Optional user focus / mission text steering Active Inference curiosity.
    active_mission: Option<String>,
    /// Pre-parsed lowercase mission keywords passed to `next_diverse_curiosity_targets_with_mission`.
    mission_keywords: Vec<String>,
    /// User-injected curiosity topics prioritized for the very next web exploration hop.
    user_priority_queue: VecDeque<String>,
    /// Canonical concept keys currently being fetched/ingested by any worker (strict dedup).
    in_flight_topics: HashSet<String>,
    /// Map of `worker_id -> display_name` currently performing network fetches.
    active_fetches: HashMap<usize, String>,
    /// Per-worker next allowed hop timestamp so parallel workers don't serialize each other.
    worker_next_hop_at: Vec<Instant>,
    /// Rolling 60-second completion timestamps for `topics_per_min`.
    recent_hop_timestamps: VecDeque<Instant>,
    /// Timestamp when the current web exploration session began (for smooth early rate calc).
    web_session_started_at: Option<Instant>,
    /// Last time the in-memory cached snapshot was refreshed from SQLite (for external WAL sync).
    last_snapshot_refresh: Instant,
}

impl ControlState {
    fn prune_and_compute_tpm(&mut self) -> f64 {
        let now = Instant::now();
        while let Some(&front) = self.recent_hop_timestamps.front() {
            if now.saturating_duration_since(front) > ROLLING_RATE_WINDOW {
                self.recent_hop_timestamps.pop_front();
            } else {
                break;
            }
        }
        let count = self.recent_hop_timestamps.len() as f64;
        if count <= 0.0 {
            return 0.0;
        }
        let window_secs = match self.web_session_started_at {
            Some(started) => now
                .saturating_duration_since(started)
                .as_secs_f64()
                .clamp(5.0, 60.0),
            None => 60.0,
        };
        let raw_rate = (count / window_secs) * 60.0;
        (raw_rate * 10.0).round() / 10.0
    }

    fn refresh_web_busy_label(&mut self) {
        if self.mode != EngineMode::ExploringWeb || self.dream_in_progress {
            return;
        }
        if self.active_fetches.is_empty() {
            if self
                .busy_task
                .as_deref()
                .map(|s| s.starts_with("Изучаю"))
                .unwrap_or(false)
            {
                self.busy_task = None;
            }
            return;
        }
        let mut pairs: Vec<(usize, &str)> = self
            .active_fetches
            .iter()
            .map(|(&wid, name)| (wid, name.as_str()))
            .collect();
        pairs.sort_by_key(|(wid, _)| *wid);
        let names: Vec<String> = pairs
            .into_iter()
            .map(|(_, n)| truncate_chars(n, 24))
            .collect();
        let count = names.len();
        self.busy_task = Some(format!(
            "Изучаю ({} {}): {}",
            count,
            ru_threads_word(count),
            names.join(" · ")
        ));
    }
}

pub struct MuqaRuntime {
    mind: Mutex<MuqaMind>,
    cached_snapshot: RwLock<MindSnapshot>,
    control: Mutex<ControlState>,
    wakeup: Condvar,
    shutdown: AtomicBool,
    reset_epoch: AtomicU64,
    hops_completed: AtomicU64,
    web_explored_since_dream: AtomicU32,
    configured_workers: usize,
    calm_interval: Duration,
    started_at: Instant,
    db_label: String,
}

impl MuqaRuntime {
    pub fn open_from_env() -> Result<Self, String> {
        let (mind, db_label) = match std::env::var("MUQA_DB_PATH") {
            Ok(raw) if !raw.trim().is_empty() => {
                let trimmed = raw.trim();
                if trimmed.eq_ignore_ascii_case(":memory:") {
                    (MuqaMind::open_in_memory()?, ":memory:".to_string())
                } else {
                    let path = Path::new(trimmed);
                    if let Some(parent) = path.parent() {
                        if !parent.as_os_str().is_empty() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                    }
                    (MuqaMind::open_at(path)?, trimmed.to_string())
                }
            }
            _ => {
                let default_label = dirs::data_local_dir()
                    .map(|p| p.join("Muqa").join("muqa_mind.db").display().to_string())
                    .unwrap_or_else(|| "%LOCALAPPDATA%\\Muqa\\muqa_mind.db".to_string());
                (MuqaMind::open_default()?, default_label)
            }
        };

        let configured_workers = std::env::var("MUQA_WORKERS")
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .map(|n| n.clamp(1, MAX_WORKERS))
            .unwrap_or(DEFAULT_WORKERS);

        let calm_interval_ms = std::env::var("MUQA_WEB_INTERVAL_MS")
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(|ms| ms.clamp(120, 60_000))
            .unwrap_or(CALM_INTER_HOP_MS);

        Ok(Self::from_mind_with_workers(
            mind,
            db_label,
            configured_workers,
            Duration::from_millis(calm_interval_ms),
        ))
    }

    pub fn from_mind_with_workers(
        mind: MuqaMind,
        db_label: String,
        workers: usize,
        calm_interval: Duration,
    ) -> Self {
        let configured_workers = workers.clamp(1, MAX_WORKERS);
        let initial_snapshot =
            mind.snapshot(SNAPSHOT_MAX_NODES, SNAPSHOT_MAX_EDGES, SNAPSHOT_MAX_THOUGHTS);
        let now = Instant::now();

        Self {
            mind: Mutex::new(mind),
            cached_snapshot: RwLock::new(initial_snapshot),
            control: Mutex::new(ControlState {
                mode: EngineMode::Dormant,
                speed_mode: SpeedMode::Overdrive,
                pending_host_scan: false,
                dream_in_progress: false,
                busy_task: None,
                last_error: None,
                active_mission: None,
                mission_keywords: Vec::new(),
                user_priority_queue: VecDeque::new(),
                in_flight_topics: HashSet::new(),
                active_fetches: HashMap::new(),
                worker_next_hop_at: vec![now; configured_workers],
                recent_hop_timestamps: VecDeque::new(),
                web_session_started_at: None,
                last_snapshot_refresh: now,
            }),
            wakeup: Condvar::new(),
            shutdown: AtomicBool::new(false),
            reset_epoch: AtomicU64::new(0),
            hops_completed: AtomicU64::new(0),
            web_explored_since_dream: AtomicU32::new(0),
            configured_workers,
            calm_interval,
            started_at: now,
            db_label,
        }
    }

    pub fn db_label(&self) -> &str {
        &self.db_label
    }

    pub fn configured_workers(&self) -> usize {
        self.configured_workers
    }

    pub fn uptime_secs(&self) -> u64 {
        self.started_at.elapsed().as_secs()
    }

    pub fn mode(&self) -> EngineMode {
        self.control
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .mode
    }

    pub fn speed_mode(&self) -> SpeedMode {
        self.control
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .speed_mode
    }

    pub fn is_shutting_down(&self) -> bool {
        self.shutdown.load(Ordering::SeqCst)
    }

    pub fn request_shutdown(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            ctrl.mode = EngineMode::Paused;
            ctrl.pending_host_scan = false;
            ctrl.busy_task = Some("Завершение работы...".to_string());
        }
        self.wakeup.notify_all();
    }

    /// Picks up external SQLite WAL writes (e.g. from `muqa-mcp.exe` connected to Claude/Cursor/Antigravity)
    /// when the server is idle/paused/dormant and >= 2s elapsed since the last snapshot refresh (~2 ms, non-blocking).
    pub fn maybe_refresh_external_wal_snapshot(&self) {
        if self.is_shutting_down() {
            return;
        }
        let mission_kw_opt = {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            let is_idle_mode = matches!(ctrl.mode, EngineMode::Dormant | EngineMode::Paused);
            if is_idle_mode
                && ctrl.last_snapshot_refresh.elapsed() >= EXTERNAL_WAL_REFRESH_INTERVAL
            {
                ctrl.last_snapshot_refresh = Instant::now();
                Some(ctrl.mission_keywords.clone())
            } else {
                None
            }
        };

        let Some(mission_kw) = mission_kw_opt else {
            return;
        };

        // Use try_lock so `/api/state` NEVER stalls if a mutation is briefly holding `self.mind`.
        if let Ok(mind) = self.mind.try_lock() {
            let snap = self.take_snapshot(&mind, &mission_kw);
            drop(mind);
            self.replace_snapshot(snap);
        }
    }

    /// Serves a full UI state response strictly from the in-memory snapshot cache (<1 ms; auto-syncs external WAL writes every 2s when idle).
    pub fn state_response(&self) -> StateResponse {
        self.maybe_refresh_external_wal_snapshot();
        let (mode, speed_mode, active_workers, topics_per_min, active_mission, busy_task, last_error) = {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            let tpm = ctrl.prune_and_compute_tpm();
            (
                ctrl.mode,
                ctrl.speed_mode,
                ctrl.active_fetches.len(),
                tpm,
                ctrl.active_mission.clone(),
                ctrl.busy_task.clone(),
                ctrl.last_error.clone(),
            )
        };
        let snapshot = self
            .cached_snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();

        StateResponse {
            mode,
            speed_mode: speed_mode.as_str().to_string(),
            configured_workers: self.configured_workers,
            active_workers,
            hops_completed: self.hops_completed.load(Ordering::Relaxed),
            topics_per_min,
            active_mission,
            uptime_secs: self.uptime_secs(),
            busy_task,
            web_explored_since_dream: self.web_explored_since_dream.load(Ordering::Relaxed),
            auto_dream_threshold: AUTO_DREAM_EVERY_N_HOPS,
            last_error,
            snapshot,
        }
    }

    /// Lightweight health telemetry served from cached snapshot (<1 ms).
    pub fn health_response(&self) -> HealthResponse {
        self.maybe_refresh_external_wal_snapshot();
        let (mode, speed_mode, active_workers) = {
            let ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            (ctrl.mode, ctrl.speed_mode, ctrl.active_fetches.len())
        };
        let stats: MindStats = self
            .cached_snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .stats
            .clone();

        HealthResponse {
            ok: !self.is_shutting_down(),
            name: "KORTA-MUQA",
            mode,
            speed_mode: speed_mode.as_str().to_string(),
            active_workers,
            concepts: stats.concept_count,
            relations: stats.relation_count,
            uptime_secs: self.uptime_secs(),
            mcp_binary_path: resolve_mcp_binary_path(),
        }
    }

    /// Builds the plain-Russian human Discovery Journal digest (~2 ms).
    pub fn build_digest(&self) -> KnowledgeDigest {
        let mission = self
            .control
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_mission
            .clone();
        let mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
        mind.build_digest(mission.as_deref())
    }

    /// Stores a structured truth-checked agent memory fact and refreshes the cached snapshot.
    pub fn remember_fact(&self, input: RememberInput) -> Result<RememberResult, String> {
        let mission_kw = self.current_mission_keywords();
        let (result, snap) = {
            let mut mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
            let res = mind.remember_fact(input)?;
            let snap = self.take_snapshot(&mind, &mission_kw);
            (res, snap)
        };
        self.replace_snapshot(snap);
        Ok(result)
    }

    /// Parses and stores free-form agent memory text (Russian/English, positive/negated) and refreshes the cached snapshot.
    pub fn remember_text(
        &self,
        text: &str,
        scope: Option<&str>,
        source: Option<&str>,
        confidence: Option<f64>,
    ) -> Result<Vec<RememberResult>, String> {
        let clean = text.trim();
        if clean.is_empty() {
            return Err("Поле 'text' не может быть пустым.".to_string());
        }
        let mission_kw = self.current_mission_keywords();
        let (results, snap) = {
            let mut mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
            let res = mind.remember_text(clean, scope, source, confidence)?;
            let snap = self.take_snapshot(&mind, &mission_kw);
            (res, snap)
        };
        self.replace_snapshot(snap);
        Ok(results)
    }

    /// Recalls memories in <5 ms via hybrid lexical + 4096-bit HDC retrieval with scope isolation.
    pub fn recall(
        &self,
        query: &str,
        scope: Option<&str>,
        limit: usize,
    ) -> Result<RecallResult, String> {
        let clean = query.trim();
        if clean.is_empty() {
            return Err("Поле 'query' не может быть пустым.".to_string());
        }
        let mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
        Ok(mind.recall(clean, scope, limit.clamp(1, 50)))
    }

    /// Deletes a concept and its incident relations from persistent memory and refreshes the cached snapshot.
    pub fn forget_concept(&self, concept: &str) -> Result<bool, String> {
        let clean = concept.trim();
        if clean.is_empty() {
            return Err("Поле 'concept' не может быть пустым.".to_string());
        }
        let mission_kw = self.current_mission_keywords();
        let (deleted, snap) = {
            let mut mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
            let del = mind.forget_concept(clean)?;
            let snap = self.take_snapshot(&mind, &mission_kw);
            (del, snap)
        };
        self.replace_snapshot(snap);
        Ok(deleted)
    }

    /// Lists unresolved NARS contradictions across persistent agent memory.
    pub fn list_contradictions(&self, limit: usize) -> Vec<RelationEdge> {
        let mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
        mind.list_contradictions(limit.clamp(1, 200))
    }

    /// Switches between `Overdrive` (5 workers, 120 ms), `Turbo` (3 workers, 250 ms),
    /// and `Calm` (1 worker, 2.5 s).
    pub fn set_speed(&self, raw: &str) -> Result<(SpeedMode, String), String> {
        let parsed = SpeedMode::parse(raw)?;
        let budget = parsed.active_worker_budget(self.configured_workers);
        {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            ctrl.speed_mode = parsed;
            if parsed != SpeedMode::Calm {
                let now = Instant::now();
                ctrl.worker_next_hop_at.fill(now);
            }
        }
        self.wakeup.notify_all();

        let msg = match parsed {
            SpeedMode::Overdrive => format!(
                "Включён режим «Форсаж ×{}» ({} параллельных {}, пауза {} мс).",
                budget,
                budget,
                ru_threads_word(budget),
                OVERDRIVE_INTER_HOP_MS
            ),
            SpeedMode::Turbo => format!(
                "Включён режим «Турбо ×{}» ({} параллельных {}, пауза {} мс).",
                budget,
                budget,
                ru_threads_word(budget),
                TURBO_INTER_HOP_MS
            ),
            SpeedMode::Calm => format!(
                "Включён режим «Спокойный» (1 поток, пауза {:.1} с).",
                self.calm_interval.as_secs_f64()
            ),
        };
        Ok((parsed, msg))
    }

    /// Sets or clears the Mission / Focus keywords steering autonomous exploration.
    pub fn set_mission(&self, raw: &str) -> Result<Option<String>, String> {
        let clean = raw.trim();
        if clean.chars().count() > 200 {
            return Err("Описание фокуса слишком длинное (максимум 200 символов).".to_string());
        }

        let (new_mission, keywords, thought_msg) = if clean.is_empty() {
            (
                None,
                Vec::new(),
                "Фокус снят — перехожу в «Свободный полёт (весь мир)».".to_string(),
            )
        } else {
            let kws = parse_mission_keywords(clean);
            (
                Some(clean.to_string()),
                kws,
                format!(
                    "Задан новый фокус (миссия): «{}». Отдаю приоритет темам этой сферы.",
                    clean
                ),
            )
        };

        {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            ctrl.active_mission = new_mission.clone();
            ctrl.mission_keywords = keywords.clone();
            if ctrl.mode == EngineMode::ExploringWeb {
                let now = Instant::now();
                ctrl.worker_next_hop_at.fill(now);
            }
        }

        let snap = {
            let mut mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
            let _ = mind.log_thought("curiosity", "mission", &thought_msg, new_mission.as_deref());
            self.take_snapshot(&mind, &keywords)
        };
        self.replace_snapshot(snap);
        self.wakeup.notify_all();

        Ok(new_mission)
    }

    /// Runs the Live Empirical Verification Lab OUTSIDE `self.mind.lock()` (zero blocking),
    /// then ingests verified experimental measurements into `MuqaMind` (~2 ms).
    pub fn run_empirical_lab(&self) -> Result<u32, String> {
        if self.is_shutting_down() {
            return Err("Движок завершает работу".to_string());
        }

        let start_epoch = self.reset_epoch.load(Ordering::SeqCst);
        let busy_label = "Живые опыты: проверяю процессор, сеть и математику...".to_string();

        let prev_busy = {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            let prev = ctrl.busy_task.clone();
            ctrl.busy_task = Some(busy_label.clone());
            ctrl.last_error = None;
            prev
        };

        // Phase 1 (ZERO locks held): run real empirical probes (CPUID/SIMD, live DNS/TCP, math/HDC).
        let results = muqa_sensors::run_full_empirical_lab();

        // Phase 2 (~2 ms lock): ingest experimental facts if mind wasn't reset mid-flight.
        let mission_kw = self.current_mission_keywords();
        let (ingested_res, snap_opt) = {
            let mut mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
            if self.is_shutting_down() || self.reset_epoch.load(Ordering::SeqCst) != start_epoch {
                (Ok(0), None)
            } else {
                let count = muqa_sensors::ingest_lab_results(&mut mind, results)?;
                let snap = self.take_snapshot(&mind, &mission_kw);
                (Ok(count), Some(snap))
            }
        };

        if let Some(snap) = snap_opt {
            if self.reset_epoch.load(Ordering::SeqCst) == start_epoch {
                self.replace_snapshot(snap);
            }
        }

        {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            if ctrl.busy_task.as_deref() == Some(busy_label.as_str()) {
                ctrl.busy_task = prev_busy;
                ctrl.refresh_web_busy_label();
            }
        }

        ingested_res
    }

    /// Searches across the entire SQLite concept database in <5 ms (even with 10,000+ nodes).
    pub fn search_concepts(&self, query: &str, limit: usize) -> Vec<ConceptNode> {
        let clean = query.trim();
        if clean.is_empty() {
            return Vec::new();
        }
        let mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
        mind.search_concepts(clean, limit.clamp(1, 100))
    }

    /// Schedules read-only host PC introspection (+ empirical lab) on background worker 0.
    pub fn trigger_scan_pc(&self) -> Result<String, String> {
        if self.is_shutting_down() {
            return Err("Движок завершает работу".to_string());
        }

        {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            if ctrl.mode == EngineMode::ScanningHost || ctrl.pending_host_scan {
                return Ok("Сканирование ПК уже выполняется.".to_string());
            }
            ctrl.pending_host_scan = true;
            ctrl.mode = EngineMode::ScanningHost;
            ctrl.busy_task = Some("Read-only интроспекция локального ПК...".to_string());
            ctrl.last_error = None;
        }
        self.wakeup.notify_all();

        Ok("Запущено безопасное изучение ПК и живые опыты.".to_string())
    }

    /// Transitions the cognitive engine into parallel open-web exploration mode (`Overdrive` by default).
    pub fn start_web_exploration(&self) -> Result<String, String> {
        if self.is_shutting_down() {
            return Err("Движок завершает работу".to_string());
        }

        let speed_mode = {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            if ctrl.mode == EngineMode::ScanningHost || ctrl.pending_host_scan {
                return Err(
                    "Дождитесь завершения сканирования ПК перед выходом в сеть.".to_string(),
                );
            }
            let now = Instant::now();
            ctrl.mode = EngineMode::ExploringWeb;
            ctrl.last_error = None;
            if ctrl.web_session_started_at.is_none() {
                ctrl.web_session_started_at = Some(now);
            }
            ctrl.worker_next_hop_at.fill(now);
            ctrl.speed_mode
        };
        self.wakeup.notify_all();

        let workers = speed_mode.active_worker_budget(self.configured_workers);
        Ok(format!(
            "Выход в сеть активирован ({} {}, режим «{}»).",
            workers,
            ru_threads_word(workers),
            speed_mode.display_ru()
        ))
    }

    /// Pauses autonomous exploration immediately.
    pub fn pause(&self) -> String {
        {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            ctrl.pending_host_scan = false;
            ctrl.mode = EngineMode::Paused;
            if ctrl.active_fetches.is_empty() {
                ctrl.busy_task = None;
            }
        }
        self.wakeup.notify_all();

        "Автономный цикл поставлен на паузу.".to_string()
    }

    /// Executes a Dream Cycle consolidation immediately and refreshes the cached snapshot.
    pub fn trigger_dream(&self) -> Result<DreamReport, String> {
        if self.is_shutting_down() {
            return Err("Движок завершает работу".to_string());
        }

        let start_epoch = self.reset_epoch.load(Ordering::SeqCst);
        let (prev_mode, mission_kw) = {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            if ctrl.dream_in_progress {
                return Err("Цикл сна уже выполняется.".to_string());
            }
            let prev = ctrl.mode;
            ctrl.dream_in_progress = true;
            ctrl.mode = EngineMode::Dreaming;
            ctrl.busy_task = Some("Цикл сна: наведение порядка, аналогии и выводы...".to_string());
            ctrl.last_error = None;
            (prev, ctrl.mission_keywords.clone())
        };

        let (report_res, snap) = {
            let mut mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
            let report = mind.run_dream_cycle();
            let snap = self.take_snapshot(&mind, &mission_kw);
            (report, snap)
        };

        if self.reset_epoch.load(Ordering::SeqCst) == start_epoch {
            self.replace_snapshot(snap);
        }

        if report_res.is_ok() {
            self.web_explored_since_dream.store(0, Ordering::Relaxed);
        }

        {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            ctrl.dream_in_progress = false;
            ctrl.busy_task = None;
            if let Err(ref err) = report_res {
                ctrl.last_error = Some(err.clone());
            }
            if self.reset_epoch.load(Ordering::SeqCst) == start_epoch
                && ctrl.mode == EngineMode::Dreaming
            {
                ctrl.mode = match prev_mode {
                    EngineMode::ExploringWeb => EngineMode::ExploringWeb,
                    EngineMode::Dormant => EngineMode::Dormant,
                    _ => EngineMode::Paused,
                };
            }
        }
        self.wakeup.notify_all();

        report_res
    }

    /// Pauses workers, wipes all persistent knowledge back to 0 concepts & 0 relations, and refreshes cache.
    pub fn reset_to_zero(&self) -> Result<(), String> {
        self.reset_epoch.fetch_add(1, Ordering::SeqCst);
        self.web_explored_since_dream.store(0, Ordering::Relaxed);
        self.hops_completed.store(0, Ordering::Relaxed);

        {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            ctrl.pending_host_scan = false;
            ctrl.dream_in_progress = false;
            ctrl.mode = EngineMode::Dormant;
            ctrl.busy_task = Some("Сброс памяти в чистый лист (0)...".to_string());
            ctrl.last_error = None;
            ctrl.active_mission = None;
            ctrl.mission_keywords.clear();
            ctrl.user_priority_queue.clear();
            ctrl.recent_hop_timestamps.clear();
            ctrl.web_session_started_at = None;
        }
        self.wakeup.notify_all();

        let (res, snap) = {
            let mut mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
            let r = mind.reset_to_zero();
            let s = self.take_snapshot(&mind, &[]);
            (r, s)
        };

        self.replace_snapshot(snap);

        {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            ctrl.busy_task = None;
            ctrl.mode = EngineMode::Dormant;
            if let Err(ref err) = res {
                ctrl.last_error = Some(err.clone());
            }
        }
        self.wakeup.notify_all();

        res
    }

    /// Injects a user-suggested topic into the mind with high epistemic uncertainty so Active Inference prioritizes it next.
    pub fn inject_curiosity(&self, topic: &str) -> Result<String, String> {
        let clean = topic.trim();
        if clean.is_empty() {
            return Err("Тема не может быть пустой.".to_string());
        }
        if clean.chars().count() > 140 {
            return Err("Слишком длинное название темы (максимум 140 символов).".to_string());
        }

        let mission_kw = self.current_mission_keywords();
        let (res, snap) = {
            let mut mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
            // Frequency 0.50 with very low confidence 0.08 maximizes epistemic uncertainty for Active Inference.
            let upsert = mind.upsert_concept(
                clean,
                "user_curiosity",
                Some("Тема предложена пользователем для первоочередного исследования."),
                Some(TruthValue::new(0.50, 0.08)),
            );

            let res = match upsert {
                Ok(_id) => {
                    let msg = format!(
                        "Пользователь предложил тему «{}». Поставлена в приоритет очереди любопытства.",
                        clean
                    );
                    let _ = mind.log_thought("curiosity", "user_topic", &msg, Some(clean));
                    Ok(format!(
                        "Тема «{}» добавлена в очередь любопытства.",
                        clean
                    ))
                }
                Err(e) => Err(e),
            };
            let s = self.take_snapshot(&mind, &mission_kw);
            (res, s)
        };

        self.replace_snapshot(snap);

        if res.is_ok() {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            if !ctrl
                .user_priority_queue
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(clean))
            {
                ctrl.user_priority_queue.push_back(clean.to_string());
            }
            if ctrl.mode == EngineMode::ExploringWeb {
                let now = Instant::now();
                ctrl.worker_next_hop_at.fill(now);
            }
        }
        self.wakeup.notify_all();

        res
    }

    /// Answers a user question strictly from KORTA-MUQA's HDC + NARS + Causal Hypergraph memory.
    pub fn ask(&self, question: &str) -> Result<AnswerReport, String> {
        let clean = question.trim();
        if clean.is_empty() {
            return Err("Вопрос не может быть пустым.".to_string());
        }

        let mission_kw = self.current_mission_keywords();
        let (report, snap) = {
            let mut mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
            let report = mind.answer_question(clean);
            let thought = format!(
                "Ответ на вопрос «{}» (статус: {}, уверенность: {:.0}%).",
                truncate_chars(clean, 72),
                report.status.display_ru(),
                report.confidence * 100.0
            );
            let _ = mind.log_thought("reasoner", "answer", &thought, None);
            let s = self.take_snapshot(&mind, &mission_kw);
            (report, s)
        };

        self.replace_snapshot(snap);
        Ok(report)
    }

    /// Verifies a user claim against both local knowledge and independent open-web sources
    /// using lock-free two-phase network I/O so `MuqaMind` is never locked across HTTPS calls.
    pub fn verify_claim(&self, claim: &str) -> Result<AnswerReport, String> {
        let clean = claim.trim();
        if clean.is_empty() {
            return Err("Утверждение для проверки не может быть пустым.".to_string());
        }

        let start_epoch = self.reset_epoch.load(Ordering::SeqCst);
        let busy_label = format!(
            "Проверка истины в сети: «{}»",
            truncate_chars(clean, 54)
        );

        let prev_busy = {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            let prev = ctrl.busy_task.clone();
            ctrl.busy_task = Some(busy_label.clone());
            ctrl.last_error = None;
            prev
        };

        // Phase 1 (~1 ms lock): select up to 2 candidate topics missing or unexplored on the web.
        let candidate_topics = muqa_sensors::extract_claim_candidate_topics(clean);
        let topics_to_fetch: Vec<String> = {
            let mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
            let snap = mind.snapshot(2_000, 0, 0);
            let explored_keys: HashSet<String> = snap
                .nodes
                .into_iter()
                .filter(|n| n.explored_web)
                .map(|n| n.canonical)
                .collect();
            candidate_topics
                .into_iter()
                .filter(|t| {
                    let key = muqa_core::normalize_concept_key(t);
                    !key.is_empty() && !explored_keys.contains(&key)
                })
                .take(2)
                .collect()
        };

        // Phase 2 (ZERO locks held): perform blocking open-web HTTPS fetches freely.
        let bundle = muqa_sensors::fetch_claim_web_bundle(clean, &topics_to_fetch);

        // Phase 3 (~2 ms lock): ingest only if the mind was not reset mid-flight.
        let mission_kw = self.current_mission_keywords();
        let (res, snap_opt) = {
            let mut mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
            if self.reset_epoch.load(Ordering::SeqCst) != start_epoch {
                let reset_report = AnswerReport {
                    question: clean.to_string(),
                    answer: "Во время проверки утверждения память KORTA-MUQA была сброшена в 0. Повторите проверку после сканирования или добавления знаний.".to_string(),
                    confidence: 0.0,
                    status: TruthStatus::Hypothesis,
                    proof_chain: Vec::new(),
                    hdc_associations: Vec::new(),
                    unresolved_conflicts: Vec::new(),
                };
                (Ok(reset_report), None)
            } else {
                let r = muqa_sensors::ingest_claim_web_bundle(&mut mind, bundle);
                let s = self.take_snapshot(&mind, &mission_kw);
                (r, Some(s))
            }
        };

        if let Some(snap) = snap_opt {
            if self.reset_epoch.load(Ordering::SeqCst) == start_epoch {
                self.replace_snapshot(snap);
            }
        }

        {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            if ctrl.busy_task.as_deref() == Some(busy_label.as_str()) {
                ctrl.busy_task = prev_busy;
                ctrl.refresh_web_busy_label();
            }
            if let Err(ref err) = res {
                ctrl.last_error = Some(err.clone());
            }
        }

        res
    }

    /// Spawns the parallel autonomous cognitive worker pool (`configured_workers` threads).
    pub fn spawn_workers(runtime: Arc<Self>) -> Vec<JoinHandle<()>> {
        let count = runtime.configured_workers;
        let mut handles = Vec::with_capacity(count);
        for worker_id in 0..count {
            let rt = Arc::clone(&runtime);
            let handle = thread::Builder::new()
                .name(format!("muqa-worker-{}", worker_id))
                .spawn(move || rt.worker_loop(worker_id))
                .expect("failed to spawn muqa worker thread");
            handles.push(handle);
        }
        handles
    }

    fn current_mission_keywords(&self) -> Vec<String> {
        self.control
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .mission_keywords
            .clone()
    }

    fn take_snapshot(&self, mind: &MuqaMind, mission_keywords: &[String]) -> MindSnapshot {
        mind.snapshot_with_mission(
            SNAPSHOT_MAX_NODES,
            SNAPSHOT_MAX_EDGES,
            SNAPSHOT_MAX_THOUGHTS,
            mission_keywords,
        )
    }

    fn replace_snapshot(&self, snapshot: MindSnapshot) {
        {
            let mut guard = self
                .cached_snapshot
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = snapshot;
        }
        let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
        ctrl.last_snapshot_refresh = Instant::now();
    }

    fn worker_loop(&self, worker_id: usize) {
        loop {
            if self.is_shutting_down() {
                break;
            }

            let action = {
                let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());

                if self.is_shutting_down() {
                    break;
                }

                // Only worker 0 runs local host PC introspection.
                if worker_id == 0 && ctrl.pending_host_scan {
                    ctrl.pending_host_scan = false;
                    ctrl.mode = EngineMode::ScanningHost;
                    ctrl.busy_task = Some("Read-only интроспекция локального ПК...".to_string());
                    WorkerStep::RunHostScan
                } else if ctrl.mode == EngineMode::ExploringWeb && !ctrl.dream_in_progress {
                    let budget = ctrl.speed_mode.active_worker_budget(self.configured_workers);
                    if worker_id >= budget {
                        // Standby in Turbo/Calm mode: 0% CPU until woken by mode/speed change or shutdown.
                        let _ = self
                            .wakeup
                            .wait_timeout(ctrl, Duration::from_millis(500));
                        continue;
                    }
                    let now = Instant::now();
                    let next_at = ctrl
                        .worker_next_hop_at
                        .get(worker_id)
                        .copied()
                        .unwrap_or(now);
                    if now >= next_at {
                        WorkerStep::RunWebHop
                    } else {
                        let wait_for = next_at.saturating_duration_since(now);
                        let _ = self.wakeup.wait_timeout(ctrl, wait_for);
                        continue;
                    }
                } else {
                    // Idle in Dormant / Paused / Dreaming — sleep with 0% CPU until woken.
                    let _ = self
                        .wakeup
                        .wait_timeout(ctrl, Duration::from_millis(500));
                    continue;
                }
            };

            match action {
                WorkerStep::RunHostScan => self.execute_host_scan(),
                WorkerStep::RunWebHop => self.execute_web_hop(worker_id),
            }
        }
    }

    fn execute_host_scan(&self) {
        let start_epoch = self.reset_epoch.load(Ordering::SeqCst);

        let mission_kw = self.current_mission_keywords();
        let (scan_res, snap) = {
            let mut mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
            let r = muqa_sensors::scan_local_host(&mut mind);
            if let Err(ref err) = r {
                let _ = mind.log_thought(
                    "host_scan",
                    "error",
                    &format!("Ошибка сканирования ПК: {}", err),
                    None,
                );
            }
            let s = self.take_snapshot(&mind, &mission_kw);
            (r, s)
        };

        if self.reset_epoch.load(Ordering::SeqCst) == start_epoch {
            self.replace_snapshot(snap);
        }

        // Automatically run the Live Empirical Verification Lab right after host scan
        // (OUTSIDE `self.mind.lock()` so API stays <1 ms responsive).
        if scan_res.is_ok()
            && !self.is_shutting_down()
            && self.reset_epoch.load(Ordering::SeqCst) == start_epoch
        {
            {
                let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
                ctrl.busy_task =
                    Some("Живые опыты: проверяю CPUID/SIMD, DNS/TCP и математику...".to_string());
            }
            let lab_results = muqa_sensors::run_full_empirical_lab();
            if !self.is_shutting_down() && self.reset_epoch.load(Ordering::SeqCst) == start_epoch {
                let lab_mission_kw = self.current_mission_keywords();
                let lab_snap = {
                    let mut mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
                    let _ = muqa_sensors::ingest_lab_results(&mut mind, lab_results);
                    self.take_snapshot(&mind, &lab_mission_kw)
                };
                if self.reset_epoch.load(Ordering::SeqCst) == start_epoch {
                    self.replace_snapshot(lab_snap);
                }
            }
        }

        let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
        ctrl.busy_task = None;
        if let Err(err) = scan_res {
            ctrl.last_error = Some(err);
        } else {
            ctrl.last_error = None;
        }
        // Return cleanly to Paused (ready with curiosity queue + empirical checks, waiting for explicit "Выход в сеть").
        if self.reset_epoch.load(Ordering::SeqCst) == start_epoch
            && ctrl.mode == EngineMode::ScanningHost
        {
            ctrl.mode = EngineMode::Paused;
        }
    }

    fn claim_next_web_target(&self, worker_id: usize, start_epoch: u64) -> ClaimOutcome {
        // 1. Check user-injected priority queue first, or snapshot currently in-flight keys & mission keywords.
        let (excluded_snapshot, mission_keywords): (HashSet<String>, Vec<String>) = {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            if ctrl.mode != EngineMode::ExploringWeb
                || ctrl.dream_in_progress
                || self.reset_epoch.load(Ordering::SeqCst) != start_epoch
                || self.is_shutting_down()
            {
                return ClaimOutcome::Abort;
            }

            // Look for an eligible user-injected topic not already in-flight.
            let mut chosen_user: Option<(String, String)> = None;
            let mut deferred = VecDeque::new();
            while let Some(topic) = ctrl.user_priority_queue.pop_front() {
                let canonical = muqa_core::normalize_concept_key(&topic);
                if canonical.is_empty() {
                    continue;
                }
                if !ctrl.in_flight_topics.contains(&canonical) && chosen_user.is_none() {
                    chosen_user = Some((topic, canonical));
                } else {
                    deferred.push_back(topic);
                }
            }
            ctrl.user_priority_queue = deferred;

            if let Some((display_name, canonical)) = chosen_user {
                ctrl.in_flight_topics.insert(canonical.clone());
                ctrl.active_fetches.insert(worker_id, display_name.clone());
                ctrl.refresh_web_busy_label();
                return ClaimOutcome::Claimed {
                    canonical,
                    display_name,
                    category: "user_curiosity".to_string(),
                };
            }

            (
                ctrl.in_flight_topics.clone(),
                ctrl.mission_keywords.clone(),
            )
        };

        // 2. Ask MuqaMind (~1 ms lock) for diverse curiosity targets steered by mission keywords.
        // Request up to 6 candidates so 5 Overdrive workers never collide during the microsecond gap.
        let candidates = {
            let mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
            mind.next_diverse_curiosity_targets_with_mission(6, &excluded_snapshot, &mission_keywords)
        };

        // 3. Atomically reserve the first candidate not yet claimed by a sibling worker.
        let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
        if ctrl.mode != EngineMode::ExploringWeb
            || ctrl.dream_in_progress
            || self.reset_epoch.load(Ordering::SeqCst) != start_epoch
            || self.is_shutting_down()
        {
            return ClaimOutcome::Abort;
        }

        for target in candidates {
            if !ctrl.in_flight_topics.contains(&target.canonical) {
                ctrl.in_flight_topics.insert(target.canonical.clone());
                ctrl.active_fetches
                    .insert(worker_id, target.display_name.clone());
                ctrl.refresh_web_busy_label();
                return ClaimOutcome::Claimed {
                    canonical: target.canonical,
                    display_name: target.display_name,
                    category: target.category,
                };
            }
        }

        // If sibling workers still have active fetches in flight, wait briefly instead of pausing the whole engine.
        if !ctrl.in_flight_topics.is_empty() {
            if let Some(slot) = ctrl.worker_next_hop_at.get_mut(worker_id) {
                *slot = Instant::now() + Duration::from_millis(300);
            }
            return ClaimOutcome::WaitPeers;
        }

        ClaimOutcome::QueueExhausted
    }

    fn execute_web_hop(&self, worker_id: usize) {
        let start_epoch = self.reset_epoch.load(Ordering::SeqCst);

        let (canonical, target_name, target_category) =
            match self.claim_next_web_target(worker_id, start_epoch) {
                ClaimOutcome::Claimed {
                    canonical,
                    display_name,
                    category,
                } => (canonical, display_name, category),
                ClaimOutcome::Abort | ClaimOutcome::WaitPeers => return,
                ClaimOutcome::QueueExhausted => {
                    let mission_kw = self.current_mission_keywords();
                    let snap = {
                        let mut mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
                        let _ = mind.log_thought(
                            "web_explore",
                            "idle",
                            "Очередь любопытства пуста — все известные концепты уже исследованы. Запустите «Изучить ПК» или подкиньте новую тему.",
                            None,
                        );
                        self.take_snapshot(&mind, &mission_kw)
                    };
                    if self.reset_epoch.load(Ordering::SeqCst) == start_epoch {
                        self.replace_snapshot(snap);
                    }
                    let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
                    if ctrl.active_fetches.is_empty() {
                        ctrl.busy_task = None;
                    }
                    if self.reset_epoch.load(Ordering::SeqCst) == start_epoch
                        && ctrl.mode == EngineMode::ExploringWeb
                        && ctrl.in_flight_topics.is_empty()
                    {
                        ctrl.mode = EngineMode::Paused;
                    }
                    return;
                }
            };

        // RAII guard ensures `in_flight_topics` and `active_fetches` are ALWAYS released even on early return or panic.
        let _in_flight_guard = InFlightGuard {
            runtime: self,
            worker_id,
            canonical: canonical.clone(),
        };

        // Phase 2 (ZERO locks held): fetch open-web sources in true parallel across up to 5 Overdrive workers!
        let bundle = muqa_sensors::fetch_topic_web_bundle(&target_name, &target_category);

        if self.is_shutting_down() || self.reset_epoch.load(Ordering::SeqCst) != start_epoch {
            return;
        }

        // Phase 3 (~2 ms lock): ingest fetched bundle into MuqaMind and refresh cached snapshot.
        let mission_kw = self.current_mission_keywords();
        let ingest_outcome = {
            let mut mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
            if self.is_shutting_down() || self.reset_epoch.load(Ordering::SeqCst) != start_epoch {
                None
            } else {
                let r = muqa_sensors::ingest_topic_web_bundle(&mut mind, bundle);
                if let Err(ref err) = r {
                    let _ = mind.log_thought(
                        "web_explore",
                        "warning",
                        &format!(
                            "Сетевой запрос по теме «{}» не удался: {}",
                            target_name, err
                        ),
                        Some(&target_name),
                    );
                }
                let s = self.take_snapshot(&mind, &mission_kw);
                Some((r, s))
            }
        };

        let Some((explore_res, snap)) = ingest_outcome else {
            return;
        };

        if self.is_shutting_down() || self.reset_epoch.load(Ordering::SeqCst) != start_epoch {
            return;
        }

        self.replace_snapshot(snap);

        // Release in-flight slot before scheduling next hop / auto-dream so telemetry updates immediately.
        drop(_in_flight_guard);

        let mut claim_auto_dream = false;
        {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            let delay = ctrl.speed_mode.inter_hop_delay(self.calm_interval);

            match explore_res {
                Ok(_report) => {
                    self.hops_completed.fetch_add(1, Ordering::Relaxed);
                    ctrl.recent_hop_timestamps.push_back(Instant::now());
                    let _ = ctrl.prune_and_compute_tpm();
                    ctrl.last_error = None;

                    if let Some(slot) = ctrl.worker_next_hop_at.get_mut(worker_id) {
                        *slot = Instant::now() + delay;
                    }

                    let hops = self.web_explored_since_dream.fetch_add(1, Ordering::Relaxed) + 1;
                    if hops >= AUTO_DREAM_EVERY_N_HOPS
                        && !ctrl.dream_in_progress
                        && ctrl.mode == EngineMode::ExploringWeb
                        && !self.is_shutting_down()
                        && self.reset_epoch.load(Ordering::SeqCst) == start_epoch
                    {
                        ctrl.dream_in_progress = true;
                        ctrl.mode = EngineMode::Dreaming;
                        ctrl.busy_task = Some(format!(
                            "Автоматический цикл сна (после {} тем)...",
                            AUTO_DREAM_EVERY_N_HOPS
                        ));
                        claim_auto_dream = true;
                    }
                }
                Err(err) => {
                    ctrl.last_error = Some(err);
                    // Polite extra cooldown on transient network error so we never hammer APIs.
                    if let Some(slot) = ctrl.worker_next_hop_at.get_mut(worker_id) {
                        *slot = Instant::now() + delay + Duration::from_secs(2);
                    }
                }
            }
        }

        if claim_auto_dream {
            self.execute_auto_dream(start_epoch);
        }
    }

    fn execute_auto_dream(&self, start_epoch: u64) {
        let mission_kw = self.current_mission_keywords();
        let (dream_res, snap) = {
            let mut mind = self.mind.lock().unwrap_or_else(|e| e.into_inner());
            let r = mind.run_dream_cycle();
            let s = self.take_snapshot(&mind, &mission_kw);
            (r, s)
        };

        if self.reset_epoch.load(Ordering::SeqCst) == start_epoch {
            self.replace_snapshot(snap);
            self.web_explored_since_dream.store(0, Ordering::Relaxed);
        }

        {
            let mut ctrl = self.control.lock().unwrap_or_else(|e| e.into_inner());
            ctrl.dream_in_progress = false;
            ctrl.busy_task = None;
            if let Err(err) = dream_res {
                ctrl.last_error = Some(err);
            }
            if self.reset_epoch.load(Ordering::SeqCst) == start_epoch
                && ctrl.mode == EngineMode::Dreaming
            {
                ctrl.mode = EngineMode::ExploringWeb;
                let delay = ctrl.speed_mode.inter_hop_delay(self.calm_interval);
                let next = Instant::now() + delay;
                ctrl.worker_next_hop_at.fill(next);
                ctrl.refresh_web_busy_label();
            }
        }
        self.wakeup.notify_all();
    }
}

struct InFlightGuard<'a> {
    runtime: &'a MuqaRuntime,
    worker_id: usize,
    canonical: String,
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        let mut ctrl = self
            .runtime
            .control
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        ctrl.in_flight_topics.remove(&self.canonical);
        ctrl.active_fetches.remove(&self.worker_id);
        ctrl.refresh_web_busy_label();
    }
}

enum WorkerStep {
    RunHostScan,
    RunWebHop,
}

enum ClaimOutcome {
    Claimed {
        canonical: String,
        display_name: String,
        category: String,
    },
    WaitPeers,
    QueueExhausted,
    Abort,
}

fn resolve_mcp_binary_path() -> String {
    let mcp_name = if cfg!(windows) {
        "muqa-mcp.exe"
    } else {
        "muqa-mcp"
    };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let direct = dir.join(mcp_name);
            if direct.exists() {
                return direct.display().to_string();
            }
            if dir.file_name().and_then(|n| n.to_str()) == Some("deps") {
                if let Some(parent) = dir.parent() {
                    return parent.join(mcp_name).display().to_string();
                }
            }
            return direct.display().to_string();
        }
    }
    "/absolute/path/to/korta-muqa/target/release/muqa-mcp".to_string()
}

fn parse_mission_keywords(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for token in raw.split(|c: char| {
        c.is_whitespace() || matches!(c, ',' | ';' | '/' | '|' | ':' | '(' | ')' | '«' | '»' | '"')
    }) {
        let trimmed = token.trim_matches(|c: char| matches!(c, '.' | '!' | '?' | '-' | '—'));
        let lower = trimmed.to_lowercase();
        if lower.chars().count() < 2 {
            continue;
        }
        if seen.insert(lower.clone()) {
            out.push(lower);
            if out.len() >= 24 {
                break;
            }
        }
    }
    out
}

fn ru_threads_word(n: usize) -> &'static str {
    let rem100 = n % 100;
    let rem10 = n % 10;
    if (11..=14).contains(&rem100) {
        "потоков"
    } else if rem10 == 1 {
        "поток"
    } else if (2..=4).contains(&rem10) {
        "потока"
    } else {
        "потоков"
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in s.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_in_memory_runtime() -> Arc<MuqaRuntime> {
        let mind = MuqaMind::open_in_memory().expect("open_in_memory should succeed");
        Arc::new(MuqaRuntime::from_mind_with_workers(
            mind,
            ":memory:".to_string(),
            5,
            Duration::from_millis(500),
        ))
    }

    #[test]
    fn genesis_starts_dormant_in_overdrive_mode_at_zero_knowledge() {
        let rt = make_in_memory_runtime();
        assert_eq!(rt.mode(), EngineMode::Dormant);
        assert_eq!(rt.speed_mode(), SpeedMode::Overdrive);
        assert_eq!(rt.configured_workers(), 5);
        assert!(!rt.is_shutting_down());

        let health = rt.health_response();
        assert!(health.ok);
        assert_eq!(health.name, "KORTA-MUQA");
        assert_eq!(health.mode, EngineMode::Dormant);
        assert_eq!(health.speed_mode, "overdrive");
        assert_eq!(health.active_workers, 0);
        assert_eq!(health.concepts, 0);
        assert_eq!(health.relations, 0);
        assert!(
            health.mcp_binary_path.contains("muqa-mcp"),
            "health should expose sibling muqa-mcp binary path, got: {}",
            health.mcp_binary_path
        );

        let state = rt.state_response();
        assert_eq!(state.mode, EngineMode::Dormant);
        assert_eq!(state.speed_mode, "overdrive");
        assert_eq!(state.configured_workers, 5);
        assert_eq!(state.active_workers, 0);
        assert_eq!(state.hops_completed, 0);
        assert_eq!(state.topics_per_min, 0.0);
        assert_eq!(state.active_mission, None);
        assert_eq!(state.auto_dream_threshold, AUTO_DREAM_EVERY_N_HOPS);
        assert_eq!(state.snapshot.stats.concept_count, 0);
        assert_eq!(state.snapshot.stats.relation_count, 0);
    }

    #[test]
    fn speed_mode_toggles_cleanly_between_overdrive_turbo_and_calm() {
        let rt = make_in_memory_runtime();
        assert_eq!(rt.speed_mode(), SpeedMode::Overdrive);
        assert_eq!(SpeedMode::Overdrive.active_worker_budget(5), 5);
        assert_eq!(SpeedMode::Turbo.active_worker_budget(5), 3);
        assert_eq!(SpeedMode::Calm.active_worker_budget(5), 1);

        let (m1, msg1) = rt.set_speed("turbo").expect("turbo should succeed");
        assert_eq!(m1, SpeedMode::Turbo);
        assert!(msg1.contains("Турбо"));
        assert_eq!(rt.state_response().speed_mode, "turbo");

        let (m2, msg2) = rt.set_speed("calm").expect("calm should succeed");
        assert_eq!(m2, SpeedMode::Calm);
        assert!(msg2.contains("Спокойный"));
        assert_eq!(rt.state_response().speed_mode, "calm");

        let (m3, msg3) = rt.set_speed("overdrive").expect("overdrive should succeed");
        assert_eq!(m3, SpeedMode::Overdrive);
        assert!(msg3.contains("Форсаж"));
        assert_eq!(rt.state_response().speed_mode, "overdrive");

        assert!(rt.set_speed("warp_99").is_err());
    }

    #[test]
    fn mission_steering_sets_clears_and_populates_digest() {
        let rt = make_in_memory_runtime();

        let m = rt
            .set_mission("физика, нейросети, безопасность")
            .expect("set_mission should succeed");
        assert_eq!(m.as_deref(), Some("физика, нейросети, безопасность"));
        assert_eq!(
            rt.state_response().active_mission.as_deref(),
            Some("физика, нейросети, безопасность")
        );

        let digest = rt.build_digest();
        assert!(!digest.headline.is_empty());

        let cleared = rt.set_mission("   ").expect("clear mission should succeed");
        assert_eq!(cleared, None);
        assert_eq!(rt.state_response().active_mission, None);
    }

    #[test]
    fn set_mission_immediately_boosts_curiosity_queue_in_state_snapshot() {
        let rt = make_in_memory_runtime();
        rt.inject_curiosity("Компилятор Rust").expect("inject Rust");
        rt.inject_curiosity("Нейросети").expect("inject Нейросети");
        rt.inject_curiosity("Протокол TCP").expect("inject TCP");

        rt.set_mission("нейросети")
            .expect("set_mission should succeed");

        let state = rt.state_response();
        let queue = &state.snapshot.curiosity_queue;
        assert!(!queue.is_empty(), "curiosity queue should not be empty");
        assert_eq!(
            queue[0].display_name, "Нейросети",
            "mission-matching concept should jump to top of curiosity_queue: {:?}",
            queue
        );
        assert!(
            queue[0].reason.contains("Фокус миссии"),
            "top curiosity target should carry 'Фокус миссии' reason, got: {}",
            queue[0].reason
        );

        // Clearing mission removes the mission boost from the cached snapshot immediately.
        rt.set_mission("").expect("clear mission should succeed");
        let cleared_state = rt.state_response();
        assert!(
            cleared_state
                .snapshot
                .curiosity_queue
                .iter()
                .all(|t| !t.reason.contains("Фокус миссии")),
            "clearing mission should clear mission focus reasons immediately"
        );
    }

    #[test]
    fn ask_on_empty_mind_returns_report_and_logs_russian_status() {
        let rt = make_in_memory_runtime();

        assert!(rt.ask("   ").is_err());

        let report = rt
            .ask("Что ты знаешь о процессоре?")
            .expect("ask on empty mind should succeed");
        assert!(!report.answer.trim().is_empty());
        assert!((0.0..=1.0).contains(&report.confidence));

        // Verify the logged thought uses localized Russian TruthStatus (not English Debug {:?}).
        let state = rt.state_response();
        let reasoner_thought = state
            .snapshot
            .recent_thoughts
            .iter()
            .find(|t| t.phase == "reasoner")
            .expect("reasoner thought should be logged");
        assert!(reasoner_thought
            .message
            .contains(report.status.display_ru()));
        assert!(
            !reasoner_thought.message.contains("Hypothesis")
                && !reasoner_thought.message.contains("VerifiedFact")
                && !reasoner_thought.message.contains("StrongBelief"),
            "thought must not contain raw English enum variants: {}",
            reasoner_thought.message
        );
    }

    #[test]
    fn inject_curiosity_and_full_db_search_work_cleanly() {
        let rt = make_in_memory_runtime();

        assert!(rt.inject_curiosity("").is_err());
        assert!(rt.inject_curiosity("   ").is_err());
        assert!(rt.inject_curiosity(&"a".repeat(141)).is_err());

        let msg = rt
            .inject_curiosity("QUIC")
            .expect("valid topic should succeed");
        assert!(msg.contains("QUIC"));
        rt.inject_curiosity("Квантовая запутанность")
            .expect("cyrillic topic should succeed");

        let state = rt.state_response();
        assert_eq!(state.snapshot.stats.concept_count, 2);

        let hits = rt.search_concepts("quic", 10);
        assert!(hits.iter().any(|n| n.display_name == "QUIC"));

        let ru_hits = rt.search_concepts("квантов", 10);
        assert!(ru_hits
            .iter()
            .any(|n| n.display_name.contains("Квантовая")));

        assert!(rt.search_concepts("   ", 10).is_empty());
    }

    #[test]
    fn dream_cycle_runs_and_preserves_mode() {
        let rt = make_in_memory_runtime();
        rt.inject_curiosity("TCP/IP")
            .expect("inject_curiosity should succeed");

        let report = rt.trigger_dream().expect("dream cycle should succeed");
        assert!(!report.summary.is_empty());
        assert_eq!(rt.mode(), EngineMode::Dormant);

        let state = rt.state_response();
        assert_eq!(state.snapshot.stats.dream_cycles, 1);
        assert_eq!(state.snapshot.dream_reports.len(), 1);
    }

    #[test]
    fn reset_to_zero_wipes_memory_mission_and_returns_dormant() {
        let rt = make_in_memory_runtime();
        rt.inject_curiosity("Rust").expect("inject Rust");
        rt.inject_curiosity("NARS").expect("inject NARS");
        let _ = rt.set_mission("криптография");
        let _ = rt.pause();
        assert_eq!(rt.mode(), EngineMode::Paused);
        assert_eq!(rt.health_response().concepts, 2);

        rt.reset_to_zero().expect("reset_to_zero should succeed");
        assert_eq!(rt.mode(), EngineMode::Dormant);

        let health = rt.health_response();
        assert_eq!(health.concepts, 0);
        assert_eq!(health.relations, 0);
        assert!(
            health.mcp_binary_path.contains("muqa-mcp"),
            "health should expose sibling muqa-mcp binary path, got: {}",
            health.mcp_binary_path
        );

        let state = rt.state_response();
        assert!(state.snapshot.nodes.is_empty());
        assert!(state.snapshot.edges.is_empty());
        assert_eq!(state.active_mission, None);
        assert_eq!(state.hops_completed, 0);
        assert_eq!(state.topics_per_min, 0.0);
    }

    #[test]
    fn multi_worker_overdrive_pool_shuts_down_cleanly() {
        let rt = make_in_memory_runtime();
        let handles = MuqaRuntime::spawn_workers(Arc::clone(&rt));
        assert_eq!(handles.len(), 5);

        let _ = rt.pause();
        assert_eq!(rt.mode(), EngineMode::Paused);

        let start = Instant::now();
        rt.request_shutdown();
        assert!(rt.is_shutting_down());
        assert!(!rt.health_response().ok);

        for handle in handles {
            handle
                .join()
                .expect("worker thread should exit without panic");
        }
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "all 5 workers should wake immediately via condvar"
        );
    }

    #[test]
    fn agent_memory_v1_remember_detects_contradiction_recall_and_forget() {
        let rt = make_in_memory_runtime();

        // 1. Store positive fact via remember_text
        let r1 = rt
            .remember_text(
                "SmartStock использует PostgreSQL",
                Some("my-project"),
                Some("playground"),
                Some(0.85),
            )
            .expect("remember_text positive should succeed");
        assert!(!r1.is_empty());
        assert!(!r1.iter().any(|r| r.contradiction_detected));

        // 2. Store contradicting negated statement -> contradiction_detected == true!
        let r2 = rt
            .remember_text(
                "SmartStock не использует PostgreSQL",
                Some("my-project"),
                Some("playground-neg"),
                Some(0.85),
            )
            .expect("remember_text negated should succeed");
        assert!(!r2.is_empty());
        assert!(
            r2.iter().any(|r| r.contradiction_detected),
            "negated assertion must trigger contradiction detection: {:?}",
            r2
        );

        // 3. Contradictions list surfaces it
        let conflicts = rt.list_contradictions(20);
        assert!(!conflicts.is_empty());

        // 4. Recall returns hits with fast latency_ms
        let recalled = rt
            .recall("SmartStock", Some("my-project"), 8)
            .expect("recall should succeed");
        assert!(!recalled.hits.is_empty());
        assert!(recalled.latency_ms >= 0.0);

        // 5. Forget cleans up cleanly
        let deleted = rt
            .forget_concept("SmartStock")
            .expect("forget_concept should succeed");
        assert!(deleted);
        assert!(rt.remember_text("   ", None, None, None).is_err());
        assert!(rt.recall("   ", None, 8).is_err());
        assert!(rt.forget_concept("   ").is_err());
    }
}
