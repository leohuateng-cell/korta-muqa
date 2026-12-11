//! Pure-Rust Model Context Protocol (MCP) JSON-RPC 2.0 protocol definitions and tool schemas.

use serde::Serialize;
use serde_json::{json, Value};

pub const SERVER_NAME: &str = "korta-muqa";
pub const SERVER_VERSION: &str = "1.0.0";
pub const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

pub const ERR_PARSE_ERROR: i64 = -32700;
pub const ERR_INVALID_REQUEST: i64 = -32600;
pub const ERR_METHOD_NOT_FOUND: i64 = -32601;
pub const ERR_INVALID_PARAMS: i64 = -32602;

/// Negotiate supported MCP protocol version, echoing `"2024-11-05"` or `"2025-03-26"`,
/// and defaulting cleanly to `"2024-11-05"`.
pub fn negotiate_protocol_version(params: Option<&Value>) -> &'static str {
    let requested = params
        .and_then(|p| p.get("protocolVersion"))
        .and_then(Value::as_str);
    match requested {
        Some("2025-03-26") => "2025-03-26",
        Some("2024-11-05") => "2024-11-05",
        _ => DEFAULT_PROTOCOL_VERSION,
    }
}

/// Standard MCP `initialize` result payload.
pub fn initialize_result(protocol_version: &str) -> Value {
    json!({
        "protocolVersion": protocol_version,
        "capabilities": {
            "tools": {
                "listChanged": false
            }
        },
        "serverInfo": {
            "name": SERVER_NAME,
            "version": SERVER_VERSION
        }
    })
}

/// Complete MCP `tools/list` schema manifest for all 7 KORTA-MUQA tools.
pub fn tools_list_result() -> Value {
    json!({
        "tools": [
            {
                "name": "muqa_remember",
                "description": "Remember a fact, rule, user preference, or project decision into KORTA-MUQA's persistent 4096-bit HDC + NARS truth-checked memory with automatic contradiction detection. Provide either structured `subject` + `object` (plus optional `predicate`) OR free-form `text`.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "text": {
                            "type": "string",
                            "description": "Free-form statement, rule, preference, or note to parse and store into persistent memory (used when `subject` and `object` are omitted)."
                        },
                        "subject": {
                            "type": "string",
                            "description": "Structured subject concept (e.g. 'AuthService', 'User', 'PostgreSQL')."
                        },
                        "predicate": {
                            "type": "string",
                            "description": "Semantic relation predicate: IsA, PartOf, Uses, Causes, ConnectsTo, RunsOn, MeasuredAs, RelatedTo, or Contradicts (defaults to RelatedTo)."
                        },
                        "object": {
                            "type": "string",
                            "description": "Structured object concept or value (e.g. 'JWT', 'Rust', 'Port 5432')."
                        },
                        "category": {
                            "type": "string",
                            "description": "Optional domain category (e.g. 'software', 'architecture', 'preference', 'protocol', 'ai')."
                        },
                        "scope": {
                            "type": "string",
                            "description": "Optional project or session scope namespace (e.g. 'project:payments', 'global')."
                        },
                        "source": {
                            "type": "string",
                            "description": "Optional provenance identifier (e.g. 'agent://claude-code', 'user://chat', 'doc://adr-012')."
                        },
                        "confidence": {
                            "type": "number",
                            "minimum": 0.05,
                            "maximum": 0.99,
                            "description": "Optional NARS confidence in [0.05, 0.99] (default ~0.78)."
                        },
                        "negated": {
                            "type": "boolean",
                            "description": "Set true to assert the negation of the fact (frequency ~0.10) to record refutations or detect contradictions."
                        }
                    },
                    "additionalProperties": false
                }
            },
            {
                "name": "muqa_recall",
                "description": "Recall relevant memories, verified NARS proof chains, 4096-bit HDC associative neighbors, and unresolved contradiction warnings in <5 ms.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "query": {
                            "type": "string",
                            "description": "Concept, question, or natural-language search query."
                        },
                        "scope": {
                            "type": "string",
                            "description": "Optional scope filter (e.g. 'project:payments')."
                        },
                        "limit": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 50,
                            "description": "Maximum number of memory hits to return (default 10)."
                        }
                    },
                    "required": ["query"],
                    "additionalProperties": false
                }
            },
            {
                "name": "muqa_check_truth",
                "description": "Verify any claim or AI output against persistent NARS memory (and optionally independent open-web sources when `verify_web: true`) to catch hallucinations and contradictions.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "claim": {
                            "type": "string",
                            "description": "Factual claim or statement to verify."
                        },
                        "verify_web": {
                            "type": "boolean",
                            "description": "When true, also cross-checks independent public open-web sources (Wikipedia RU/EN, Wikidata, OpenAlex, IETF RFC, arXiv)."
                        }
                    },
                    "required": ["claim"],
                    "additionalProperties": false
                }
            },
            {
                "name": "muqa_contradictions",
                "description": "List all unresolved contradictions and contested conflicts detected across persistent agent memory.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "limit": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 100,
                            "description": "Maximum number of contested relations to return (default 20)."
                        }
                    },
                    "additionalProperties": false
                }
            },
            {
                "name": "muqa_dream",
                "description": "Run an offline Dream Cycle memory consolidation pass: prunes weak noise, strengthens verified links, runs NARS syllogistic deduction & induction, and discovers cross-domain 4096-bit HDC analogies.",
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            },
            {
                "name": "muqa_digest",
                "description": "Return a structured human-readable summary of all stored memories, semantic domains, self-deduced NARS conclusions, emergent insights, and source trust rankings.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "mission": {
                            "type": "string",
                            "description": "Optional active mission or focus context to highlight in the digest."
                        }
                    },
                    "additionalProperties": false
                }
            },
            {
                "name": "muqa_forget",
                "description": "Delete an outdated or unwanted concept and its incident relations from persistent memory.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "concept": {
                            "type": "string",
                            "description": "Concept display name or canonical key to remove from memory."
                        }
                    },
                    "required": ["concept"],
                    "additionalProperties": false
                }
            }
        ]
    })
}

/// Wrap a serializable tool output into standard MCP `tools/call` text content (`isError: false`).
pub fn tool_ok_json<T: Serialize>(payload: &T) -> Value {
    let text = serde_json::to_string_pretty(payload).unwrap_or_else(|_| "{}".to_string());
    json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ],
        "isError": false
    })
}

/// Wrap an error message into standard MCP `tools/call` error content (`isError: true`).
pub fn tool_error(message: impl Into<String>) -> Value {
    json!({
        "content": [
            {
                "type": "text",
                "text": message.into()
            }
        ],
        "isError": true
    })
}

/// Build a newline-safe single-line JSON-RPC 2.0 success response.
pub fn jsonrpc_result(id: Value, result: Value) -> String {
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    }))
    .unwrap_or_else(|_| r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"Serialization error"}}"#.to_string())
}

/// Build a newline-safe single-line JSON-RPC 2.0 error response.
pub fn jsonrpc_error(id: Value, code: i64, message: &str) -> String {
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    }))
    .unwrap_or_else(|_| r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"Serialization error"}}"#.to_string())
}
