use std::collections::HashSet;

use muqa_core::normalize_concept_key;
use muqa_core::types::RelationPredicate;

/// Structured semantic fact extracted purely algorithmically (no LLM) from encyclopedic or technical text.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtractedFact {
    pub subject: String,
    pub subject_category: String,
    pub predicate: RelationPredicate,
    pub object: String,
    pub object_category: String,
    pub frequency: f64,
    pub excerpt: String,
}

/// Complete extraction bundle from a source passage.
#[derive(Debug, Clone, Default)]
pub struct ExtractionResult {
    pub facts: Vec<ExtractedFact>,
    pub linked_concepts: Vec<(String, String)>,
}

/// Canonical technical acronyms and terms that remain meaningful even at 2-3 characters.
const SHORT_TECH_WHITELIST: &[&str] = &[
    "cpu", "gpu", "ram", "rom", "ssd", "hdd", "dns", "tcp", "udp", "bgp", "tls", "ssl", "ssh",
    "ftp", "arp", "nat", "vpn", "osi", "api", "sql", "xml", "usb", "lan", "wan", "mac", "alu",
    "mmu", "fpu", "dma", "irq", "abi", "sdk", "ide", "llm", "hdc", "rfc", "aes", "rsa", "sha",
    "crc", "jwt", "ip", "os", "ai", "ml", "io", "ос", "цп", "цпу", "озу", "пзу", "ии", "пк",
    "бд", "сеть", "ядро",
];

const STOP_WORDS: &[&str] = &[
    // Russian stop-words, verbs, and encyclopedic filler
    "и", "в", "во", "не", "что", "он", "на", "я", "с", "со", "как", "а", "то", "все", "она",
    "так", "его", "но", "да", "ты", "к", "у", "же", "вы", "за", "бы", "по", "только", "её",
    "ее", "мне", "было", "вот", "от", "меня", "ещё", "еще", "нет", "о", "из", "ему", "теперь",
    "когда", "даже", "ну", "вдруг", "ли", "если", "уже", "или", "ни", "быть", "был", "него",
    "до", "вас", "нибудь", "опять", "уж", "вам", "ведь", "там", "потом", "себя", "ничего",
    "ей", "может", "они", "тут", "где", "есть", "надо", "ней", "для", "мы", "тебя", "их",
    "чем", "была", "сам", "чтоб", "без", "будто", "чего", "раз", "тоже", "себе", "под",
    "будет", "ж", "тогда", "кто", "этот", "того", "потому", "этого", "какой", "совсем", "ним",
    "здесь", "этом", "один", "почти", "мой", "тем", "чтобы", "нее", "сейчас", "были", "куда",
    "зачем", "всех", "никогда", "можно", "при", "наконец", "два", "об", "другой", "хоть",
    "после", "над", "больше", "тот", "через", "эти", "нас", "про", "всего", "них", "какая",
    "много", "разве", "три", "эту", "моя", "впрочем", "хорошо", "свою", "этой", "перед",
    "иногда", "лучше", "чуть", "том", "нельзя", "такой", "им", "более", "всегда", "конечно",
    "всю", "между", "это", "этим", "этих", "также", "однако", "который", "которая",
    "которое", "которые", "которого", "которой", "которых", "могут", "среди", "около",
    "кроме", "против", "включая", "обычно", "часто", "редко", "очень", "менее", "год", "года",
    "году", "годов", "лет", "век", "века", "веке", "время", "времени", "часть", "части",
    "вид", "вида", "тип", "типа", "пример", "например", "случай", "случае", "образом",
    "основе", "рамках", "качестве", "результате", "помощью", "целью", "список", "статья",
    "категория", "википедия", "значение", "значения", "термин", "название", "слово", "язык",
    "англ", "лат", "греч", "рус", "др", "тд", "те", "январь", "февраль", "март", "апрель",
    "май", "июнь", "июль", "август", "сентябрь", "октябрь", "ноябрь", "декабрь", "января",
    "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября",
    "ноября", "декабря", "первый", "второй", "третий", "новый", "новая", "новое", "различные",
    "разных", "многие", "некоторые", "каждый", "любой", "данный", "данная", "данное",
    "данные", "система", "системы", "метод", "способ", "процесс", "объект", "людей",
    // Russian common verbs & predicate words (never queue as research topics!)
    "используется", "используются", "использовать", "использует", "используют",
    "использования", "использование", "применяется", "применяются", "применяет",
    "применения", "предназначен", "предназначена", "предназначено", "предназначены",
    "служит", "служат", "работает", "работают", "состоит", "состоят", "является", "являются",
    "преобразования", "преобразование", "преобразует", "преобразуют", "выполняет",
    "выполняют", "обеспечивает", "обеспечивают", "связан", "связана", "связано", "связаны",
    "позволяет", "позволяют", "создаёт", "создает", "создают", "хранит", "хранят",
    "передаёт", "передает", "передают", "вызывает", "содержит", "включает", "описывает",
    "называется", "представляет", "относится", "определяет", "обрабатывает", "поддерживает",
    // English stop-words, verbs, and encyclopedic filler
    "the", "be", "to", "of", "and", "a", "in", "that", "have", "i", "it", "for", "not", "on",
    "with", "he", "as", "you", "do", "at", "this", "but", "his", "by", "from", "they", "we",
    "say", "her", "she", "or", "an", "will", "my", "one", "all", "would", "there", "their",
    "what", "so", "up", "out", "if", "about", "who", "get", "which", "go", "me", "when",
    "make", "makes", "made", "can", "like", "time", "no", "just", "him", "know", "take",
    "into", "year", "your", "good", "some", "could", "them", "see", "other", "than", "then",
    "now", "look", "only", "come", "its", "over", "think", "also", "back", "after", "use",
    "uses", "used", "using", "two", "how", "our", "work", "works", "first", "well", "way",
    "even", "new", "want", "because", "any", "these", "give", "day", "most", "us", "is",
    "are", "was", "were", "been", "being", "has", "had", "does", "did", "may", "might",
    "must", "shall", "should", "such", "many", "much", "more", "very", "often", "usually",
    "commonly", "generally", "typically", "including", "between", "through", "during",
    "before", "under", "above", "below", "same", "different", "various", "several", "each",
    "every", "both", "few", "own", "part", "type", "kind", "form", "case", "example", "list",
    "overview", "history", "article", "category", "wikipedia", "term", "name", "word",
    "january", "february", "march", "april", "june", "july", "august", "september",
    "october", "november", "december", "century", "modern", "early", "late", "known",
    "called", "based", "related", "system", "method", "set", "consists", "designed",
    "provides", "allows", "enables", "connects", "runs", "people", "contains", "includes",
    "refers", "defined", "represents", "performs", "handles", "supports", "transfers",
    "translates", "converts",
];

const PRONOUN_SUBJECTS: &[&str] = &[
    "он",
    "она",
    "оно",
    "они",
    "это",
    "этот",
    "эта",
    "данный протокол",
    "данная технология",
    "данная система",
    "данное устройство",
    "протокол",
    "технология",
    "устройство",
    "стандарт",
    "it",
    "they",
    "this",
    "these",
    "the protocol",
    "the system",
    "the technology",
    "the standard",
    "the architecture",
];

/// Dangling trailing words that prove an extracted phrase was cut mid-clause.
const DANGLING_END_WORDS: &[&str] = &[
    "to",
    "of",
    "in",
    "for",
    "with",
    "by",
    "on",
    "at",
    "from",
    "as",
    "or",
    "and",
    "the",
    "a",
    "an",
    "that",
    "which",
    "who",
    "where",
    "when",
    "is",
    "are",
    "be",
    "been",
    "designed",
    "used",
    "using",
    "based",
    "called",
    "known",
    "made",
    "built",
    "intended",
    "meant",
    "able",
    "allowed",
    "и",
    "или",
    "либо",
    "в",
    "во",
    "на",
    "с",
    "со",
    "к",
    "по",
    "от",
    "до",
    "из",
    "за",
    "для",
    "при",
    "под",
    "над",
    "без",
    "через",
    "между",
    "что",
    "как",
    "который",
    "которая",
    "которое",
    "которые",
    "являющийся",
    "являющаяся",
    "являющееся",
    "используемый",
    "используемая",
    "используемое",
    "предназначенный",
    "предназначенная",
    "предназначенное",
    "выполняющий",
    "выполняющая",
    "обеспечивающий",
    "обеспечивающая",
];

/// Bad leading prefixes indicating a fragment/example rather than a clean concept/definition.
const GARBAGE_START_PREFIXES: &[&str] = &[
    "like ",
    "such as ",
    "e.g.",
    "e.g ",
    "например ",
    "как ",
    "вроде ",
    "типа ",
    "also ",
    "often ",
    "usually ",
    "sometimes ",
    "mainly ",
    "primarily ",
    "typically ",
    "normally ",
    "used to ",
    "able to ",
    "people ",
];

/// High-value technical concepts scanned from text: `(term, category, require_exact_case)`.
/// Ambiguous short ASCII acronyms (e.g. `REST`, `RAM`, `ARM`, `NAT`, `ARP`, `OS`, `IP`, `AI`, `ML`,
/// `CPU`, `GPU`, `DNS`, `TCP`, `UDP`, `TLS`, `BGP`, `HTTP`, `SSH`, `SQL`) require exact uppercase
/// matches so lowercase prose words like `"rest"` or `"arm"` never cause false-positive links!
const KNOWN_TECH_TERMS: &[(&str, &str, bool)] = &[
    ("TCP/IP", "protocol", true),
    ("TCP", "protocol", true),
    ("UDP", "protocol", true),
    ("HTTP", "protocol", true),
    ("HTTPS", "protocol", true),
    ("HTTP/2", "protocol", true),
    ("HTTP/3", "protocol", true),
    ("QUIC", "protocol", true),
    ("DNS", "protocol", true),
    ("IPv4", "protocol", false),
    ("IPv6", "protocol", false),
    ("BGP", "protocol", true),
    ("TLS", "security", true),
    ("SSL", "security", true),
    ("ICMP", "protocol", true),
    ("ARP", "protocol", true),
    ("DHCP", "protocol", true),
    ("NAT", "network", true),
    ("OSI", "network", true),
    ("Ethernet", "network", false),
    ("Wi-Fi", "network", false),
    ("VPN", "security", true),
    ("SSH", "security", true),
    ("SMTP", "protocol", true),
    ("WebSocket", "protocol", false),
    ("REST", "software", true),
    ("CPU", "hardware", true),
    ("GPU", "hardware", true),
    ("VRAM", "hardware", true),
    ("RAM", "hardware", true),
    ("DRAM", "hardware", true),
    ("SRAM", "hardware", true),
    ("PCIe", "hardware", false),
    ("NVMe", "hardware", false),
    ("SSD", "hardware", true),
    ("HDD", "hardware", true),
    ("USB", "hardware", true),
    ("SATA", "hardware", true),
    ("BIOS", "os", true),
    ("UEFI", "os", true),
    ("ACPI", "os", true),
    ("SIMD", "hardware", true),
    ("ALU", "hardware", true),
    ("MMU", "hardware", true),
    ("DMA", "hardware", true),
    ("x86_64", "hardware", false),
    ("x86", "hardware", false),
    ("ARM", "hardware", true),
    ("RISC-V", "hardware", false),
    ("CUDA", "software", true),
    ("Vulkan", "software", false),
    ("OpenGL", "software", false),
    ("DirectX", "software", false),
    ("NTFS", "os", true),
    ("FAT32", "os", true),
    ("exFAT", "os", false),
    ("ext4", "os", false),
    ("POSIX", "os", true),
    ("Windows", "os", false),
    ("Linux", "os", false),
    ("SQLite", "software", false),
    ("SQL", "software", true),
    ("JSON", "software", true),
    ("Rust", "software", true),
    ("LLVM", "software", true),
    ("SHA-256", "security", true),
    ("AES", "security", true),
    ("RSA", "security", true),
    ("IETF", "protocol", true),
    ("IEEE", "science", true),
    ("RFC", "protocol", true),
    ("кэш-память", "hardware", false),
    ("виртуальная память", "os", false),
    ("файловая система", "os", false),
    ("ядро ОС", "os", false),
    ("операционная система", "os", false),
    ("маршрутизация", "network", false),
    ("криптография", "security", false),
    ("шифрование", "security", false),
    ("компилятор", "software", false),
    ("нейросеть", "science", false),
    ("машинное обучение", "science", false),
    ("искусственный интеллект", "science", false),
    ("квантовая механика", "science", false),
    ("теория информации", "math", false),
    ("транзистор", "hardware", false),
    ("микропроцессор", "hardware", false),
    ("полупроводник", "science", false),
    ("материнская плата", "hardware", false),
    ("база данных", "software", false),
    ("алгоритм", "math", false),
    ("многопоточность", "os", false),
    ("прерывание", "os", false),
    ("сетевой пакет", "network", false),
    ("сокет", "network", false),
    ("интегральная схема", "hardware", false),
];

/// Map Russian or shorthand technical concepts to crisp English search queries for EN Wiki / RFC / arXiv.
pub fn ru_to_en_query(topic: &str) -> String {
    let key = normalize_concept_key(topic);
    let mapped = match key.as_str() {
        "cpu" | "процессор" | "центральный процессор" | "цп" | "цпу" => "Central processing unit",
        "gpu" | "видеокарта" | "графический процессор" => "Graphics processing unit",
        "ram" | "озу" | "оперативная память" => "Random-access memory",
        "vram" | "видеопамять" => "Video RAM",
        "pcie" | "pci express" => "PCI Express",
        "ssd/диск" | "ssd" | "твердотельный накопитель" | "накопитель" => "Solid-state drive",
        "hdd" | "жёсткий диск" | "жесткий диск" => "Hard disk drive",
        "ntfs" => "NTFS",
        "windows" => "Microsoft Windows",
        "linux" => "Linux",
        "ядро ос" | "ядро операционной системы" | "ядро" => "Kernel (operating system)",
        "операционная система" | "ос" => "Operating system",
        "процессы" | "процесс" => "Process (computing)",
        "сетевой стек" | "tcp/ip" => "Internet protocol suite",
        "tcp" => "Transmission Control Protocol",
        "udp" => "User Datagram Protocol",
        "ipv4" => "IPv4",
        "ipv6" => "IPv6",
        "dns" => "Domain Name System",
        "http" => "HTTP",
        "https" => "HTTPS",
        "tls" => "Transport Layer Security",
        "bgp" => "Border Gateway Protocol",
        "интернет" => "Internet",
        "маршрутизация" => "Routing",
        "нейросеть" | "нейронная сеть" | "искусственная нейронная сеть" => {
            "Artificial neural network"
        }
        "искусственный интеллект" | "ии" => "Artificial intelligence",
        "машинное обучение" => "Machine learning",
        "файловая система" => "File system",
        "виртуальная память" => "Virtual memory",
        "кэш-память" | "кэш" => "CPU cache",
        "криптография" => "Cryptography",
        "шифрование" => "Encryption",
        "компилятор" => "Compiler",
        "база данных" => "Database",
        "алгоритм" => "Algorithm",
        "транзистор" => "Transistor",
        "интегральная схема" => "Integrated circuit",
        "материнская плата" => "Motherboard",
        "полупроводник" => "Semiconductor",
        "многопоточность" => "Multithreading (computer architecture)",
        "квантовая механика" | "квантовая физика" => "Quantum mechanics",
        "теория информации" => "Information theory",
        "физика" => "Physics",
        "математика" => "Mathematics",
        "логика" => "Logic",
        "земля" => "Earth",
        "мой пк" | "персональный компьютер" | "компьютер" => "Personal computer",
        "архитектура x86_64" | "x86_64" | "x86-64" => "x86-64",
        "архитектура aarch64" | "arm" => "ARM architecture family",
        _ => return topic.trim().to_string(),
    };
    mapped.to_string()
}

/// Expand Russian content stems to equivalent English stems for cross-lingual corroboration & claim checks.
fn expand_ru_en_equivalents(token: &str) -> Vec<&'static str> {
    let t = token.to_lowercase();
    let mut out = Vec::new();
    const STEM_MAP: &[(&str, &[&str])] = &[
        ("домен", &["domain"]),
        ("имен", &["name", "naming"]),
        ("имён", &["name", "naming"]),
        ("имя", &["name", "naming"]),
        ("адрес", &["address", "addresses", "addressing"]),
        ("преобразован", &["translate", "translation", "resolution", "resolve", "mapping"]),
        ("преобразу", &["translate", "convert", "resolve"]),
        ("разрешен", &["resolution", "resolve"]),
        ("плоск", &["flat"]),
        ("земл", &["earth"]),
        ("шарообраз", &["spherical", "sphere", "round", "oblate"]),
        ("шар", &["sphere", "spherical", "round"]),
        ("кругл", &["round", "spherical", "sphere"]),
        ("сферич", &["spherical", "sphere", "round"]),
        ("протокол", &["protocol", "protocols"]),
        ("быстр", &["fast", "high-speed", "rapid"]),
        ("медлен", &["slow"]),
        ("пакет", &["packet", "packets", "datagram"]),
        ("доставк", &["delivery"]),
        ("надёжн", &["reliable", "reliability"]),
        ("надежн", &["reliable", "reliability"]),
        ("гарантир", &["guarantee", "guarantees", "reliable"]),
        ("сеть", &["network", "internet"]),
        ("сетев", &["network", "networking"]),
        ("памят", &["memory", "ram"]),
        ("процессор", &["processor", "cpu"]),
        ("видеокарт", &["graphics", "gpu", "video"]),
        ("графическ", &["graphics", "gpu"]),
        ("вычислен", &["computing", "computation", "processing"]),
        ("параллельн", &["parallel"]),
        ("шифрован", &["encryption", "encrypted", "cryptography"]),
        ("безопасн", &["security", "secure"]),
        ("файл", &["file", "filesystem"]),
        ("ядр", &["kernel", "core"]),
        ("инструкц", &["instruction", "instructions"]),
        ("устройств", &["device", "unit", "hardware"]),
        ("электронн", &["electronic", "circuit"]),
        ("схем", &["circuit"]),
        ("транспортн", &["transport"]),
        ("прикладн", &["application"]),
        ("распредел", &["distributed"]),
        ("иерархич", &["hierarchical"]),
        ("маршрут", &["routing", "route"]),
        ("нейросет", &["neural", "network"]),
        ("нейронн", &["neural"]),
        ("компьютер", &["computer", "computing"]),
        ("операционн", &["operating"]),
        ("рендеринг", &["rendering", "graphics"]),
        ("интернет", &["internet"]),
    ];

    for &(prefix, equivalents) in STEM_MAP {
        if t.starts_with(prefix) {
            out.extend_from_slice(equivalents);
        }
    }
    // Also map EN -> RU reverse check via shared lookup if token is English
    match t.as_str() {
        "cpu" => out.extend_from_slice(&["processor", "central", "процессор"]),
        "gpu" => out.extend_from_slice(&["graphics", "processor", "видеокарта", "графический"]),
        "ram" => out.extend_from_slice(&["memory", "random-access", "оперативная", "память"]),
        "dns" => out.extend_from_slice(&["domain", "name", "доменных", "имён"]),
        "tcp" => out.extend_from_slice(&["transmission", "control", "transport"]),
        "udp" => out.extend_from_slice(&["datagram", "connectionless", "transport"]),
        "http" => out.extend_from_slice(&["hypertext", "application", "web"]),
        "pcie" => out.extend_from_slice(&["pci", "express", "bus", "шина"]),
        _ => {}
    }
    out
}

/// Canonicalize common cross-lingual English/Russian object phrases so independent RU + EN + RFC
/// sources converge onto shared canonical graph edges and genuinely trigger NARS revision.
pub fn canonicalize_cross_lingual_object(raw: &str) -> String {
    let key = normalize_concept_key(raw);
    match key.as_str() {
        "central processing unit" | "центральный процессор" | "процессор" | "microprocessor"
        | "микропроцессор" => "CPU".to_string(),
        "graphics processing unit" | "графический процессор" | "видеокарта" => "GPU".to_string(),
        "random-access memory" | "random access memory" | "оперативная память" | "ram" => {
            "Оперативная память".to_string()
        }
        "operating system" | "операционная система" => "Операционная система".to_string(),
        "operating system kernel" | "kernel" | "ядро операционной системы" | "ядро ос" => {
            "Ядро ОС".to_string()
        }
        "internet protocol suite" | "стек протоколов tcp/ip" | "семейство протоколов tcp/ip"
        | "tcp/ip" => "TCP/IP".to_string(),
        "domain name system" | "система доменных имён" | "система доменных имен" | "dns" => {
            "DNS".to_string()
        }
        "transmission control protocol" | "tcp" => "TCP".to_string(),
        "user datagram protocol" | "udp" => "UDP".to_string(),
        "hypertext transfer protocol" | "http" => "HTTP".to_string(),
        "internet" | "интернет" | "глобальная сеть" | "всемирная сеть" => {
            "Интернет".to_string()
        }
        "communication protocol"
        | "communications protocol"
        | "network protocol"
        | "сетевой протокол"
        | "протокол передачи данных"
        | "коммуникационный протокол" => "Сетевой протокол".to_string(),
        "application layer protocol" | "протокол прикладного уровня" => {
            "Протокол прикладного уровня".to_string()
        }
        "transport layer protocol" | "транспортный протокол" | "протокол транспортного уровня" => {
            "Транспортный протокол".to_string()
        }
        "computer network" | "компьютерная сеть" | "вычислительная сеть" => {
            "Компьютерная сеть".to_string()
        }
        "file system" | "файловая система" => "Файловая система".to_string(),
        "computer hardware" | "аппаратное обеспечение" => "Аппаратное обеспечение".to_string(),
        "software" | "программное обеспечение" => "Программное обеспечение".to_string(),
        "artificial neural network" | "neural network" | "нейронная сеть" | "нейросеть" => {
            "Нейросеть".to_string()
        }
        "integrated circuit" | "интегральная схема" | "электронный блок" => {
            "Интегральная схема".to_string()
        }
        "computer memory" | "компьютерная память" | "память" => {
            "Компьютерная память".to_string()
        }
        "pci express" | "pcie" => "PCIe".to_string(),
        "cryptography" | "криптография" => "Криптография".to_string(),
        "routing" | "маршрутизация" => "Маршрутизация".to_string(),
        "parallel computing" | "параллельные вычисления" => {
            "Параллельные вычисления".to_string()
        }
        "machine instructions" | "машинные инструкции" | "машинный код" => {
            "Машинные инструкции".to_string()
        }
        _ => raw.to_string(),
    }
}

/// Infer a clean domain category for a concept name using whole-word checks for short acronyms
/// so words like `"framework"` NEVER match `"ram"` -> `"hardware"`, and AI/ML terms classify
/// as `"ai"` BEFORE `"сеть"` / `"network"`.
pub fn infer_category(name: &str) -> &'static str {
    let cleaned = strip_combining_marks(name);
    let lower = normalize_concept_key(&cleaned);

    let has_word = |w: &str| contains_whole_term(&lower, w);

    // Check AI / ML terms FIRST so "Нейронная сеть" / "Neural network" classifies as "ai", NOT "network"!
    if has_word("ai")
        || has_word("ml")
        || has_word("llm")
        || has_word("hdc")
        || has_word("nars")
        || lower.contains("нейро")
        || lower.contains("neural")
        || lower.contains("machine learning")
        || lower.contains("deep learning")
        || lower.contains("машинное обучение")
        || lower.contains("глубокое обучение")
        || lower.contains("искусственный интеллект")
        || lower.contains("artificial intelligence")
        || lower.contains("transformer")
    {
        return "ai";
    }

    if has_word("tcp")
        || has_word("tcp/ip")
        || has_word("udp")
        || has_word("http")
        || has_word("https")
        || has_word("http/2")
        || has_word("http/3")
        || has_word("dns")
        || has_word("ipv4")
        || has_word("ipv6")
        || has_word("bgp")
        || has_word("icmp")
        || has_word("arp")
        || has_word("dhcp")
        || has_word("quic")
        || has_word("smtp")
        || has_word("rfc")
        || has_word("ietf")
        || lower.contains("протокол")
        || lower.contains("protocol")
    {
        return "protocol";
    }
    if has_word("tls")
        || has_word("ssl")
        || has_word("ssh")
        || has_word("aes")
        || has_word("rsa")
        || has_word("sha-256")
        || has_word("vpn")
        || lower.contains("крипто")
        || lower.contains("шифр")
        || lower.contains("security")
        || lower.contains("crypt")
    {
        return "security";
    }
    if has_word("nat")
        || has_word("osi")
        || has_word("ethernet")
        || has_word("wi-fi")
        || has_word("сеть")
        || lower.contains("сетев")
        || lower.contains("интернет")
        || lower.contains("маршрут")
        || lower.contains("network")
        || lower.contains("routing")
        || lower.contains("internet")
        || lower.contains("сокет")
        || lower.contains("пакет")
    {
        return "network";
    }
    if has_word("cpu")
        || has_word("gpu")
        || has_word("ram")
        || has_word("rom")
        || has_word("dram")
        || has_word("sram")
        || has_word("vram")
        || has_word("ssd")
        || has_word("hdd")
        || has_word("pcie")
        || has_word("nvme")
        || has_word("usb")
        || has_word("sata")
        || has_word("bus")
        || has_word("alu")
        || has_word("mmu")
        || has_word("simd")
        || has_word("dma")
        || has_word("x86")
        || has_word("x86_64")
        || has_word("x86-64")
        || has_word("arm")
        || has_word("risc-v")
        || lower.contains("процессор")
        || lower.contains("видеокарт")
        || lower.contains("оперативная память")
        || lower.contains("видеопамять")
        || lower.contains("кэш-память")
        || lower.contains("компьютерная память")
        || lower.contains("накопител")
        || lower.contains("транзистор")
        || lower.contains("интегральн")
        || lower.contains("материнск")
        || lower.contains("hardware")
        || lower.contains("аппаратн")
    {
        return "hardware";
    }
    if has_word("windows")
        || has_word("linux")
        || has_word("macos")
        || has_word("ntfs")
        || has_word("fat32")
        || has_word("exfat")
        || has_word("ext4")
        || has_word("posix")
        || has_word("bios")
        || has_word("uefi")
        || has_word("acpi")
        || has_word("os")
        || has_word("ос")
        || lower.contains("ядро")
        || lower.contains("процесс")
        || lower.contains("файлов")
        || lower.contains("операционная система")
        || lower.contains("многопоточн")
        || lower.contains("прерывани")
        || lower.contains("kernel")
        || lower.contains("file system")
    {
        return "os";
    }
    if lower.contains("математ")
        || lower.contains("алгоритм")
        || lower.contains("логик")
        || lower.contains("теория информац")
        || has_word("math")
        || lower.contains("mathematics")
        || lower.contains("algorithm")
    {
        return "math";
    }
    if has_word("ai")
        || has_word("ml")
        || has_word("ieee")
        || lower.contains("нейросет")
        || lower.contains("нейронн")
        || lower.contains("квантов")
        || lower.contains("физик")
        || lower.contains("полупровод")
        || lower.contains("наук")
        || lower.contains("интеллект")
        || lower.contains("обучен")
        || lower.contains("neural")
        || lower.contains("quantum")
        || lower.contains("physics")
        || lower.contains("science")
    {
        return "science";
    }
    if has_word("rust")
        || has_word("sql")
        || has_word("sqlite")
        || has_word("json")
        || has_word("api")
        || has_word("rest")
        || has_word("llvm")
        || has_word("cuda")
        || has_word("vulkan")
        || has_word("opengl")
        || has_word("directx")
        || lower.contains("компилятор")
        || lower.contains("база данных")
        || lower.contains("программ")
        || lower.contains("software")
        || lower.contains("compiler")
        || lower.contains("database")
    {
        return "software";
    }
    "concept"
}

/// Returns true if the topic is primarily about networking or internet protocols (triggers IETF RFC lookup).
pub fn is_protocol_topic(topic: &str, category_hint: &str) -> bool {
    if matches!(category_hint, "protocol" | "network" | "security") {
        return true;
    }
    let k = normalize_concept_key(topic);
    const MARKERS: &[&str] = &[
        "dns",
        "tcp",
        "tcp/ip",
        "udp",
        "http",
        "https",
        "ipv4",
        "ipv6",
        "bgp",
        "tls",
        "ssl",
        "icmp",
        "arp",
        "dhcp",
        "quic",
        "smtp",
        "ssh",
        "osi",
        "rfc",
        "ietf",
        "websocket",
        "интернет",
        "internet",
        "маршрутизация",
        "routing",
        "сетевой стек",
        "протокол",
        "protocol",
        "ethernet",
        "wi-fi",
        "vpn",
    ];
    MARKERS.iter().any(|m| contains_whole_term(&k, m))
}

/// Returns true ONLY for concrete technical protocol/standard identifiers (never broad categories like `"Сетевой стек"`).
pub fn is_concrete_rfc_protocol(topic: &str) -> bool {
    let k = normalize_concept_key(topic);
    const CONCRETE: &[&str] = &[
        "dns",
        "tcp",
        "tcp/ip",
        "udp",
        "http",
        "https",
        "http/2",
        "http/3",
        "ipv4",
        "ipv6",
        "bgp",
        "tls",
        "ssl",
        "icmp",
        "arp",
        "dhcp",
        "quic",
        "smtp",
        "imap",
        "pop3",
        "ssh",
        "ftp",
        "websocket",
        "oauth",
        "jwt",
        "sip",
        "rtp",
        "ntp",
        "snmp",
        "ldap",
        "nat",
    ];
    CONCRETE.iter().any(|m| k == *m)
}

/// Returns true if the topic is a scientific / CS / hardware / mathematical concept suitable for arXiv lookup.
pub fn is_scientific_topic(topic: &str, category_hint: &str) -> bool {
    if matches!(category_hint, "ai" | "science" | "math" | "hardware" | "software") {
        return true;
    }
    let k = normalize_concept_key(topic);
    const MARKERS: &[&str] = &[
        "нейросет",
        "нейронн",
        "интеллект",
        "обучен",
        "алгоритм",
        "квантов",
        "физик",
        "математ",
        "криптограф",
        "компилятор",
        "процессор",
        "cpu",
        "gpu",
        "память",
        "ram",
        "vram",
        "архитектур",
        "neural",
        "quantum",
        "algorithm",
        "compiler",
        "hdc",
        "nars",
        "информац",
    ];
    MARKERS
        .iter()
        .any(|m| if m.len() <= 4 { contains_whole_term(&k, m) } else { k.contains(m) })
}

/// Returns true if the topic belongs to computing, software, protocols, AI, security, OS, or hardware
/// (triggers GitHub Public Open-Source Ecosystem lookup).
pub fn is_computing_or_tech_topic(topic: &str, category_hint: &str) -> bool {
    if matches!(
        category_hint,
        "ai" | "software" | "protocol" | "network" | "security" | "hardware" | "os"
    ) {
        return true;
    }
    let k = normalize_concept_key(topic);
    const MARKERS: &[&str] = &[
        "rust", "python", "linux", "windows", "docker", "kubernetes", "git", "sql", "sqlite",
        "http", "tcp", "udp", "dns", "quic", "tls", "bgp", "grpc", "graphql", "rest", "api",
        "json", "llvm", "cuda", "vulkan", "opengl", "cpu", "gpu", "ram", "vram", "pcie", "ntfs",
        "x86", "arm", "risc-v", "ai", "ml", "llm", "hdc", "nars", "нейросет", "нейронн",
        "компилятор", "протокол", "алгоритм", "криптограф", "шифрован", "база данных",
        "файловая система", "ядро ос", "операционная система", "сетевой стек", "машинное обучение",
        "искусственный интеллект", "database", "compiler", "neural", "algorithm", "kernel",
        "protocol", "cryptography", "software", "computing",
    ];
    MARKERS
        .iter()
        .any(|m| if m.len() <= 4 { contains_whole_term(&k, m) } else { k.contains(m) })
}

/// Strip Unicode combining diacritical marks (`U+0300..=U+036F`), such as Russian Wikipedia
/// stress marks (`U+0301`, e.g. `"Нейро́нная сеть"` -> `"Нейронная сеть"`), while preserving
/// precomposed letters like `'ё'` and `'й'`.
pub fn strip_combining_marks(s: &str) -> String {
    s.chars()
        .filter(|&c| !('\u{0300}'..='\u{036F}').contains(&c))
        .collect()
}

/// Strip MediaWiki plain-text `== Heading ==` section markers, combining stress marks, and cut off
/// bibliography / footnote tail sections (`== Примечания ==`, `== References ==`, `== See also ==`, etc.).
pub fn clean_mediawiki_extract(text: &str) -> String {
    let deaccented = strip_combining_marks(text);
    let mut kept_lines = Vec::new();
    for raw_line in deaccented.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("==") && trimmed.ends_with("==") {
            let heading = trimmed.trim_matches('=').trim().to_lowercase();
            const STOP_HEADINGS: &[&str] = &[
                "примечания",
                "см. также",
                "литература",
                "ссылки",
                "источники",
                "библиография",
                "references",
                "see also",
                "external links",
                "further reading",
                "notes",
                "bibliography",
                "citations",
            ];
            if STOP_HEADINGS.iter().any(|h| heading == *h) {
                break;
            }
            // Skip section heading itself so it never leaks as a sentence
            continue;
        }
        kept_lines.push(trimmed);
    }
    kept_lines.join("\n")
}

/// UTF-8 safe string truncation on character boundaries.
pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Remove balanced parenthetical glosses `(...)` and citation brackets `[...]` cleanly.
pub fn strip_parentheticals(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut paren_depth: usize = 0;
    let mut bracket_depth: usize = 0;
    for ch in input.chars() {
        match ch {
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            _ if paren_depth == 0 && bracket_depth == 0 => out.push(ch),
            _ => {}
        }
    }
    collapse_whitespace(&out)
}

fn collapse_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_ws = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_ws && !out.is_empty() {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Split encyclopedic text into sentences while protecting common abbreviations and decimal numbers.
pub fn split_sentences(text: &str) -> Vec<String> {
    let cleaned = text.replace('\r', "\n");
    let chars: Vec<char> = cleaned.chars().collect();
    let mut sentences = Vec::new();
    let mut current = String::new();

    for i in 0..chars.len() {
        let ch = chars[i];
        if ch == '\n' {
            let s = collapse_whitespace(&current);
            if s.chars().count() >= 12 {
                sentences.push(s);
            }
            current.clear();
            continue;
        }
        current.push(ch);

        if matches!(ch, '.' | '!' | '?') {
            let next_is_boundary = match chars.get(i + 1) {
                None => true,
                Some(nc) => nc.is_whitespace() || matches!(nc, '"' | '»' | ')'),
            };
            if !next_is_boundary {
                continue;
            }
            if ch == '.' && is_protected_abbreviation(&current) {
                continue;
            }
            if ch == '.' {
                let prev_digit = i > 0 && chars[i - 1].is_ascii_digit();
                let next_digit = chars.get(i + 1).map(|c| c.is_ascii_digit()).unwrap_or(false);
                if prev_digit && next_digit {
                    continue;
                }
            }
            let s = collapse_whitespace(&current);
            if s.chars().count() >= 12 {
                sentences.push(s);
            }
            current.clear();
        }
    }

    let tail = collapse_whitespace(&current);
    if tail.chars().count() >= 12 {
        sentences.push(tail);
    }
    sentences
}

fn is_protected_abbreviation(current: &str) -> bool {
    let lower = current.to_lowercase();
    const ABBREVS: &[&str] = &[
        "т. д.", "т. п.", "т. е.", "т.д.", "т.п.", "т.е.", "т. н.", "т.н.", "и др.", "др.",
        "англ.", "лат.", "греч.", "нем.", "фр.", "см.", "напр.", "гг.", "вв.", "e.g.", "i.e.",
        "vs.", "etc.", "dr.", "mr.", "ms.", "inc.", "ltd.", "st.", "no.", "fig.",
    ];
    ABBREVS.iter().any(|a| lower.ends_with(a))
}

/// Clean a candidate concept or fact object phrase, enforcing length 2..=54 and rejecting stop-words,
/// dates, Wikipedia meta-pages, garbage prefixes, and dangling prepositions/verbs/participles.
pub fn clean_concept_phrase(raw: &str) -> Option<String> {
    let deaccented = strip_combining_marks(raw);
    let raw_trimmed = deaccented.trim();
    let raw_lower = raw_trimmed.to_lowercase();
    if raw_lower.contains("(значения)") || raw_lower.contains("(disambiguation)") {
        return None;
    }
    // Strip trailing Wikipedia parenthetical disambiguator like "Carmel (процессор)" -> "Carmel"
    let base_raw = if raw_trimmed.ends_with(')') {
        if let Some(open_idx) = raw_trimmed.rfind(" (") {
            &raw_trimmed[..open_idx]
        } else {
            raw_trimmed
        }
    } else {
        raw_trimmed
    };
    let mut s = base_raw
        .trim()
        .trim_matches(|c: char| {
            matches!(
                c,
                '"' | '\'' | '«' | '»' | '„' | '“' | '”' | '(' | ')' | '[' | ']' | ',' | ';' | ':'
                    | '.' | '!' | '?' | '—' | '–' | '-' | '/'
            )
        })
        .trim()
        .to_string();

    // Reject garbage prefixes immediately (before article stripping hides them)
    let lower_initial = s.to_lowercase();
    if GARBAGE_START_PREFIXES
        .iter()
        .any(|p| lower_initial.starts_with(p))
    {
        return None;
    }

    // Strip leading English articles or Russian filler starters safely on char boundaries
    for prefix in [
        "the ", "a ", "an ", "any ", "some ", "such ", "это ", "один из ", "одна из ", "одно из ",
    ] {
        let lower_s = s.to_lowercase();
        if lower_s.starts_with(prefix) {
            let skip_chars = prefix.chars().count();
            s = s.chars().skip(skip_chars).collect::<String>().trim().to_string();
        }
    }

    s = collapse_whitespace(&s);
    let char_len = s.chars().count();
    if !(2..=54).contains(&char_len) {
        return None;
    }

    let lower = s.to_lowercase();
    if GARBAGE_START_PREFIXES.iter().any(|p| lower.starts_with(p)) {
        return None;
    }

    if lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("www.")
        || (lower.contains(':')
            && (lower.starts_with("категория:")
                || lower.starts_with("википедия:")
                || lower.starts_with("файл:")
                || lower.starts_with("шаблон:")
                || lower.starts_with("category:")
                || lower.starts_with("file:")
                || lower.starts_with("template:")
                || lower.starts_with("help:")
                || lower.starts_with("portal:")
                || lower.starts_with("special:")
                || lower.starts_with("wikipedia:")))
        || lower.starts_with("список ")
        || lower.starts_with("list of ")
        || lower.contains("(значения)")
        || lower.contains("(disambiguation)")
        || lower.starts_with("isbn")
        || lower.starts_with("issn")
        || lower.starts_with("doi")
        || is_calendar_year_noise(&lower)
    {
        return None;
    }

    if !s.chars().any(|c| c.is_alphabetic()) {
        return None;
    }

    let digit_count = s.chars().filter(|c| c.is_ascii_digit()).count();
    let alpha_count = s.chars().filter(|c| c.is_alphabetic()).count();
    if digit_count > alpha_count && !SHORT_TECH_WHITELIST.contains(&lower.as_str()) {
        return None;
    }

    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '/')
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() || words.len() > 6 {
        return None;
    }

    // Reject dangling trailing prepositions / verbs / participles (e.g. "people to", "circuit designed")
    if let Some(&last_word) = words.last() {
        if DANGLING_END_WORDS.contains(&last_word) {
            return None;
        }
    }

    if words.len() == 1 {
        let w = words[0];
        if STOP_WORDS.contains(&w) {
            return None;
        }
        if w.chars().count() < 3 && !SHORT_TECH_WHITELIST.contains(&w) {
            return None;
        }
    } else if words.iter().all(|w| STOP_WORDS.contains(w)) {
        return None;
    }

    Some(s)
}

/// Reject Wikipedia calendar-year chronicle and century/decade titles like
/// `"1949 год в науке"`, `"2005 год в информационных технологиях"`, `"1998 in computing"`,
/// `"2000s in science"`, `"1995 год"`, `"XXI век"`, while preserving real versioned tech terms
/// such as `"HTTP/3"`, `"TLS 1.3"`, `"IPv6"`, `"SHA-256"`, `"x86_64"`.
pub(crate) fn is_calendar_year_noise(lower: &str) -> bool {
    if lower.contains(" год в ")
        || lower.contains(" годы в ")
        || lower.contains(" in computing")
        || lower.contains(" in science")
        || lower.contains(" in technology")
        || lower.contains(" in software")
        || lower.contains(" in history")
        || lower.contains(" in literature")
        || lower.contains(" in film")
        || lower.contains(" in video games")
        || lower.contains(" in internet")
        || lower.contains(" in aviation")
        || lower.contains(" in spaceflight")
    {
        return true;
    }

    // Check leading 4-digit calendar year (1000..=2999), optionally decade-suffixed (`1990s`, `1990-е`)
    let first_tok = lower.split_whitespace().next().unwrap_or("");
    let year_digits: String = first_tok.chars().take_while(|c| c.is_ascii_digit()).collect();
    if year_digits.len() == 4 {
        if let Ok(year) = year_digits.parse::<u32>() {
            if (1000..=2999).contains(&year) {
                let tail = &first_tok[4..];
                let looks_like_year_tok = tail.is_empty()
                    || matches!(tail, "s" | "-е" | "-х" | "-й" | "-го" | "-м");
                if looks_like_year_tok
                    && (lower.contains(" год")
                        || lower.contains(" в ")
                        || lower.contains(" in ")
                        || lower.contains(" век")
                        || lower.contains(" century")
                        || lower.contains(" decade")
                        || first_tok == lower)
                {
                    return true;
                }
            }
        }
    }

    // Reject standalone Roman-numeral centuries like "xxi век" / "21st century"
    if (lower.ends_with(" век") || lower.ends_with(" века") || lower.ends_with(" century"))
        && lower.split_whitespace().count() <= 3
    {
        return true;
    }

    false
}

/// Trim an extracted object clause to its concise core noun phrase without losing real RU/EN definitions.
fn trim_to_core_object(rhs: &str) -> Option<String> {
    let mut cut = rhs.trim();

    // Stage 1: Hard clause & participial modifier boundaries
    let hard_delimiters = [
        ".",
        ";",
        " — ",
        "(",
        ", который",
        ", которая",
        ", которое",
        ", которые",
        ", выполняющ",
        ", предназнач",
        ", использу",
        ", позволя",
        ", обеспечива",
        ", работающ",
        ", представляющ",
        ", состоящ",
        ", а также",
        ", но ",
        ", где ",
        " выполняющее",
        " выполняющая",
        " выполняющий",
        " предназначенное",
        " предназначенная",
        " предназначенный",
        " и использует",
        " и применяет",
        " и работает",
        " и обеспечивает",
        " и гарантирует",
        " и передаёт",
        " и передает",
        " и позволяет",
        " и включает",
        " и состоит",
        " и соединяет",
        ", that ",
        ", which ",
        ", used ",
        ", designed ",
        ", allowing ",
        ", providing ",
        " that ",
        " which ",
        " designed ",
        " used to ",
        " used for ",
        " used by ",
        " using ",
        " allowing ",
        " providing ",
        " intended ",
        " responsible ",
        " capable ",
        " in order to ",
        " and uses ",
        " and utilizes ",
        " and provides ",
        " and connects ",
        " and runs ",
        " and includes ",
        " and consists ",
        " and supports ",
        " connected to ",
        " для того чтобы",
        " для ",
        " for ",
        ", ",
    ];

    for delim in hard_delimiters {
        if let Some((idx, _)) = find_case_insensitive(cut, delim) {
            if matches!(delim, ", " | " for " | " для ") && cut[..idx].chars().count() < 3 {
                continue;
            }
            cut = &cut[..idx];
        }
    }

    // Stage 2: If a clean definition still exceeds ~46 chars (e.g. "отдельное устройство персонального компьютера или игровой приставки"),
    // trim smartly at coordinating conjunctions so the core noun phrase is preserved!
    if cut.chars().count() > 46 {
        for soft_delim in [" или ", " либо ", " or ", " и ", " and ", " with ", " с "] {
            if let Some((idx, _)) = find_case_insensitive(cut, soft_delim) {
                if cut[..idx].chars().count() >= 8 {
                    cut = &cut[..idx];
                    if cut.chars().count() <= 46 {
                        break;
                    }
                }
            }
        }
    }

    let cleaned = clean_concept_phrase(cut)?;
    Some(canonicalize_cross_lingual_object(&cleaned))
}

/// UTF-8 safe case-insensitive substring search returning exact `(start_byte, end_byte)` byte offsets
/// in `haystack` (safe even with multi-byte / case-expanding Unicode characters like `'İ'`, `'K'`, `'ẞ'`).
pub(crate) fn find_case_insensitive(haystack: &str, needle: &str) -> Option<(usize, usize)> {
    let needle_lower: Vec<char> = needle.to_lowercase().chars().collect();
    if needle_lower.is_empty() {
        return None;
    }

    // Flatten each haystack char's lowercase expansion while keeping exact UTF-8 char byte bounds
    let mut flat: Vec<(char, usize, usize)> = Vec::with_capacity(haystack.len());
    for (byte_start, ch) in haystack.char_indices() {
        let byte_end = byte_start + ch.len_utf8();
        for lc in ch.to_lowercase() {
            flat.push((lc, byte_start, byte_end));
        }
    }

    if needle_lower.len() > flat.len() {
        return None;
    }

    for i in 0..=(flat.len() - needle_lower.len()) {
        // Avoid starting in the middle of a multi-char lowercase expansion
        if i > 0 && flat[i].1 == flat[i - 1].1 {
            continue;
        }
        let mut matched = true;
        for j in 0..needle_lower.len() {
            if flat[i + j].0 != needle_lower[j] {
                matched = false;
                break;
            }
        }
        if matched {
            let last_idx = i + needle_lower.len() - 1;
            let start_byte = flat[i].1;
            let end_byte = flat[last_idx].2;
            debug_assert!(haystack.is_char_boundary(start_byte));
            debug_assert!(haystack.is_char_boundary(end_byte));
            return Some((start_byte, end_byte));
        }
    }

    None
}

fn sentence_mentions_topic(sentence: &str, topic: &str) -> bool {
    let en_topic = ru_to_en_query(topic);
    if contains_whole_term(sentence, topic) || contains_whole_term(sentence, &en_topic) {
        return true;
    }
    let topic_tokens = extract_content_tokens(topic);
    let en_tokens = extract_content_tokens(&en_topic);
    let sent_tokens = extract_content_tokens(sentence);
    if sent_tokens.is_empty() {
        return false;
    }
    let check_set = |needles: &[String]| {
        if needles.is_empty() {
            return false;
        }
        let hits = needles
            .iter()
            .filter(|t| sent_tokens.iter().any(|st| tokens_match(t, st)))
            .count();
        hits == needles.len() || (needles.len() >= 2 && hits * 2 >= needles.len())
    };
    check_set(&topic_tokens) || check_set(&en_tokens)
}

fn resolve_subject(
    raw_lhs: &str,
    topic: &str,
    sentence_idx: usize,
    strict_topic_match: bool,
) -> Option<String> {
    let trimmed = raw_lhs
        .trim()
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '«' | '»' | ',' | ';' | ':' | '—' | '-'))
        .trim();

    if trimmed.is_empty() {
        return if strict_topic_match {
            None
        } else {
            Some(topic.to_string())
        };
    }

    let lower = normalize_concept_key(trimmed);
    if PRONOUN_SUBJECTS.contains(&lower.as_str()) {
        return if strict_topic_match {
            None
        } else {
            Some(topic.to_string())
        };
    }

    let topic_key = normalize_concept_key(topic);
    let en_topic_key = normalize_concept_key(&ru_to_en_query(topic));
    let en_lhs_key = normalize_concept_key(&ru_to_en_query(trimmed));

    if lower == topic_key
        || lower == en_topic_key
        || (!en_topic_key.is_empty() && en_lhs_key == en_topic_key)
        || lower.contains(&topic_key)
        || (!en_topic_key.is_empty() && lower.contains(&en_topic_key))
        || (lower.chars().count() >= 3 && topic_key.contains(&lower))
        || (lower.chars().count() >= 4
            && !en_topic_key.is_empty()
            && en_topic_key.contains(&lower))
    {
        return Some(topic.to_string());
    }

    if strict_topic_match {
        // In strict mode (e.g. arXiv abstracts), NEVER blindly rebind unrelated subjects to `topic`!
        return None;
    }

    if trimmed.chars().count() > 36 || (sentence_idx == 0 && trimmed.split_whitespace().count() > 3)
    {
        return Some(topic.to_string());
    }

    clean_concept_phrase(trimmed)
}

/// Pure-Rust semantic fact & linked-concept extractor from RU/EN encyclopedic or technical passages.
pub fn extract_facts_from_text(
    topic: &str,
    topic_category: &str,
    text: &str,
) -> ExtractionResult {
    extract_facts_from_text_with_options(topic, topic_category, text, false)
}

/// Variant allowing `strict_topic_only = true` (used for arXiv abstracts so off-topic sentences
/// that do not explicitly mention `topic` are never rebound to `topic`).
pub fn extract_facts_from_text_with_options(
    topic: &str,
    topic_category: &str,
    text: &str,
    strict_topic_only: bool,
) -> ExtractionResult {
    let mut result = ExtractionResult::default();
    let mut seen_edges: HashSet<(String, &'static str, String)> = HashSet::new();
    let mut seen_concepts: HashSet<String> = HashSet::new();
    let topic_key = normalize_concept_key(topic);
    seen_concepts.insert(topic_key.clone());

    let cleaned_text = clean_mediawiki_extract(text);
    let sentences = split_sentences(&cleaned_text);

    for (sent_idx, raw_sent) in sentences.iter().take(28).enumerate() {
        if strict_topic_only && !sentence_mentions_topic(raw_sent, topic) {
            continue;
        }

        let stripped = strip_parentheticals(raw_sent);
        let excerpt = truncate_chars(raw_sent, 210);

        // 1. Definition patterns -> RelationPredicate::IsA
        let def_patterns: &[(&str, f64)] = &[
            (" не является ", 0.12),
            (" не относится к ", 0.12),
            (" is not a ", 0.12),
            (" is not an ", 0.12),
            (" are not ", 0.12),
            (" — это ", 0.90),
            (" - это ", 0.90),
            (" является ", 0.90),
            (" представляет собой ", 0.90),
            (" относится к ", 0.88),
            (" refers to ", 0.88),
            (" stands for ", 0.90),
            (" is defined as ", 0.90),
            (" is a ", 0.90),
            (" is an ", 0.90),
            (" is the ", 0.88),
            (" are a ", 0.88),
            (" are the ", 0.86),
            (" — ", 0.88),
        ];

        for &(pat, freq) in def_patterns {
            if pat == " — " && sent_idx > 1 {
                continue;
            }
            if let Some((start, end)) = find_case_insensitive(&stripped, pat) {
                let lhs = &stripped[..start];
                let rhs = &stripped[end..];
                if let (Some(subj), Some(obj)) = (
                    resolve_subject(lhs, topic, sent_idx, strict_topic_only),
                    trim_to_core_object(rhs),
                ) {
                    push_fact(
                        &mut result.facts,
                        &mut seen_edges,
                        &subj,
                        if normalize_concept_key(&subj) == topic_key {
                            topic_category
                        } else {
                            infer_category(&subj)
                        },
                        RelationPredicate::IsA,
                        &obj,
                        infer_category(&obj),
                        freq,
                        &excerpt,
                    );
                }
                break;
            }
        }

        // 2. Direct PartOf patterns
        let part_of_patterns: &[(&str, f64)] = &[
            (" является частью ", 0.90),
            (" входит в состав ", 0.90),
            (" входит в ", 0.86),
            (" принадлежит к ", 0.86),
            (" is part of ", 0.90),
            (" is a part of ", 0.90),
            (" is a component of ", 0.90),
            (" belongs to ", 0.88),
        ];
        for &(pat, freq) in part_of_patterns {
            if let Some((start, end)) = find_case_insensitive(&stripped, pat) {
                let lhs = &stripped[..start];
                let rhs = &stripped[end..];
                if let (Some(subj), Some(obj)) = (
                    resolve_subject(lhs, topic, sent_idx, strict_topic_only),
                    trim_to_core_object(rhs),
                ) {
                    push_fact(
                        &mut result.facts,
                        &mut seen_edges,
                        &subj,
                        infer_category(&subj),
                        RelationPredicate::PartOf,
                        &obj,
                        infer_category(&obj),
                        freq,
                        &excerpt,
                    );
                }
            }
        }

        // 3. Reverse composition patterns ("X состоит из A, B и C")
        let contains_patterns: &[(&str, f64)] = &[
            (" не состоит из ", 0.12),
            (" does not consist of ", 0.12),
            (" состоит из ", 0.90),
            (" включает в себя ", 0.88),
            (" включает ", 0.86),
            (" consists of ", 0.90),
            (" composed of ", 0.90),
            (" comprises ", 0.88),
            (" includes ", 0.85),
        ];
        for &(pat, freq) in contains_patterns {
            if let Some((start, end)) = find_case_insensitive(&stripped, pat) {
                let lhs = &stripped[..start];
                let rhs = &stripped[end..];
                if let Some(whole) = resolve_subject(lhs, topic, sent_idx, strict_topic_only) {
                    for item in split_enumeration(rhs, 3) {
                        let canon_item = canonicalize_cross_lingual_object(&item);
                        push_fact(
                            &mut result.facts,
                            &mut seen_edges,
                            &canon_item,
                            infer_category(&canon_item),
                            RelationPredicate::PartOf,
                            &whole,
                            infer_category(&whole),
                            freq,
                            &excerpt,
                        );
                    }
                }
            }
        }

        // 4. RunsOn / layered-architecture patterns
        let runs_on_patterns: &[(&str, f64)] = &[
            (" не работает поверх ", 0.12),
            (" не работает на ", 0.12),
            (" does not run on ", 0.12),
            (" работает поверх ", 0.92),
            (" функционирует поверх ", 0.90),
            (" работает на ", 0.88),
            (" выполняется на ", 0.88),
            (" runs on top of ", 0.92),
            (" built on top of ", 0.90),
            (" operates over ", 0.90),
            (" operates on ", 0.88),
            (" runs on ", 0.90),
        ];
        for &(pat, freq) in runs_on_patterns {
            if let Some((start, end)) = find_case_insensitive(&stripped, pat) {
                let lhs = &stripped[..start];
                let rhs = &stripped[end..];
                if let (Some(subj), Some(obj)) = (
                    resolve_subject(lhs, topic, sent_idx, strict_topic_only),
                    trim_to_core_object(rhs),
                ) {
                    push_fact(
                        &mut result.facts,
                        &mut seen_edges,
                        &subj,
                        infer_category(&subj),
                        RelationPredicate::RunsOn,
                        &obj,
                        infer_category(&obj),
                        freq,
                        &excerpt,
                    );
                }
            }
        }

        // 5. Uses patterns
        let uses_patterns: &[(&str, f64)] = &[
            (" не использует ", 0.12),
            (" does not use ", 0.12),
            (" использует ", 0.90),
            (" используют ", 0.88),
            (" применяет ", 0.88),
            (" опирается на ", 0.88),
            (" основан на ", 0.88),
            (" основана на ", 0.88),
            (" основано на ", 0.88),
            (" используется для ", 0.88),
            (" применяется для ", 0.88),
            (" uses ", 0.90),
            (" utilizes ", 0.88),
            (" relies on ", 0.88),
            (" based on ", 0.88),
            (" is used for ", 0.88),
            (" used for ", 0.86),
        ];
        for &(pat, freq) in uses_patterns {
            if let Some((start, end)) = find_case_insensitive(&stripped, pat) {
                let lhs = &stripped[..start];
                let rhs = &stripped[end..];
                if let (Some(subj), Some(obj)) = (
                    resolve_subject(lhs, topic, sent_idx, strict_topic_only),
                    trim_to_core_object(rhs),
                ) {
                    push_fact(
                        &mut result.facts,
                        &mut seen_edges,
                        &subj,
                        infer_category(&subj),
                        RelationPredicate::Uses,
                        &obj,
                        infer_category(&obj),
                        freq,
                        &excerpt,
                    );
                }
            }
        }

        // 6. ConnectsTo patterns
        let connects_patterns: &[(&str, f64)] = &[
            (" соединяет ", 0.90),
            (" связывает ", 0.88),
            (" подключается к ", 0.90),
            (" взаимодействует с ", 0.88),
            (" передаёт данные ", 0.88),
            (" передает данные ", 0.88),
            (" connects to ", 0.90),
            (" connects ", 0.88),
            (" communicates with ", 0.88),
            (" interfaces with ", 0.88),
        ];
        for &(pat, freq) in connects_patterns {
            if let Some((start, end)) = find_case_insensitive(&stripped, pat) {
                let lhs = &stripped[..start];
                let rhs = &stripped[end..];
                if let (Some(subj), Some(obj)) = (
                    resolve_subject(lhs, topic, sent_idx, strict_topic_only),
                    trim_to_core_object(rhs),
                ) {
                    push_fact(
                        &mut result.facts,
                        &mut seen_edges,
                        &subj,
                        infer_category(&subj),
                        RelationPredicate::ConnectsTo,
                        &obj,
                        infer_category(&obj),
                        freq,
                        &excerpt,
                    );
                }
            }
        }

        // 7. Causes / Provides / Enables patterns
        let causes_patterns: &[(&str, f64)] = &[
            (" не обеспечивает ", 0.12),
            (" не гарантирует ", 0.12),
            (" does not guarantee ", 0.12),
            (" does not provide ", 0.12),
            (" обеспечивает ", 0.88),
            (" гарантирует ", 0.90),
            (" вызывает ", 0.90),
            (" приводит к ", 0.88),
            (" преобразует ", 0.88),
            (" выполняет ", 0.86),
            (" causes ", 0.90),
            (" leads to ", 0.88),
            (" provides ", 0.88),
            (" guarantees ", 0.90),
            (" enables ", 0.86),
            (" translates ", 0.88),
        ];
        for &(pat, freq) in causes_patterns {
            if let Some((start, end)) = find_case_insensitive(&stripped, pat) {
                let lhs = &stripped[..start];
                let rhs = &stripped[end..];
                if let (Some(subj), Some(obj)) = (
                    resolve_subject(lhs, topic, sent_idx, strict_topic_only),
                    trim_to_core_object(rhs),
                ) {
                    push_fact(
                        &mut result.facts,
                        &mut seen_edges,
                        &subj,
                        infer_category(&subj),
                        RelationPredicate::Causes,
                        &obj,
                        infer_category(&obj),
                        freq,
                        &excerpt,
                    );
                }
            }
        }

        if result.facts.len() >= 16 {
            break;
        }
    }

    // Extract high-signal linked concepts from known tech terms appearing in the text
    // respecting exact uppercase matching for ambiguous short ASCII acronyms (M2 fix!)
    for &(term, cat, exact_case) in KNOWN_TECH_TERMS {
        let hit = if exact_case {
            contains_whole_term_case_sensitive(text, term)
        } else {
            contains_whole_term(text, term)
        };
        if hit {
            let key = normalize_concept_key(term);
            if seen_concepts.insert(key) {
                result.linked_concepts.push((term.to_string(), cat.to_string()));
            }
        }
    }

    // Promote concise technical objects from extracted facts into linked_concepts
    for fact in &result.facts {
        for cand in [&fact.subject, &fact.object] {
            let word_count = cand.split_whitespace().count();
            if word_count <= 3 && cand.chars().count() <= 34 {
                if let Some(clean) = clean_concept_phrase(cand) {
                    let key = normalize_concept_key(&clean);
                    if seen_concepts.insert(key) {
                        let cat = infer_category(&clean).to_string();
                        result.linked_concepts.push((clean, cat));
                    }
                }
            }
        }
    }

    result
}

#[allow(clippy::too_many_arguments)]
fn push_fact(
    facts: &mut Vec<ExtractedFact>,
    seen: &mut HashSet<(String, &'static str, String)>,
    subject: &str,
    subject_category: &str,
    predicate: RelationPredicate,
    object: &str,
    object_category: &str,
    frequency: f64,
    excerpt: &str,
) {
    let s_key = normalize_concept_key(subject);
    let o_key = normalize_concept_key(object);
    if s_key.is_empty() || o_key.is_empty() || s_key == o_key {
        return;
    }
    if seen.insert((s_key, predicate.as_str(), o_key)) {
        facts.push(ExtractedFact {
            subject: subject.to_string(),
            subject_category: subject_category.to_string(),
            predicate,
            object: object.to_string(),
            object_category: object_category.to_string(),
            frequency,
            excerpt: excerpt.to_string(),
        });
    }
}

fn split_enumeration(rhs: &str, max_items: usize) -> Vec<String> {
    let mut clause = rhs.trim();
    for stop in [".", ";", " — ", "("] {
        if let Some(idx) = clause.find(stop) {
            clause = &clause[..idx];
        }
    }
    let normalized = clause
        .replace(" и ", ", ")
        .replace(" and ", ", ")
        .replace(" а также ", ", ");

    let mut out = Vec::new();
    for piece in normalized.split(',') {
        if out.len() >= max_items {
            break;
        }
        if let Some(clean) = clean_concept_phrase(piece) {
            if clean.split_whitespace().count() <= 4 {
                out.push(clean);
            }
        }
    }
    out
}

/// Checks whether `term` appears in `text` on clean alphanumeric boundaries (case-insensitive).
pub fn contains_whole_term(text: &str, term: &str) -> bool {
    let text_chars: Vec<char> = text.to_lowercase().chars().collect();
    let term_chars: Vec<char> = term.to_lowercase().chars().collect();
    contains_whole_term_chars(&text_chars, &term_chars)
}

/// Checks whether `term` appears in `text` on clean alphanumeric boundaries with exact character case.
pub fn contains_whole_term_case_sensitive(text: &str, term: &str) -> bool {
    let text_chars: Vec<char> = text.chars().collect();
    let term_chars: Vec<char> = term.chars().collect();
    contains_whole_term_chars(&text_chars, &term_chars)
}

fn contains_whole_term_chars(text_chars: &[char], term_chars: &[char]) -> bool {
    if term_chars.is_empty() || term_chars.len() > text_chars.len() {
        return false;
    }

    for i in 0..=(text_chars.len() - term_chars.len()) {
        if text_chars[i..i + term_chars.len()] == term_chars[..] {
            let left_ok = i == 0 || !text_chars[i - 1].is_alphanumeric();
            let right_idx = i + term_chars.len();
            let right_ok =
                right_idx == text_chars.len() || !text_chars[right_idx].is_alphanumeric();
            if left_ok && right_ok {
                return true;
            }
        }
    }
    false
}

/// Filter raw Wikipedia link titles into clean high-value curiosity concepts.
/// Links that actually appear in `summary_text` are strongly prioritized over alphabetical tail links!
pub fn filter_wiki_links(
    topic: &str,
    raw_links: &[String],
    summary_text: &str,
    limit: usize,
) -> Vec<(String, String)> {
    let topic_key = normalize_concept_key(topic);
    let mut seen = HashSet::new();
    seen.insert(topic_key);

    let mut scored: Vec<(i32, String, String)> = Vec::new();
    for link in raw_links {
        let Some(clean) = clean_concept_phrase(link) else {
            continue;
        };
        let key = normalize_concept_key(&clean);
        if !seen.insert(key) {
            continue;
        }
        let cat = infer_category(&clean);
        let mut score = 0i32;

        // Strongly prioritize links actually referenced in the article's lead summary (M3 fix!)
        if !summary_text.is_empty() && contains_whole_term(summary_text, &clean) {
            score += 12;
        } else if !summary_text.is_empty() {
            // Check Russian stem overlap with summary (e.g. link "Процессор" vs "процессора")
            let link_tokens = extract_content_tokens(&clean);
            let sum_tokens = extract_content_tokens(summary_text);
            if !link_tokens.is_empty()
                && link_tokens
                    .iter()
                    .all(|lt| sum_tokens.iter().any(|st| tokens_match(lt, st)))
            {
                score += 9;
            }
        }

        if cat != "concept" {
            score += 4;
        }
        if clean.split_whitespace().count() <= 2 {
            score += 2;
        }
        if KNOWN_TECH_TERMS
            .iter()
            .any(|(t, _, _)| normalize_concept_key(t) == normalize_concept_key(&clean))
        {
            score += 5;
        }
        scored.push((score, clean, cat.to_string()));
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.len().cmp(&b.1.len())));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, name, cat)| (name, cat))
        .collect()
}

/// Extract clean, meaningful content tokens from a Russian or English phrase/sentence.
/// Splits compound hyphenated/slashed forms like `IP-адреса` into both full token and parts.
pub(crate) fn extract_content_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for raw in text.split(|c: char| !c.is_alphanumeric() && c != '/' && c != '-') {
        let w = raw.trim_matches(|c: char| c == '-' || c == '/').to_lowercase();
        if w.is_empty() {
            continue;
        }
        if w.contains('-') || w.contains('/') {
            let mut pushed_part = false;
            for part in w.split(['-', '/']) {
                if is_meaningful_token(part) {
                    tokens.push(part.to_string());
                    pushed_part = true;
                }
            }
            if !pushed_part && is_meaningful_token(&w) {
                tokens.push(w);
            }
        } else if is_meaningful_token(&w) {
            tokens.push(w);
        }
    }
    tokens
}

fn is_meaningful_token(w: &str) -> bool {
    if w.is_empty() || STOP_WORDS.contains(&w) {
        return false;
    }
    let char_len = w.chars().count();
    let is_num = w.chars().all(|c| c.is_ascii_digit());
    char_len >= 3 || SHORT_TECH_WHITELIST.contains(&w) || is_num
}

pub(crate) fn tokens_match(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }

    // Check full-query technical dictionary mapping
    let a_en = ru_to_en_query(a).to_lowercase();
    let b_en = ru_to_en_query(b).to_lowercase();
    if a_en == b_en || a_en == b || a == b_en {
        return true;
    }

    // Check expanded RU <-> EN stem equivalents
    let a_eq = expand_ru_en_equivalents(a);
    let b_eq = expand_ru_en_equivalents(b);
    if a_eq.iter().any(|&e| e == b || b_eq.contains(&e)) || b_eq.contains(&a) {
        return true;
    }

    // Light Russian/English inflection stem matching for words >= 5 chars
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    if ac.len() >= 5 && bc.len() >= 5 {
        let prefix_len = ac.len().min(bc.len()).min(5);
        if ac[..prefix_len] == bc[..prefix_len] {
            return true;
        }
    }

    // Also match stems of expanded equivalents (e.g. "translate" vs "translates")
    for &eq in &a_eq {
        let ec: Vec<char> = eq.chars().collect();
        if ec.len() >= 5 && bc.len() >= 5 {
            let p = ec.len().min(bc.len()).min(5);
            if ec[..p] == bc[..p] {
                return true;
            }
        }
    }
    for &eq in &b_eq {
        let ec: Vec<char> = eq.chars().collect();
        if ec.len() >= 5 && ac.len() >= 5 {
            let p = ec.len().min(ac.len()).min(5);
            if ec[..p] == ac[..p] {
                return true;
            }
        }
    }

    false
}

/// Stricter direct predicate negation used during cross-source fact corroboration so a passing
/// preposition like `"without"` or `"no"` in an unrelated clause of a long academic abstract
/// does not falsely flip a true fact into a `f=0.14` contradiction!
fn has_direct_predicate_negation(text: &str) -> bool {
    let lower = format!(" {} ", text.to_lowercase());
    const DIRECT_NEG: &[&str] = &[
        " не является ",
        " не использует ",
        " не работает ",
        " не гарантирует ",
        " не обеспечивает ",
        " не относится ",
        " не входит ",
        " не состоит ",
        " никогда не ",
        " is not ",
        " are not ",
        " was not ",
        " were not ",
        " isn't ",
        " aren't ",
        " wasn't ",
        " weren't ",
        " does not ",
        " do not ",
        " doesn't ",
        " don't ",
        " cannot ",
        " can't ",
        " never ",
    ];
    DIRECT_NEG.iter().any(|m| lower.contains(m))
}

fn has_negation(text: &str) -> bool {
    let lower = format!(" {} ", text.to_lowercase());
    const NEG_MARKERS: &[&str] = &[
        " не ",
        " нет ",
        " никогда ",
        " невозможн",
        " отсутствует ",
        " без ",
        " отрицает ",
        " не является ",
        " не использует ",
        " не работает ",
        " не гарантирует ",
        " не обеспечивает ",
        " not ",
        " never ",
        " no ",
        " cannot ",
        " can't ",
        " doesn't ",
        " don't ",
        " isn't ",
        " aren't ",
        " wasn't ",
        " weren't ",
        " without ",
        " lacks ",
        " unable to ",
    ];
    NEG_MARKERS.iter().any(|m| lower.contains(m))
}

fn has_refutation_marker(text: &str) -> bool {
    let lower = text.to_lowercase();
    const REFUTATIONS: &[&str] = &[
        "миф",
        "заблужден",
        "ошибочн",
        "опроверг",
        "ложное",
        "ложная",
        "псевдонауч",
        "неверно",
        "не соответствует действительности",
        "myth",
        "misconception",
        "debunked",
        "refuted",
        "pseudoscien",
        "falsehood",
        "incorrect",
        "disproven",
        "scientifically false",
        "contrary to",
    ];
    REFUTATIONS.iter().any(|m| {
        if m.len() <= 5 && m.is_ascii() {
            contains_whole_term(&lower, m)
        } else {
            lower.contains(m)
        }
    })
}

/// Checks whether a word-boundary or prefix-stem (`foo*`) pattern appears in `text`.
/// NEVER matches inside an unrelated word (e.g. `"round"` NEVER matches `"groundwater"`!).
fn matches_boundary_pattern(text: &str, pattern: &str) -> bool {
    if let Some(stem) = pattern.strip_suffix('*') {
        let stem_lower = stem.to_lowercase();
        for raw in text.split(|c: char| !c.is_alphanumeric() && c != '-') {
            let w = raw.to_lowercase();
            if w.starts_with(&stem_lower) {
                return true;
            }
        }
        false
    } else {
        contains_whole_term(text, pattern)
    }
}

fn has_antonym_conflict(claim: &str, sentence: &str) -> bool {
    // Every pattern is either a whole-word match OR an explicit word-start stem (`stem*`).
    // Guarantees `"round"` NEVER matches `"groundwater"`, `"flat"` NEVER matches `"inflate"`, etc.!
    const OPPOSITIONS: &[(&[&str], &[&str])] = &[
        (
            &["плоск*", "flat"],
            &[
                "шарообраз*",
                "сферич*",
                "геоид*",
                "эллипсоид*",
                "кругл*",
                "spherical",
                "sphere",
                "oblate spheroid",
                "round",
            ],
        ),
        (
            &["надёжн*", "надежн*", "гарантир*", "reliable", "guaranteed"],
            &[
                "ненадёжн*",
                "ненадежн*",
                "без гарант*",
                "unreliable",
                "best-effort",
                "connectionless",
            ],
        ),
        (
            &["энергозависим*", "volatile"],
            &["энергонезависим*", "non-volatile", "nonvolatile"],
        ),
        (
            &["синхронн*", "synchronous"],
            &["асинхронн*", "asynchronous"],
        ),
        (&["проводн*", "wired"], &["беспроводн*", "wireless"]),
        (
            &["открытым текстом", "без шифрования", "unencrypted", "plaintext"],
            &["шифрован*", "зашифрован*", "encrypted", "tls", "cryptograph*"],
        ),
        (
            &["последовател*", "sequential"],
            &["параллельн*", "parallel"],
        ),
        (
            &["32-бит*", "32 бит*", "32-bit", "32 bit"],
            &["128-бит*", "128 бит*", "128-bit", "128 bit"],
        ),
        (&["быстр*", "fast"], &["медлен*", "slow"]),
        (&["истин*", "true"], &["ложн*", "false"]),
    ];

    for (group_a, group_b) in OPPOSITIONS {
        let c_a = group_a.iter().any(|p| matches_boundary_pattern(claim, p));
        let c_b = group_b.iter().any(|p| matches_boundary_pattern(claim, p));
        let s_a = group_a.iter().any(|p| matches_boundary_pattern(sentence, p));
        let s_b = group_b.iter().any(|p| matches_boundary_pattern(sentence, p));
        if (c_a && s_b && !s_a) || (c_b && s_a && !s_b) {
            return true;
        }
    }
    false
}

/// Strict cross-source corroboration/contradiction check for a structured fact `(subject, predicate, object)`.
/// REQUIRES at least 1 meaningful content token from `subject` AND at least 1 meaningful content token
/// from `object` (after RU↔EN expansion) to co-occur in the SAME sentence — eliminating subject-only
/// false positives such as corroborating `"GPU is a sensory illusion"` solely on `"GPU"`!
pub fn corroborate_fact_in_text(
    subject: &str,
    _predicate: RelationPredicate,
    object: &str,
    text: &str,
    fact_is_negated: bool,
) -> Option<(f64, String)> {
    let mut subj_tokens = extract_content_tokens(subject);
    let en_subj = ru_to_en_query(subject);
    for t in extract_content_tokens(&en_subj) {
        if !subj_tokens.contains(&t) {
            subj_tokens.push(t);
        }
    }

    let mut obj_tokens = extract_content_tokens(object);
    let en_obj = ru_to_en_query(object);
    for t in extract_content_tokens(&en_obj) {
        if !obj_tokens.contains(&t) {
            obj_tokens.push(t);
        }
    }

    if subj_tokens.is_empty() || obj_tokens.is_empty() {
        return None;
    }

    let synthetic_claim = if fact_is_negated {
        format!("{} not {}", subject, object)
    } else {
        format!("{} {}", subject, object)
    };

    let sentences = split_sentences(text);
    let mut best: Option<(usize, f64, String)> = None;

    for sent in &sentences {
        let sent_tokens = extract_content_tokens(sent);
        if sent_tokens.is_empty() {
            continue;
        }

        let subj_hits = subj_tokens
            .iter()
            .filter(|st| sent_tokens.iter().any(|wt| tokens_match(st, wt)))
            .count();
        let obj_hits = obj_tokens
            .iter()
            .filter(|ot| sent_tokens.iter().any(|wt| tokens_match(ot, wt)))
            .count();

        if subj_hits == 0 {
            continue;
        }

        let antonym = has_antonym_conflict(&synthetic_claim, sent);
        let refutation = has_refutation_marker(sent);

        // HARD C2 REQUIREMENT: never corroborate with 0 object tokens!
        if obj_hits == 0 && !antonym && !refutation {
            continue;
        }
        // Even with refutation alone (no antonym), require at least 1 object token so unrelated refutations don't fire
        if obj_hits == 0 && refutation && !antonym {
            continue;
        }

        let sent_neg = has_direct_predicate_negation(sent);
        let obj_ratio = obj_hits as f64 / obj_tokens.len().max(1) as f64;

        let freq = if refutation && obj_hits >= 1 {
            0.08
        } else if antonym {
            if fact_is_negated {
                0.84
            } else {
                0.10
            }
        } else if fact_is_negated != sent_neg {
            0.14
        } else {
            (0.82 + 0.10 * obj_ratio.min(1.0)).min(0.93)
        };

        let score = obj_hits * 20 + subj_hits * 5 + usize::from(antonym || refutation) * 12;
        if best.as_ref().map(|(bs, _, _)| score > *bs).unwrap_or(true) {
            best = Some((score, freq, truncate_chars(sent, 210)));
        }
    }

    best.map(|(_, f, ex)| (f, ex))
}

/// Evaluate whether a source passage corroborates (`f >= 0.75`) or contradicts (`f <= 0.25`) a free-form claim.
/// Enforces subject + object co-occurrence when the claim parses as a triple, or balanced multi-token
/// overlap across the claim so subject-only matches NEVER falsely corroborate an unsupported predicate!
pub fn evaluate_claim_against_text(claim: &str, text: &str) -> Option<(f64, String)> {
    // If claim cleanly decomposes into (subject, predicate, object), use strict subject+object co-occurrence!
    if let Some(triple) = parse_claim_triple(claim) {
        if let Some(hit) = corroborate_fact_in_text(
            &triple.subject,
            triple.predicate,
            &triple.object,
            text,
            triple.frequency < 0.5,
        ) {
            return Some(hit);
        }
        // Only fall through if the claim has rich additional tokens beyond the parsed short object
        let total_tokens = extract_content_tokens(claim).len();
        let triple_tokens =
            extract_content_tokens(&triple.subject).len() + extract_content_tokens(&triple.object).len();
        if total_tokens <= triple_tokens + 1 {
            return None;
        }
    }

    let claim_tokens = extract_content_tokens(claim);
    if claim_tokens.is_empty() {
        return None;
    }
    let claim_neg = has_negation(claim);

    let sentences = split_sentences(text);
    if sentences.is_empty() {
        return None;
    }

    let split_mid = (claim_tokens.len() / 2).max(1);
    let left_tokens = &claim_tokens[..split_mid];
    let right_tokens = &claim_tokens[split_mid..];

    let mut best_match: Option<(usize, f64, String)> = None;

    for sent in &sentences {
        let sent_tokens = extract_content_tokens(sent);
        if sent_tokens.is_empty() {
            continue;
        }

        let left_hits = left_tokens
            .iter()
            .filter(|ct| sent_tokens.iter().any(|st| tokens_match(ct, st)))
            .count();
        let right_hits = right_tokens
            .iter()
            .filter(|ct| sent_tokens.iter().any(|st| tokens_match(ct, st)))
            .count();
        let matched_count = left_hits + right_hits;

        let antonym = has_antonym_conflict(claim, sent);
        let refutation = has_refutation_marker(sent);

        if claim_tokens.len() >= 2 {
            // Require subject/left half to match, AND either predicate/right half OR an explicit antonym/refutation!
            if left_hits == 0 {
                continue;
            }
            if right_hits == 0 && !antonym && !(refutation && matched_count >= 1) {
                continue;
            }
        } else if matched_count == 0 {
            continue;
        }

        let sent_neg = has_negation(sent);
        let overlap_ratio = matched_count as f64 / claim_tokens.len() as f64;

        let freq = if refutation {
            0.08
        } else if antonym {
            if claim_neg {
                0.84
            } else {
                0.10
            }
        } else if claim_neg != sent_neg {
            0.14
        } else if overlap_ratio >= 0.45 || matched_count >= 3 {
            (0.82 + 0.10 * overlap_ratio).min(0.94)
        } else {
            continue;
        };

        let score = matched_count * 10 + usize::from(antonym || refutation) * 8;
        if best_match
            .as_ref()
            .map(|(best_score, _, _)| score > *best_score)
            .unwrap_or(true)
        {
            best_match = Some((score, freq, truncate_chars(sent, 210)));
        }
    }

    best_match.map(|(_, freq, excerpt)| (freq, excerpt))
}

/// Parse a user claim (RU or EN) into a structured `(subject, predicate, object, frequency)` triple when possible.
pub fn parse_claim_triple(claim: &str) -> Option<ExtractedFact> {
    let trimmed = claim.trim().trim_end_matches(['?', '.', '!']);
    if trimmed.is_empty() {
        return None;
    }

    let topics = extract_claim_topics(trimmed);
    let primary_topic = topics.first().cloned().unwrap_or_else(|| trimmed.to_string());
    let extracted = extract_facts_from_text(&primary_topic, infer_category(&primary_topic), trimmed);
    if let Some(first) = extracted.facts.into_iter().next() {
        return Some(first);
    }

    // Handle short nominal predicates like "Земля плоская", "TCP надёжный", "Earth flat"
    let stripped = strip_parentheticals(trimmed);
    let words: Vec<&str> = stripped.split_whitespace().collect();
    if words.len() == 2 {
        let subj = clean_concept_phrase(words[0])?;
        let obj = clean_concept_phrase(words[1])?;
        let freq = if has_negation(&stripped) { 0.12 } else { 0.90 };
        return Some(ExtractedFact {
            subject_category: infer_category(&subj).to_string(),
            object_category: infer_category(&obj).to_string(),
            subject: subj,
            predicate: RelationPredicate::IsA,
            object: obj,
            frequency: freq,
            excerpt: truncate_chars(trimmed, 200),
        });
    }
    if words.len() == 3 && words[1].eq_ignore_ascii_case("не") {
        let subj = clean_concept_phrase(words[0])?;
        let obj = clean_concept_phrase(words[2])?;
        return Some(ExtractedFact {
            subject_category: infer_category(&subj).to_string(),
            object_category: infer_category(&obj).to_string(),
            subject: subj,
            predicate: RelationPredicate::IsA,
            object: obj,
            frequency: 0.12,
            excerpt: truncate_chars(trimmed, 200),
        });
    }

    None
}

/// Extract up to 2 clean conceptual topics from a user claim for web verification,
/// strictly filtering verbs, stop-words, and functional words while preserving claim order.
pub fn extract_claim_topics(claim: &str) -> Vec<String> {
    let mut positioned: Vec<(usize, String)> = Vec::new();
    let mut seen = HashSet::new();

    // 1. Prioritize known technical terms present in the claim, preserving left-to-right order
    for &(term, _, exact_case) in KNOWN_TECH_TERMS {
        let hit = if exact_case {
            contains_whole_term_case_sensitive(claim, term)
        } else {
            contains_whole_term(claim, term)
        };
        if hit {
            let k = normalize_concept_key(term);
            if seen.insert(k) {
                let pos = find_case_insensitive(claim, term)
                    .map(|(s, _)| s)
                    .unwrap_or(usize::MAX);
                positioned.push((pos, term.to_string()));
            }
        }
    }
    positioned.sort_by_key(|(pos, _)| *pos);
    let mut topics: Vec<String> = positioned.into_iter().map(|(_, t)| t).collect();

    // 2. Fallback to clean nominal content words (verbs & stop-words are strictly filtered out!)
    for raw in claim.split(|c: char| !c.is_alphanumeric() && c != '/' && c != '-') {
        if topics.len() >= 2 {
            break;
        }
        let cleaned = raw.trim_matches(|c: char| c == '-' || c == '/');
        if let Some(phrase) = clean_concept_phrase(cleaned) {
            let k = normalize_concept_key(&phrase);
            if seen.insert(k) {
                topics.push(phrase);
            }
        }
    }

    topics.truncate(2);
    topics
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_russian_wikipedia_definition_and_composition() {
        let text = "Центральный процессор (ЦП; англ. central processing unit) — электронный блок, исполняющая машинные инструкции. Процессор состоит из АЛУ, кэш-памяти и регистров. Он работает поверх материнской платы и использует оперативную память.";
        let res = extract_facts_from_text("CPU", "hardware", text);

        assert!(!res.facts.is_empty(), "expected extracted facts");
        assert!(
            res.facts.iter().any(|f| f.predicate == RelationPredicate::IsA
                && f.subject == "CPU"
                && f.frequency > 0.8),
            "expected IsA definition for CPU, got {:?}",
            res.facts
        );
        assert!(
            res.facts
                .iter()
                .any(|f| f.predicate == RelationPredicate::PartOf && f.object == "CPU"),
            "expected PartOf components for CPU, got {:?}",
            res.facts
        );
        assert!(
            res.facts
                .iter()
                .any(|f| f.predicate == RelationPredicate::Uses),
            "expected Uses relation, got {:?}",
            res.facts
        );
    }

    #[test]
    fn extracts_long_ru_and_en_gpu_definitions_and_rejects_garbage_fragments() {
        let ru_gpu = "Графический процессор (GPU) — отдельное устройство персонального компьютера или игровой приставки, выполняющее графический рендеринг.";
        let ru_res = extract_facts_from_text("GPU", "hardware", ru_gpu);
        assert!(
            ru_res.facts.iter().any(|f| f.predicate == RelationPredicate::IsA
                && f.object == "отдельное устройство персонального компьютера"),
            "expected clean trimmed RU GPU definition, got {:?}",
            ru_res.facts
        );

        let en_gpu = "A graphics processing unit (GPU) is a specialized electronic circuit designed to accelerate computer graphics and image processing.";
        let en_res = extract_facts_from_text("GPU", "hardware", en_gpu);
        assert!(
            en_res.facts.iter().any(|f| f.predicate == RelationPredicate::IsA
                && f.object == "specialized electronic circuit"),
            "expected clean trimmed EN GPU definition, got {:?}",
            en_res.facts
        );

        // Garbage objects must be rejected
        assert!(clean_concept_phrase("people to").is_none());
        assert!(clean_concept_phrase("like rotating").is_none());
        assert!(clean_concept_phrase("specialized electronic circuit designed").is_none());
        assert!(clean_concept_phrase("such as memory").is_none());
    }

    #[test]
    fn c2_never_corroborates_on_subject_tokens_alone() {
        let wiki_gpu = "A graphics processing unit (GPU) is a specialized electronic circuit designed to manipulate memory and accelerate image output.";
        // Subject ("GPU" / "graphics processing unit") matches 3 tokens, object ("sensory illusion") matches 0 -> MUST be None!
        let bad = corroborate_fact_in_text(
            "GPU",
            RelationPredicate::IsA,
            "sensory illusion",
            wiki_gpu,
            false,
        );
        assert!(
            bad.is_none(),
            "subject-only match must NOT corroborate 'GPU is a sensory illusion', got {:?}",
            bad
        );
        let bad_claim = evaluate_claim_against_text("GPU is a sensory illusion", wiki_gpu);
        assert!(
            bad_claim.is_none(),
            "evaluate_claim_against_text must NOT corroborate 'GPU is a sensory illusion', got {:?}",
            bad_claim
        );

        // Genuine object overlap MUST still corroborate cleanly
        let good = corroborate_fact_in_text(
            "GPU",
            RelationPredicate::IsA,
            "specialized electronic circuit",
            wiki_gpu,
            false,
        );
        assert!(
            good.as_ref().map(|(f, _)| *f >= 0.80).unwrap_or(false),
            "expected real corroboration when subject+object co-occur, got {:?}",
            good
        );
    }

    #[test]
    fn extracts_english_technical_patterns() {
        let text = "Domain Name System (DNS) is a hierarchical and distributed naming system for computers connected to the Internet. DNS runs on UDP and uses TCP for zone transfers. It translates domain names to IPv4 addresses.";
        let res = extract_facts_from_text("DNS", "protocol", text);

        assert!(
            res.facts.iter().any(|f| f.predicate == RelationPredicate::IsA),
            "expected IsA fact: {:?}",
            res.facts
        );
        assert!(
            res.facts
                .iter()
                .any(|f| f.predicate == RelationPredicate::RunsOn && f.object == "UDP"),
            "expected DNS RunsOn UDP: {:?}",
            res.facts
        );
        assert!(
            res.facts
                .iter()
                .any(|f| f.predicate == RelationPredicate::Uses && f.object == "TCP"),
            "expected DNS Uses TCP: {:?}",
            res.facts
        );
        assert!(
            res.linked_concepts.iter().any(|(c, _)| c == "IPv4"),
            "expected IPv4 in linked concepts: {:?}",
            res.linked_concepts
        );
    }

    #[test]
    fn c4_filters_russian_verbs_and_fixes_groundwater_round_bug() {
        // Russian verbs must NOT survive clean_concept_phrase or extract_claim_topics
        assert!(clean_concept_phrase("используется").is_none());
        assert!(clean_concept_phrase("предназначена").is_none());
        assert!(clean_concept_phrase("преобразования").is_none());
        let topics = extract_claim_topics(
            "DNS используется для преобразования доменных имён в IP-адреса",
        );
        assert!(
            !topics.iter().any(|t| t.eq_ignore_ascii_case("используется")),
            "verb 'используется' must never be queued as a topic: {:?}",
            topics
        );
        assert_eq!(topics.first().map(|s| s.as_str()), Some("DNS"));

        // "groundwater" must NOT trigger the "round" antonym against "flat"
        let groundwater_text =
            "Earth contains vast reserves of groundwater beneath continental crust.";
        assert!(
            !has_antonym_conflict("Earth is flat", groundwater_text),
            "'round' must NOT match substring inside 'groundwater'"
        );
        assert!(has_antonym_conflict(
            "Earth is flat",
            "Earth is round and roughly spherical."
        ));

        // Cross-lingual RU claim vs EN Wikipedia sentence should corroborate via RU<->EN stems!
        let en_dns = "The Domain Name System (DNS) translates domain names to IP addresses.";
        let eval = evaluate_claim_against_text(
            "DNS используется для преобразования доменных имён в IP-адреса",
            en_dns,
        );
        assert!(
            eval.as_ref().map(|(f, _)| *f >= 0.80).unwrap_or(false),
            "expected cross-lingual corroboration for RU DNS claim vs EN text, got {:?}",
            eval
        );
    }

    #[test]
    fn c5_utf8_case_folding_characters_never_panic() {
        // Turkish 'İ' (U+0130 -> 2 chars lowercase), Kelvin 'K' (U+212A -> 'k'), Sharp S 'ẞ' (U+1E9E -> 'ß')
        let nasty = "İstanbul Kelvin ẞ — это специальный тест. Kernel is a core system for İstanbul and ẞ.";
        let hit = find_case_insensitive(nasty, " — это ");
        assert!(hit.is_some());
        let (s, e) = hit.unwrap();
        assert_eq!(&nasty[s..e], " — это ");

        // Must never panic when running full extraction on multi-byte case-expanding text
        let res = extract_facts_from_text("İstanbul", "concept", nasty);
        assert!(!res.facts.is_empty());
    }

    #[test]
    fn m2_prevents_substring_category_and_lowercase_acronym_false_positives() {
        // "framework" contains "ram" as substring — MUST NOT be categorized as "hardware"!
        assert_ne!(infer_category("framework"), "hardware");
        assert_ne!(infer_category("program"), "hardware");
        assert_ne!(infer_category("parameter"), "hardware");
        assert_eq!(infer_category("RAM"), "hardware");

        // Ordinary lowercase word "rest" in CPU text MUST NOT link CPU to "REST"!
        let cpu_prose =
            "The CPU coordinates the rest of the computer hardware and executes instructions.";
        let res = extract_facts_from_text("CPU", "hardware", cpu_prose);
        assert!(
            !res.linked_concepts.iter().any(|(c, _)| c == "REST"),
            "lowercase 'rest' must NOT emit concept 'REST': {:?}",
            res.linked_concepts
        );

        // Actual uppercase "REST" API mention MUST still be detected!
        let api_prose = "HTTP is widely used to build REST web services.";
        let res_api = extract_facts_from_text("HTTP", "protocol", api_prose);
        assert!(
            res_api.linked_concepts.iter().any(|(c, _)| c == "REST"),
            "uppercase 'REST' should still be detected: {:?}",
            res_api.linked_concepts
        );
    }

    #[test]
    fn filters_stop_words_dates_and_wiki_meta() {
        assert!(clean_concept_phrase("и").is_none());
        assert!(clean_concept_phrase("the").is_none());
        assert!(clean_concept_phrase("2024").is_none());
        assert!(clean_concept_phrase("12 мая 2021").is_none());
        assert!(clean_concept_phrase("Категория:Компьютеры").is_none());
        assert!(clean_concept_phrase("List of TCP ports").is_none());
        assert_eq!(clean_concept_phrase("«TCP/IP»").as_deref(), Some("TCP/IP"));
        assert_eq!(clean_concept_phrase("the DNS").as_deref(), Some("DNS"));
    }

    #[test]
    fn detects_corroboration_and_contradiction_ru_and_en() {
        let wiki_dns = "DNS работает поверх протокола UDP для быстрых запросов и использует TCP при передаче зон.";
        let eval_ok = evaluate_claim_against_text("DNS работает поверх UDP", wiki_dns);
        assert!(
            eval_ok.as_ref().map(|(f, _)| *f > 0.75).unwrap_or(false),
            "expected corroboration, got {:?}",
            eval_ok
        );

        let eval_neg = evaluate_claim_against_text("DNS не работает поверх UDP", wiki_dns);
        assert!(
            eval_neg.as_ref().map(|(f, _)| *f < 0.25).unwrap_or(false),
            "expected negation contradiction, got {:?}",
            eval_neg
        );

        let wiki_earth = "Земля имеет шарообразную форму геоида. Представление о плоской Земле является опровергнутым мифом.";
        let eval_flat = evaluate_claim_against_text("Земля плоская", wiki_earth);
        assert!(
            eval_flat.as_ref().map(|(f, _)| *f < 0.25).unwrap_or(false),
            "expected refutation of flat earth, got {:?}",
            eval_flat
        );

        let wiki_ipv4 = "IPv4 uses 32-bit addresses which limits the address space to 4294967296 unique addresses.";
        let eval_bits = evaluate_claim_against_text("IPv4 uses 128-bit addresses", wiki_ipv4);
        assert!(
            eval_bits.as_ref().map(|(f, _)| *f < 0.25).unwrap_or(false),
            "expected bit-width contradiction, got {:?}",
            eval_bits
        );
    }

    #[test]
    fn parses_short_and_structured_claims() {
        let flat = parse_claim_triple("Земля плоская").expect("should parse 2-word claim");
        assert_eq!(flat.subject, "Земля");
        assert_eq!(flat.predicate, RelationPredicate::IsA);
        assert_eq!(flat.object, "плоская");
        assert!(flat.frequency > 0.8);

        let dns = parse_claim_triple("DNS работает поверх UDP").expect("should parse RunsOn claim");
        assert_eq!(dns.subject, "DNS");
        assert_eq!(dns.predicate, RelationPredicate::RunsOn);
        assert_eq!(dns.object, "UDP");
    }

    #[test]
    fn filters_wiki_links_prioritizing_summary_mentions() {
        let summary = "DNS использует протокол UDP и маршрутизацию пакетов по IPv4.";
        let raw = vec![
            "2023".to_string(),
            "Категория:Сети".to_string(),
            "Список протоколов".to_string(),
            "DNS".to_string(),
            "Абсолютная величина".to_string(), // alphabetical early, NOT in summary
            "UDP".to_string(),                 // mentioned in summary!
            "IPv4".to_string(),                // mentioned in summary!
            "Маршрутизация".to_string(),       // stem mentioned in summary!
        ];
        let filtered = filter_wiki_links("DNS", &raw, summary, 3);
        assert_eq!(filtered.len(), 3);
        assert!(
            !filtered.iter().any(|(n, _)| n == "Абсолютная величина"),
            "summary-mentioned links must outrank alphabetical unrelated links: {:?}",
            filtered
        );
    }

    #[test]
    fn mark3_rejects_calendar_year_chronicle_titles_while_keeping_versioned_tech() {
        assert!(clean_concept_phrase("1949 год в науке").is_none());
        assert!(clean_concept_phrase("2005 год в информационных технологиях").is_none());
        assert!(clean_concept_phrase("1998 in computing").is_none());
        assert!(clean_concept_phrase("2000s in technology").is_none());
        assert!(clean_concept_phrase("1995 год").is_none());
        assert!(clean_concept_phrase("XXI век").is_none());

        // Real versioned technical terms MUST stay intact!
        assert_eq!(clean_concept_phrase("HTTP/3").as_deref(), Some("HTTP/3"));
        assert_eq!(clean_concept_phrase("TLS 1.3").as_deref(), Some("TLS 1.3"));
        assert_eq!(clean_concept_phrase("IPv6").as_deref(), Some("IPv6"));
        assert_eq!(clean_concept_phrase("SHA-256").as_deref(), Some("SHA-256"));
    }

    #[test]
    fn mark3_deep_mediawiki_extract_reads_sections_and_stops_at_references() {
        let article = "\
QUIC — транспортный сетевой протокол, разработанный компанией Google.
== Архитектура ==
QUIC работает поверх UDP и использует TLS для шифрования каждого пакета.
Он обеспечивает мультиплексирование потоков без блокировки начала очереди.
=== Применение ===
HTTP/3 работает поверх QUIC.
== Примечания ==
Примечания — это список ссылок на внешние источники.";

        let res = extract_facts_from_text("QUIC", "protocol", article);
        assert!(res
            .facts
            .iter()
            .any(|f| f.predicate == RelationPredicate::RunsOn && f.object == "UDP"));
        assert!(res
            .facts
            .iter()
            .any(|f| f.predicate == RelationPredicate::Uses && f.object == "TLS"));
        assert!(
            !res.facts
                .iter()
                .any(|f| f.subject.to_lowercase().contains("примечания")),
            "must stop before references section: {:?}",
            res.facts
        );
    }

    #[test]
    fn mark3_m2_strips_combining_stress_marks_and_classifies_neural_networks_as_ai() {
        // Russian Wikipedia combining acute accent U+0301 ("Нейро\u{0301}нная сеть")
        let stressed = "Нейро\u{0301}нная сеть";
        assert_eq!(
            clean_concept_phrase(stressed).as_deref(),
            Some("Нейронная сеть")
        );
        assert_eq!(infer_category("Нейронная сеть"), "ai");
        assert_eq!(infer_category(stressed), "ai");
        assert_eq!(infer_category("Artificial neural network"), "ai");
        assert_eq!(infer_category("Машинное обучение"), "ai");
        assert_eq!(infer_category("Transformer"), "ai");

        // Precomposed Russian 'ё' and 'й' must remain untouched, while combining U+0301 is stripped
        let extract = clean_mediawiki_extract("Нейро\u{0301}нная сеть — математическая модель, а также ёж и йод.");
        assert_eq!(extract, "Нейронная сеть — математическая модель, а также ёж и йод.");

        // Real computer networks must still classify as "network"
        assert_eq!(infer_category("Компьютерная сеть"), "network");
    }
}
