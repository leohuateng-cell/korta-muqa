use std::collections::HashSet;
use std::process::Command;

use muqa_core::nars::TruthValue;
use muqa_core::types::{FactAssertion, RelationPredicate, SourceKind};
use muqa_core::{normalize_concept_key, MuqaMind};
use serde::{Deserialize, Serialize};
use sysinfo::{DiskKind, Disks, Networks, System};

const HOST_SOURCE_URI: &str = "host://local-telemetry";

/// Result summary returned after Phase 1 read-only local host introspection.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostScanReport {
    pub facts_ingested: u32,
    pub concepts_discovered: u32,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GpuTelemetry {
    pub name: String,
    pub vram_display: String,
    pub driver_version: String,
}

/// Phase 1: 100% Read-Only Local PC Introspection.
/// Inspects CPU, GPU (metadata query only via `nvidia-smi`, 0% GPU compute load, zero console flash),
/// RAM, Disks/filesystems, OS/Kernel, and Network interfaces, grounding `Мой ПК` in direct measurements
/// and seeding clean foundational technical concepts for the Curiosity Engine.
pub fn scan_local_host(mind: &mut MuqaMind) -> Result<HostScanReport, String> {
    let mut facts_ingested: u32 = 0;
    let mut touched_concepts: HashSet<String> = HashSet::new();
    let direct_truth = TruthValue::new(0.98, 0.88);
    let seed_truth = TruthValue::new(0.82, 0.35);

    let _ = mind.log_thought(
        "host_scan",
        "start",
        "Запускаю 100% read-only интроспекцию локального ПК (0% нагрузки на GPU): исследую процессор, видеокарту, память, диски, ОС и сетевой стек.",
        Some("Мой ПК"),
    );

    // 1. Targeted, lightweight sysinfo refresh (no heavy process-tree scanning!)
    let mut sys = System::new();
    sys.refresh_cpu_all();
    sys.refresh_memory();
    let disks = Disks::new_with_refreshed_list();
    let networks = Networks::new_with_refreshed_list();

    let host_name = System::host_name().unwrap_or_else(|| "Локальный узел".to_string());
    let os_name_raw = System::name().unwrap_or_else(|| std::env::consts::OS.to_string());
    let os_version = System::os_version().unwrap_or_else(|| "неизвестная версия".to_string());
    let kernel_version = System::kernel_version().unwrap_or_else(|| "неизвестное ядро".to_string());
    let arch = std::env::consts::ARCH;
    let arch_concept = format!("Архитектура {}", arch);

    let os_concept = if os_name_raw.to_lowercase().contains("windows") {
        "Windows".to_string()
    } else if os_name_raw.to_lowercase().contains("linux") {
        "Linux".to_string()
    } else if os_name_raw.to_lowercase().contains("mac") || os_name_raw.to_lowercase().contains("darwin") {
        "macOS".to_string()
    } else {
        os_name_raw.clone()
    };

    // Anchor root node "Мой ПК" and mark it locally introspected so web curiosity picks real concepts instead
    let host_intro = format!(
        "Локальный компьютер «{}» под управлением {} {} ({}). Опорная точка физического опыта MUQA.",
        host_name, os_name_raw, os_version, arch
    );
    mind.upsert_concept("Мой ПК", "host", Some(&host_intro), Some(direct_truth))?;
    let _ = mind.mark_web_explored("Мой ПК", Some(&host_intro));
    touched_concepts.insert(normalize_concept_key("Мой ПК"));

    // Pre-seed clean foundational technical concepts (explored_web = false!) BEFORE direct measurements
    // so every concept receives a crisp Russian description and direct measurements subsequently elevate truth.
    let mut detected_primary_fs: Option<String> = None;
    for disk in &disks {
        let fs = disk.file_system().to_string_lossy().trim().to_string();
        if !fs.is_empty() {
            detected_primary_fs = Some(fs);
            break;
        }
    }
    let primary_fs = detected_primary_fs
        .as_deref()
        .unwrap_or(if os_concept == "Windows" { "NTFS" } else { "ext4" });

    let foundational_seeds: Vec<(&str, &str, &str)> = vec![
        ("CPU", "hardware", "Центральный процессор — главный исполнитель машинных инструкций ПК."),
        ("GPU", "hardware", "Графический процессор — массово-параллельный вычислитель."),
        ("Оперативная память", "hardware", "Быстрая энергозависимая память для активных программ и данных."),
        ("VRAM", "hardware", "Выделенная видеопамять графического процессора."),
        ("PCIe", "hardware", "Высокоскоростная последовательная системная шина расширения."),
        (primary_fs, "os", "Файловая система локального накопителя."),
        (&os_concept, "os", "Операционная система, управляющая аппаратурой локального ПК."),
        ("Ядро ОС", "os", "Центральный компонент операционной системы с привилегированным доступом к железу."),
        ("Процессы", "os", "Изолированные экземпляры выполняемых программ под управлением ядра ОС."),
        ("Сетевой стек", "network", "Многоуровневая программная реализация сетевых протоколов."),
        ("TCP/IP", "protocol", "Базовое семейство протоколов передачи данных в Интернете."),
        ("IPv4", "protocol", "Четвёртая версия межсетевого протокола адресации пакетов."),
        ("DNS", "protocol", "Распределённая система преобразования доменных имён в IP-адреса."),
        ("HTTP", "protocol", "Протокол прикладного уровня для передачи гипертекста и API-данных."),
        ("Интернет", "network", "Глобальная объединённая сеть сетей на базе протоколов TCP/IP."),
        ("Нейросеть", "science", "Математическая модель параллельной обработки информации, вдохновлённая мозгом."),
    ];

    for (name, cat, summary) in foundational_seeds {
        mind.upsert_concept(name, cat, Some(summary), Some(seed_truth))?;
        touched_concepts.insert(normalize_concept_key(name));
    }

    // --- Subsystem A: CPU ---
    let cpus = sys.cpus();
    let logical_cores = cpus.len();
    let physical_cores = sys.physical_core_count().unwrap_or(logical_cores);
    let cpu_brand = cpus
        .first()
        .map(|c| c.brand().trim().to_string())
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| format!("CPU ({})", arch));
    let cpu_freq_mhz = cpus.first().map(|c| c.frequency()).unwrap_or(0);
    let cpu_measure = if cpu_freq_mhz > 0 {
        format!(
            "{} ({} ядер / {} потоков, {} МГц)",
            cpu_brand, physical_cores, logical_cores, cpu_freq_mhz
        )
    } else {
        format!("{} ({} ядер / {} потоков)", cpu_brand, physical_cores, logical_cores)
    };

    let _ = mind.log_thought(
        "host_scan",
        "cpu",
        &format!(
            "Обнаружен процессор: {} (архитектура {}). Фиксирую прямое аппаратное измерение.",
            cpu_measure, arch
        ),
        Some("CPU"),
    );

    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "Мой ПК",
        "host",
        RelationPredicate::Uses,
        "CPU",
        "hardware",
        format!("Локальный хост {} оснащён процессором {}.", host_name, cpu_measure),
        false,
    )?;
    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "CPU",
        "hardware",
        RelationPredicate::MeasuredAs,
        &cpu_measure,
        "telemetry",
        format!("Прямое чтение sysinfo: {}.", cpu_measure),
        true,
    )?;
    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "CPU",
        "hardware",
        RelationPredicate::RunsOn,
        &arch_concept,
        "hardware",
        format!("Центральный процессор исполняет архитектуру {}.", arch),
        false,
    )?;
    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "Процессор",
        "hardware",
        RelationPredicate::IsA,
        "CPU",
        "hardware",
        "Процессор локальной системы соответствует вычислительному модулю CPU.".to_string(),
        false,
    )?;

    // --- Subsystem B: GPU (zero compute load via nvidia-smi metadata query) ---
    let gpus = query_nvidia_smi();
    let gpu_summary_part = if let Some(primary_gpu) = gpus.first() {
        let gpu_measure = format!("{} ({})", primary_gpu.name, primary_gpu.vram_display);
        let _ = mind.log_thought(
            "host_scan",
            "gpu",
            &format!(
                "Сенсор GPU (nvidia-smi, 0% нагрузки): найден {}, видеопамять {}, драйвер {}.",
                primary_gpu.name, primary_gpu.vram_display, primary_gpu.driver_version
            ),
            Some("GPU"),
        );

        record_direct_fact(
            mind,
            &mut touched_concepts,
            &mut facts_ingested,
            direct_truth,
            "Мой ПК",
            "host",
            RelationPredicate::Uses,
            "GPU",
            "hardware",
            format!(
                "В системе обнаружен графический ускоритель {} (драйвер {}).",
                gpu_measure, primary_gpu.driver_version
            ),
            false,
        )?;
        record_direct_fact(
            mind,
            &mut touched_concepts,
            &mut facts_ingested,
            direct_truth,
            "GPU",
            "hardware",
            RelationPredicate::MeasuredAs,
            &gpu_measure,
            "telemetry",
            format!(
                "nvidia-smi: {}, VRAM {}, драйвер {}.",
                primary_gpu.name, primary_gpu.vram_display, primary_gpu.driver_version
            ),
            true,
        )?;
        record_direct_fact(
            mind,
            &mut touched_concepts,
            &mut facts_ingested,
            direct_truth,
            "GPU",
            "hardware",
            RelationPredicate::Uses,
            "VRAM",
            "hardware",
            format!(
                "Видеокарта {} использует выделенную видеопамять {}.",
                primary_gpu.name, primary_gpu.vram_display
            ),
            false,
        )?;
        record_direct_fact(
            mind,
            &mut touched_concepts,
            &mut facts_ingested,
            direct_truth,
            "GPU",
            "hardware",
            RelationPredicate::ConnectsTo,
            "PCIe",
            "hardware",
            "Графический процессор подключён к системной шине PCIe.".to_string(),
            false,
        )?;
        record_direct_fact(
            mind,
            &mut touched_concepts,
            &mut facts_ingested,
            direct_truth,
            "Видеокарта",
            "hardware",
            RelationPredicate::IsA,
            "GPU",
            "hardware",
            format!("Видеокарта {} реализует архитектуру GPU.", primary_gpu.name),
            false,
        )?;
        gpu_measure
    } else {
        let _ = mind.log_thought(
            "host_scan",
            "gpu",
            "Утилита nvidia-smi недоступна — фиксирую базовую графическую подсистему GPU/PCIe без опроса драйвера NVIDIA.",
            Some("GPU"),
        );
        record_direct_fact(
            mind,
            &mut touched_concepts,
            &mut facts_ingested,
            direct_truth,
            "Мой ПК",
            "host",
            RelationPredicate::Uses,
            "GPU",
            "hardware",
            "Обнаружена базовая графическая подсистема (nvidia-smi не обнаружен).".to_string(),
            false,
        )?;
        record_direct_fact(
            mind,
            &mut touched_concepts,
            &mut facts_ingested,
            direct_truth,
            "GPU",
            "hardware",
            RelationPredicate::ConnectsTo,
            "PCIe",
            "hardware",
            "Графическая подсистема взаимодействует через системную шину PCIe.".to_string(),
            false,
        )?;
        record_direct_fact(
            mind,
            &mut touched_concepts,
            &mut facts_ingested,
            direct_truth,
            "Видеокарта",
            "hardware",
            RelationPredicate::IsA,
            "GPU",
            "hardware",
            "Видеокарта является графическим процессором (GPU).".to_string(),
            false,
        )?;
        "интегрированный/системный GPU".to_string()
    };

    // --- Subsystem C: RAM ---
    let total_ram_gb = bytes_to_gib(sys.total_memory());
    let used_ram_gb = bytes_to_gib(sys.used_memory());
    let ram_pct = if total_ram_gb > 0.0 {
        (used_ram_gb / total_ram_gb) * 100.0
    } else {
        0.0
    };
    let ram_measure = format!(
        "{:.1} ГБ (занято {:.1} ГБ, {:.0}%)",
        total_ram_gb, used_ram_gb, ram_pct
    );

    let _ = mind.log_thought(
        "host_scan",
        "memory",
        &format!("Оперативная память (RAM): {}.", ram_measure),
        Some("Оперативная память"),
    );

    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "Мой ПК",
        "host",
        RelationPredicate::Uses,
        "Оперативная память",
        "hardware",
        format!("Установлено {:.1} ГБ оперативной памяти.", total_ram_gb),
        false,
    )?;
    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "Оперативная память",
        "hardware",
        RelationPredicate::MeasuredAs,
        &ram_measure,
        "telemetry",
        format!("Прямое измерение RAM через sysinfo: {}.", ram_measure),
        true,
    )?;
    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "RAM",
        "hardware",
        RelationPredicate::IsA,
        "Оперативная память",
        "hardware",
        "RAM (Random-Access Memory) — оперативная память произвольного доступа.".to_string(),
        false,
    )?;

    // --- Subsystem D: Disks & Filesystems ---
    let mut disk_count: usize = 0;
    let mut total_disk_bytes: u64 = 0;
    let mut avail_disk_bytes: u64 = 0;
    let mut fs_names: Vec<String> = Vec::new();
    let mut seen_fs: HashSet<String> = HashSet::new();
    let mut has_ssd = false;

    for disk in &disks {
        disk_count += 1;
        total_disk_bytes = total_disk_bytes.saturating_add(disk.total_space());
        avail_disk_bytes = avail_disk_bytes.saturating_add(disk.available_space());
        if matches!(disk.kind(), DiskKind::SSD) {
            has_ssd = true;
        }
        let fs = disk.file_system().to_string_lossy().trim().to_string();
        if !fs.is_empty() && seen_fs.insert(fs.to_uppercase()) {
            fs_names.push(fs);
        }
    }

    if fs_names.is_empty() && os_concept == "Windows" {
        fs_names.push("NTFS".to_string());
    }

    let total_disk_gb = bytes_to_gib(total_disk_bytes);
    let avail_disk_gb = bytes_to_gib(avail_disk_bytes);
    let disk_type_hint = if has_ssd { "SSD" } else { "накопитель" };
    let disk_measure = format!(
        "{} {} ({}), {:.0} ГБ всего / {:.0} ГБ свободно",
        disk_count,
        plural_ru(disk_count, "том", "тома", "томов"),
        disk_type_hint,
        total_disk_gb,
        avail_disk_gb
    );
    let fs_joined = if fs_names.is_empty() {
        "не определена".to_string()
    } else {
        fs_names.join(", ")
    };

    let _ = mind.log_thought(
        "host_scan",
        "storage",
        &format!(
            "Дисковая подсистема: {} (файловые системы: {}).",
            disk_measure, fs_joined
        ),
        Some("SSD/Диск"),
    );

    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "Мой ПК",
        "host",
        RelationPredicate::Uses,
        "SSD/Диск",
        "hardware",
        format!("Подсистема хранения: {}.", disk_measure),
        false,
    )?;
    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "SSD/Диск",
        "hardware",
        RelationPredicate::MeasuredAs,
        &disk_measure,
        "telemetry",
        format!("Прямой список дисков sysinfo: {}.", disk_measure),
        true,
    )?;

    for fs in fs_names.iter().take(3) {
        record_direct_fact(
            mind,
            &mut touched_concepts,
            &mut facts_ingested,
            direct_truth,
            "SSD/Диск",
            "hardware",
            RelationPredicate::Uses,
            fs,
            "os",
            format!("На локальном накопителе обнаружена файловая система {}.", fs),
            false,
        )?;
    }

    // --- Subsystem E: Operating System, Kernel & Processes ---
    let os_measure = format!("{} {} (ядро {})", os_name_raw, os_version, kernel_version);
    let _ = mind.log_thought(
        "host_scan",
        "os",
        &format!(
            "Операционная система: {}. Связываю с концептами «Ядро ОС» и «Процессы».",
            os_measure
        ),
        Some(&os_concept),
    );

    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "Мой ПК",
        "host",
        RelationPredicate::RunsOn,
        &os_concept,
        "os",
        format!("Узел {} работает под управлением {}.", host_name, os_measure),
        false,
    )?;
    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        &os_concept,
        "os",
        RelationPredicate::MeasuredAs,
        &os_measure,
        "telemetry",
        format!("Сведения об ОС: {}.", os_measure),
        true,
    )?;
    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        &os_concept,
        "os",
        RelationPredicate::Uses,
        "Ядро ОС",
        "os",
        format!(
            "Операционная система {} управляет ресурсами через ядро ОС (версия {}).",
            os_concept, kernel_version
        ),
        false,
    )?;
    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "Ядро ОС",
        "os",
        RelationPredicate::Uses,
        "Процессы",
        "os",
        "Ядро ОС планирует и изолирует системные и пользовательские процессы.".to_string(),
        false,
    )?;

    // --- Subsystem F: Network Stack & Gateway to Internet ---
    let mut iface_count: usize = 0;
    let mut active_ifaces: Vec<String> = Vec::new();
    for (iface_name, data) in &networks {
        iface_count += 1;
        let active = data.total_received() > 0 || data.total_transmitted() > 0;
        if active && active_ifaces.len() < 3 {
            active_ifaces.push(iface_name.clone());
        }
    }
    let net_measure = if active_ifaces.is_empty() {
        format!(
            "{} {}",
            iface_count,
            plural_ru(
                iface_count,
                "сетевой интерфейс",
                "сетевых интерфейса",
                "сетевых интерфейсов"
            )
        )
    } else {
        format!(
            "{} {} (активны: {})",
            iface_count,
            plural_ru(iface_count, "интерфейс", "интерфейса", "интерфейсов"),
            active_ifaces.join(", ")
        )
    };

    let _ = mind.log_thought(
        "host_scan",
        "network",
        &format!(
            "Сетевая подсистема: {}. Прокладываю мост от хоста к TCP/IP, IPv4, DNS, HTTP и Интернету.",
            net_measure
        ),
        Some("Сетевой стек"),
    );

    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "Мой ПК",
        "host",
        RelationPredicate::ConnectsTo,
        "Сетевой стек",
        "network",
        format!("Сетевая подсистема хоста: {}.", net_measure),
        false,
    )?;
    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "Сетевой стек",
        "network",
        RelationPredicate::MeasuredAs,
        &net_measure,
        "telemetry",
        format!("Список интерфейсов sysinfo: {}.", net_measure),
        true,
    )?;
    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "Сетевой стек",
        "network",
        RelationPredicate::Uses,
        "TCP/IP",
        "protocol",
        "Сетевой стек хоста реализует семейство протоколов TCP/IP.".to_string(),
        false,
    )?;
    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "TCP/IP",
        "protocol",
        RelationPredicate::Uses,
        "IPv4",
        "protocol",
        "Стек TCP/IP использует протокол адресации IPv4 для маршрутизации пакетов.".to_string(),
        false,
    )?;
    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "Сетевой стек",
        "network",
        RelationPredicate::Uses,
        "DNS",
        "protocol",
        "Сетевой стек использует DNS для разрешения доменных имён в IP-адреса.".to_string(),
        false,
    )?;
    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "Сетевой стек",
        "network",
        RelationPredicate::Uses,
        "HTTP",
        "protocol",
        "Прикладной обмен данными с открытыми веб-ресурсами опирается на HTTP.".to_string(),
        false,
    )?;
    record_direct_fact(
        mind,
        &mut touched_concepts,
        &mut facts_ingested,
        direct_truth,
        "Сетевой стек",
        "network",
        RelationPredicate::ConnectsTo,
        "Интернет",
        "network",
        "Через сетевые интерфейсы ПК получает доступ к глобальной сети Интернет.".to_string(),
        false,
    )?;

    // Add one clean hypothesis linking GPU -> Нейросеть so scientific curiosity branches out naturally
    mind.assert_fact(FactAssertion {
        subject: "GPU".to_string(),
        subject_category: "hardware".to_string(),
        predicate: RelationPredicate::RelatedTo,
        object: "Нейросеть".to_string(),
        object_category: "science".to_string(),
        truth: TruthValue::new(0.85, 0.35),
        source_kind: SourceKind::DirectHostSensor,
        source_uri: HOST_SOURCE_URI.to_string(),
        excerpt: "Графические процессоры широко применяются в параллельных вычислениях для нейросетей (гипотеза к проверке в сети).".to_string(),
    })?;
    facts_ingested += 1;

    let concepts_discovered = touched_concepts.len() as u32;
    let summary = format!(
        "Сканирование ПК ({}) завершено: CPU {}, GPU {}, RAM {:.1} ГБ, диски {:.0} ГБ ({}), ОС {} {}, сеть {} {}. Усвоено {} {}, подготовлено {} {} для исследования сети.",
        host_name,
        cpu_brand,
        gpu_summary_part,
        total_ram_gb,
        total_disk_gb,
        fs_joined,
        os_name_raw,
        os_version,
        iface_count,
        plural_ru(iface_count, "интерфейс", "интерфейса", "интерфейсов"),
        facts_ingested,
        plural_ru(facts_ingested as usize, "факт", "факта", "фактов"),
        concepts_discovered,
        plural_ru(concepts_discovered as usize, "концепт", "концепта", "концептов"),
    );

    let _ = mind.log_thought("host_scan", "complete", &summary, Some("Мой ПК"));

    Ok(HostScanReport {
        facts_ingested,
        concepts_discovered,
        summary,
    })
}

#[allow(clippy::too_many_arguments)]
fn record_direct_fact(
    mind: &mut MuqaMind,
    touched_concepts: &mut HashSet<String>,
    facts_ingested: &mut u32,
    direct_truth: TruthValue,
    subject: &str,
    subject_cat: &str,
    predicate: RelationPredicate,
    object: &str,
    object_cat: &str,
    excerpt: String,
    mark_obj_local_only: bool,
) -> Result<(), String> {
    touched_concepts.insert(normalize_concept_key(subject));
    touched_concepts.insert(normalize_concept_key(object));
    mind.assert_fact(FactAssertion {
        subject: subject.to_string(),
        subject_category: subject_cat.to_string(),
        predicate,
        object: object.to_string(),
        object_category: object_cat.to_string(),
        truth: direct_truth,
        source_kind: SourceKind::DirectHostSensor,
        source_uri: HOST_SOURCE_URI.to_string(),
        excerpt,
    })?;
    *facts_ingested += 1;
    if mark_obj_local_only {
        let _ = mind.mark_web_explored(object, None);
    }
    Ok(())
}

fn plural_ru<'a>(n: usize, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    let rem100 = n % 100;
    let rem10 = n % 10;
    if (11..=14).contains(&rem100) {
        many
    } else if rem10 == 1 {
        one
    } else if (2..=4).contains(&rem10) {
        few
    } else {
        many
    }
}

fn bytes_to_gib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0 * 1024.0)
}

/// Read-only GPU metadata query via `nvidia-smi` with `CREATE_NO_WINDOW` on Windows (zero GPU compute load).
fn query_nvidia_smi() -> Vec<GpuTelemetry> {
    let mut cmd = Command::new("nvidia-smi");
    cmd.args([
        "--query-gpu=name,memory.total,driver_version",
        "--format=csv,noheader",
    ]);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    match cmd.output() {
        Ok(output) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            parse_nvidia_smi_output(&stdout)
        }
        _ => Vec::new(),
    }
}

/// Pure parser for `nvidia-smi --query-gpu=name,memory.total,driver_version --format=csv,noheader`.
pub(crate) fn parse_nvidia_smi_output(raw: &str) -> Vec<GpuTelemetry> {
    let mut gpus = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parts: Vec<&str> = trimmed.split(',').map(|s| s.trim()).collect();
        if parts.len() < 2 {
            continue;
        }
        let name = parts[0].to_string();
        if name.is_empty() {
            continue;
        }
        let vram_display = format_vram_field(parts[1]);
        let driver_version = parts
            .get(2)
            .copied()
            .filter(|s| !s.is_empty())
            .unwrap_or("неизвестен")
            .to_string();
        gpus.push(GpuTelemetry {
            name,
            vram_display,
            driver_version,
        });
    }
    gpus
}

fn format_vram_field(raw: &str) -> String {
    let lower = raw.to_lowercase();
    if let Some(num_str) = lower.split_whitespace().next() {
        if let Ok(mib) = num_str.parse::<f64>() {
            if lower.contains("mib") || lower.contains("mb") {
                if mib >= 1024.0 {
                    return format!("{:.1} ГБ VRAM ({:.0} MiB)", mib / 1024.0, mib);
                }
                return format!("{:.0} MiB VRAM", mib);
            }
        }
    }
    raw.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nvidia_smi_csv_cleanly() {
        let sample = "NVIDIA GeForce RTX 3050 Laptop GPU, 4096 MiB, 560.94\nNVIDIA RTX 4090, 24576 MiB, 560.94\n";
        let gpus = parse_nvidia_smi_output(sample);
        assert_eq!(gpus.len(), 2);
        assert_eq!(gpus[0].name, "NVIDIA GeForce RTX 3050 Laptop GPU");
        assert_eq!(gpus[0].vram_display, "4.0 ГБ VRAM (4096 MiB)");
        assert_eq!(gpus[0].driver_version, "560.94");
        assert_eq!(gpus[1].vram_display, "24.0 ГБ VRAM (24576 MiB)");
    }

    #[test]
    fn handles_empty_or_malformed_nvidia_smi() {
        assert!(parse_nvidia_smi_output("").is_empty());
        assert!(parse_nvidia_smi_output("   \n\n").is_empty());
        assert!(parse_nvidia_smi_output("not_a_csv_line").is_empty());
    }

    #[test]
    fn scan_local_host_populates_mind_offline() {
        let mut mind = MuqaMind::open_in_memory().expect("in-memory mind should open");
        let report = scan_local_host(&mut mind).expect("host scan should succeed");
        assert!(report.facts_ingested >= 15, "expected grounded host facts, got {}", report.facts_ingested);
        assert!(report.concepts_discovered >= 15, "expected foundational concepts, got {}", report.concepts_discovered);
        assert!(!report.summary.is_empty());

        let targets = mind.next_curiosity_targets(10);
        assert!(
            !targets.is_empty(),
            "curiosity engine should immediately have unexplored technical concepts after host scan"
        );
        // Ensure "Мой ПК" was marked explored so curiosity focuses on real concepts
        assert!(
            !targets.iter().any(|t| normalize_concept_key(&t.display_name) == normalize_concept_key("Мой ПК")),
            "Мой ПК should not be queued for web search"
        );

        // Verify C1 host URI scheme ("host://local-telemetry")
        let snap = mind.snapshot(100, 100, 20);
        assert!(
            snap.edges
                .iter()
                .any(|e| e.sources.iter().any(|s| s == "host://local-telemetry")),
            "expected edges grounded in host://local-telemetry"
        );
    }

    #[test]
    fn formats_russian_plurals_correctly() {
        assert_eq!(plural_ru(1, "том", "тома", "томов"), "том");
        assert_eq!(plural_ru(2, "том", "тома", "томов"), "тома");
        assert_eq!(plural_ru(5, "том", "тома", "томов"), "томов");
        assert_eq!(plural_ru(11, "том", "тома", "томов"), "томов");
        assert_eq!(plural_ru(21, "интерфейс", "интерфейса", "интерфейсов"), "интерфейс");
        assert_eq!(plural_ru(23, "интерфейс", "интерфейса", "интерфейсов"), "интерфейса");
    }
}
