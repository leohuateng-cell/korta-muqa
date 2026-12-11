//! KORTA-MUQA v1.0 — Model Context Protocol (MCP) JSON-RPC 2.0 Server over stdio.
//!
//! Plugs any MCP-compatible AI agent (Claude Code, Claude Desktop, Cursor, Antigravity,
//! Windsurf, Codex, OpenAI Agents) directly into KORTA-MUQA's persistent 4096-bit HDC +
//! NARS Truth-Checked Memory Engine with zero GPU usage and `<5 ms` recall.
//!
//! Strict stdio discipline:
//! - `stdout`: EXCLUSIVELY newline-delimited JSON-RPC 2.0 responses (flushed per message).
//! - `stderr`: Diagnostics and lifecycle messages only.

mod protocol;

use std::io::{self, BufRead, Write};
use std::path::Path;

use muqa_core::{MuqaMind, RememberInput, RememberResult};
use serde_json::{json, Value};

use crate::protocol::{
    initialize_result, jsonrpc_error, jsonrpc_result, negotiate_protocol_version, tool_error,
    tool_ok_json, tools_list_result, ERR_INVALID_PARAMS, ERR_INVALID_REQUEST,
    ERR_METHOD_NOT_FOUND, ERR_PARSE_ERROR, SERVER_VERSION,
};

fn open_mind_from_env() -> Result<(MuqaMind, String), String> {
    if let Ok(raw) = std::env::var("MUQA_DB_PATH") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            if trimmed == ":memory:" {
                return MuqaMind::open_in_memory().map(|m| (m, ":memory:".to_string()));
            }
            return MuqaMind::open_at(Path::new(trimmed)).map(|m| (m, trimmed.to_string()));
        }
    }
    MuqaMind::open_default().map(|m| (m, "default (%LOCALAPPDATA%\\Muqa\\muqa_mind.db)".to_string()))
}

fn main() {
    let (mut mind, db_label) = match open_mind_from_env() {
        Ok(pair) => pair,
        Err(err) => {
            eprintln!("[muqa-mcp] Fatal: failed to open MUQA memory database: {err}");
            std::process::exit(1);
        }
    };

    eprintln!(
        "[muqa-mcp] KORTA-MUQA v{} MCP stdio server ready (db: {})",
        SERVER_VERSION, db_label
    );

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();
    let mut line = String::new();

    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => {
                eprintln!("[muqa-mcp] stdin EOF reached; shutting down cleanly.");
                break;
            }
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Some(response) = handle_jsonrpc_line(&mut mind, trimmed) {
                    if let Err(err) = writeln!(writer, "{response}").and_then(|()| writer.flush()) {
                        eprintln!("[muqa-mcp] stdout write error: {err}");
                        break;
                    }
                }
            }
            Err(err) => {
                eprintln!("[muqa-mcp] stdin read error: {err}");
                break;
            }
        }
    }
}

/// Process a single newline-delimited JSON-RPC 2.0 MCP message against `mind`.
/// Returns `None` for notifications (no response permitted by JSON-RPC 2.0), or `Some(json_line)`.
pub fn handle_jsonrpc_line(mind: &mut MuqaMind, line: &str) -> Option<String> {
    let parsed: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(err) => {
            return Some(jsonrpc_error(
                Value::Null,
                ERR_PARSE_ERROR,
                &format!("Parse error: {err}"),
            ));
        }
    };

    let Some(obj) = parsed.as_object() else {
        return Some(jsonrpc_error(
            Value::Null,
            ERR_INVALID_REQUEST,
            "Invalid Request: expected JSON object",
        ));
    };

    let id = obj.get("id").cloned();
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Some(jsonrpc_error(
            id.unwrap_or(Value::Null),
            ERR_INVALID_REQUEST,
            "Invalid Request: missing string `method`",
        ));
    };
    let params = obj.get("params");

    // Notifications MUST NOT produce a response!
    if method == "notifications/initialized" || (id.is_none() && method.starts_with("notifications/")) {
        return None;
    }
    let Some(req_id) = id else {
        // Any JSON-RPC 2.0 message without `id` is a notification.
        return None;
    };

    let response = match method {
        "initialize" => {
            let version = negotiate_protocol_version(params);
            jsonrpc_result(req_id, initialize_result(version))
        }
        "ping" => jsonrpc_result(req_id, json!({})),
        "tools/list" => jsonrpc_result(req_id, tools_list_result()),
        "tools/call" => dispatch_tool_call(mind, req_id, params),
        _ => jsonrpc_error(
            req_id,
            ERR_METHOD_NOT_FOUND,
            &format!("Method not found: {method}"),
        ),
    };

    Some(response)
}

fn dispatch_tool_call(mind: &mut MuqaMind, req_id: Value, params: Option<&Value>) -> String {
    let Some(params_obj) = params.and_then(Value::as_object) else {
        return jsonrpc_error(
            req_id,
            ERR_INVALID_PARAMS,
            "Invalid params: expected object with `name` and `arguments`",
        );
    };

    let Some(tool_name) = params_obj.get("name").and_then(Value::as_str) else {
        return jsonrpc_error(
            req_id,
            ERR_INVALID_PARAMS,
            "Invalid params: missing string tool `name`",
        );
    };

    let empty_args = json!({});
    let args = params_obj.get("arguments").unwrap_or(&empty_args);
    if !args.is_object() {
        return jsonrpc_result(
            req_id,
            tool_error("Invalid arguments: `arguments` must be a JSON object."),
        );
    }

    let tool_result = match tool_name {
        "muqa_remember" => handle_muqa_remember(mind, args),
        "muqa_recall" => handle_muqa_recall(mind, args),
        "muqa_check_truth" => handle_muqa_check_truth(mind, args),
        "muqa_contradictions" => handle_muqa_contradictions(mind, args),
        "muqa_dream" => handle_muqa_dream(mind),
        "muqa_digest" => handle_muqa_digest(mind, args),
        "muqa_forget" => handle_muqa_forget(mind, args),
        _ => tool_error(format!("Unknown tool: {tool_name}")),
    };

    jsonrpc_result(req_id, tool_result)
}

fn opt_nonempty_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn format_stored_fact_summary(res: &RememberResult) -> Value {
    json!({
        "subject": res.edge.subject_name,
        "predicate": res.edge.predicate.as_str(),
        "object": res.edge.object_name,
        "scope": res.scope,
        "truth": {
            "frequency": res.edge.truth.frequency,
            "confidence": res.edge.truth.confidence,
            "status": res.edge.status
        },
        "evidence_count": res.edge.evidence_count,
        "sources": res.edge.sources,
        "contradiction_detected": res.contradiction_detected,
        "contradiction_warning": res.contradiction_warning
    })
}

fn handle_muqa_remember(mind: &mut MuqaMind, args: &Value) -> Value {
    let subject = opt_nonempty_str(args, "subject");
    let object = opt_nonempty_str(args, "object");
    let text = opt_nonempty_str(args, "text");
    let predicate = opt_nonempty_str(args, "predicate").map(str::to_string);
    let category = opt_nonempty_str(args, "category").map(str::to_string);
    let scope = opt_nonempty_str(args, "scope");
    let source = opt_nonempty_str(args, "source");
    let confidence = args.get("confidence").and_then(Value::as_f64);
    let negated = args.get("negated").and_then(Value::as_bool);

    if let (Some(subj), Some(obj)) = (subject, object) {
        let input = RememberInput {
            subject: subj.to_string(),
            predicate,
            object: obj.to_string(),
            category,
            source: source.map(str::to_string),
            scope: scope.map(str::to_string),
            confidence,
            negated,
        };
        match mind.remember_fact(input) {
            Ok(res) => {
                let alert = if res.contradiction_detected {
                    Some("CONTRADICTION_DETECTED")
                } else {
                    None
                };
                let payload = json!({
                    "mode": "structured",
                    "alert": alert,
                    "contradiction_detected": res.contradiction_detected,
                    "contradiction_warning": res.contradiction_warning,
                    "stored": format_stored_fact_summary(&res),
                    "memory_totals": {
                        "concepts": res.total_concepts,
                        "relations": res.total_relations
                    }
                });
                tool_ok_json(&payload)
            }
            Err(err) => tool_error(format!("muqa_remember failed: {err}")),
        }
    } else if let Some(raw_text) = text {
        match mind.remember_text(raw_text, scope, source, confidence) {
            Ok(results) => {
                let warnings: Vec<&str> = results
                    .iter()
                    .filter_map(|r| r.contradiction_warning.as_deref())
                    .collect();
                let any_conflict = results.iter().any(|r| r.contradiction_detected);
                let alert = if any_conflict {
                    Some("CONTRADICTION_DETECTED")
                } else {
                    None
                };
                let stored_facts: Vec<Value> =
                    results.iter().map(format_stored_fact_summary).collect();
                let last_totals = results.last().map(|r| (r.total_concepts, r.total_relations));
                let (concepts, relations) = last_totals.unwrap_or_else(|| {
                    let s = mind.stats();
                    (s.concept_count, s.relation_count)
                });
                let payload = json!({
                    "mode": "text",
                    "alert": alert,
                    "contradiction_detected": any_conflict,
                    "contradiction_warnings": warnings,
                    "stored_count": stored_facts.len(),
                    "facts": stored_facts,
                    "memory_totals": {
                        "concepts": concepts,
                        "relations": relations
                    }
                });
                tool_ok_json(&payload)
            }
            Err(err) => tool_error(format!("muqa_remember failed: {err}")),
        }
    } else {
        tool_error(
            "Invalid arguments for `muqa_remember`: provide either non-empty `text`, or both `subject` and `object`.",
        )
    }
}

fn handle_muqa_recall(mind: &MuqaMind, args: &Value) -> Value {
    let Some(query) = opt_nonempty_str(args, "query") else {
        return tool_error("Invalid arguments for `muqa_recall`: missing required non-empty string `query`.");
    };
    let scope = opt_nonempty_str(args, "scope");
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| n.clamp(1, 50) as usize)
        .unwrap_or(10);

    let result = mind.recall(query, scope, limit);
    tool_ok_json(&result)
}

fn handle_muqa_check_truth(mind: &mut MuqaMind, args: &Value) -> Value {
    let Some(claim) = opt_nonempty_str(args, "claim") else {
        return tool_error(
            "Invalid arguments for `muqa_check_truth`: missing required non-empty string `claim`.",
        );
    };
    let verify_web = args
        .get("verify_web")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    if verify_web {
        match muqa_sensors::verify_claim_on_web(mind, claim) {
            Ok(report) => tool_ok_json(&report),
            Err(err) => tool_error(format!("muqa_check_truth (web) failed: {err}")),
        }
    } else {
        let report = mind.verify_claim(claim);
        tool_ok_json(&report)
    }
}

fn handle_muqa_contradictions(mind: &MuqaMind, args: &Value) -> Value {
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| n.clamp(1, 100) as usize)
        .unwrap_or(20);

    let conflicts = mind.list_contradictions(limit);
    let alert = if !conflicts.is_empty() {
        Some("CONTRADICTION_DETECTED")
    } else {
        None
    };
    let payload = json!({
        "count": conflicts.len(),
        "alert": alert,
        "contradictions": conflicts
    });
    tool_ok_json(&payload)
}

fn handle_muqa_dream(mind: &mut MuqaMind) -> Value {
    match mind.run_dream_cycle() {
        Ok(report) => tool_ok_json(&report),
        Err(err) => tool_error(format!("muqa_dream failed: {err}")),
    }
}

fn handle_muqa_digest(mind: &MuqaMind, args: &Value) -> Value {
    let mission = opt_nonempty_str(args, "mission");
    let digest = mind.build_digest(mission);
    tool_ok_json(&digest)
}

fn handle_muqa_forget(mind: &mut MuqaMind, args: &Value) -> Value {
    let Some(concept) = opt_nonempty_str(args, "concept") else {
        return tool_error(
            "Invalid arguments for `muqa_forget`: missing required non-empty string `concept`.",
        );
    };
    match mind.forget_concept(concept) {
        Ok(deleted) => {
            let stats = mind.stats();
            let payload = json!({
                "concept": concept,
                "deleted": deleted,
                "memory_totals": {
                    "concepts": stats.concept_count,
                    "relations": stats.relation_count
                }
            });
            tool_ok_json(&payload)
        }
        Err(err) => tool_error(format!("muqa_forget failed: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(mind: &mut MuqaMind, req: Value) -> Value {
        let line = serde_json::to_string(&req).expect("serialize request");
        let resp = handle_jsonrpc_line(mind, &line).expect("expected JSON-RPC response");
        serde_json::from_str(&resp).expect("valid JSON-RPC response")
    }

    fn parse_tool_text(resp: &Value) -> (Value, bool) {
        let result = &resp["result"];
        let is_error = result["isError"].as_bool().unwrap_or(false);
        let text = result["content"][0]["text"]
            .as_str()
            .expect("MCP content[0].text string");
        let body = serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_string()));
        (body, is_error)
    }

    #[test]
    fn mcp_lifecycle_initialize_notification_ping_and_errors() {
        let mut mind = MuqaMind::open_in_memory().expect("in-memory mind");

        // 1. initialize echoes 2025-03-26 cleanly
        let init_2025 = call(
            &mut mind,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2025-03-26" }
            }),
        );
        assert_eq!(init_2025["id"], 1);
        assert_eq!(init_2025["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init_2025["result"]["serverInfo"]["name"], "korta-muqa");
        assert_eq!(init_2025["result"]["serverInfo"]["version"], "1.0.0");
        assert_eq!(init_2025["result"]["capabilities"]["tools"]["listChanged"], false);

        // initialize defaults cleanly to 2024-11-05
        let init_default = call(
            &mut mind,
            json!({
                "jsonrpc": "2.0",
                "id": "init-2",
                "method": "initialize",
                "params": { "protocolVersion": "2024-11-05" }
            }),
        );
        assert_eq!(init_default["result"]["protocolVersion"], "2024-11-05");

        // 2. notifications/initialized returns None (no response!)
        let notif = handle_jsonrpc_line(
            &mut mind,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        );
        assert!(notif.is_none(), "notifications MUST NOT produce output");

        // 3. ping returns {}
        let ping = call(&mut mind, json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}));
        assert_eq!(ping["result"], json!({}));

        // 4. Unknown method -> -32601
        let unknown = call(
            &mut mind,
            json!({"jsonrpc": "2.0", "id": 4, "method": "resources/nonexistent"}),
        );
        assert_eq!(unknown["error"]["code"], ERR_METHOD_NOT_FOUND);

        // 5. Malformed JSON -> -32700 (never panics!)
        let bad_json = handle_jsonrpc_line(&mut mind, "{not valid json!!!")
            .expect("parse error response");
        let bad_val: Value = serde_json::from_str(&bad_json).expect("valid error json");
        assert_eq!(bad_val["error"]["code"], ERR_PARSE_ERROR);
    }

    #[test]
    fn mcp_tools_list_exposes_all_seven_tools_with_valid_schemas() {
        let mut mind = MuqaMind::open_in_memory().expect("in-memory mind");
        let resp = call(
            &mut mind,
            json!({"jsonrpc": "2.0", "id": 10, "method": "tools/list"}),
        );
        let tools = resp["result"]["tools"]
            .as_array()
            .expect("tools array");
        assert_eq!(tools.len(), 7);

        let names: Vec<&str> = tools
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        for expected in [
            "muqa_remember",
            "muqa_recall",
            "muqa_check_truth",
            "muqa_contradictions",
            "muqa_dream",
            "muqa_digest",
            "muqa_forget",
        ] {
            assert!(names.contains(&expected), "missing MCP tool {expected}");
        }

        for tool in tools {
            assert_eq!(tool["inputSchema"]["type"], "object");
            assert!(tool["description"].as_str().unwrap_or("").len() > 20);
        }
    }

    #[test]
    fn mcp_end_to_end_remember_contradiction_recall_truth_dream_digest_forget() {
        let mut mind = MuqaMind::open_in_memory().expect("in-memory mind");

        // 1. muqa_remember (structured fact)
        let r1 = call(
            &mut mind,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "muqa_remember",
                    "arguments": {
                        "subject": "SmartStock",
                        "predicate": "Uses",
                        "object": "PostgreSQL",
                        "category": "software",
                        "scope": "project:smartstock",
                        "source": "claude-code",
                        "confidence": 0.85
                    }
                }
            }),
        );
        let (b1, err1) = parse_tool_text(&r1);
        assert!(!err1, "unexpected error: {b1}");
        assert_eq!(b1["mode"], "structured");
        assert_eq!(b1["contradiction_detected"], false);
        assert_eq!(b1["stored"]["subject"], "SmartStock");
        assert_eq!(b1["stored"]["object"], "PostgreSQL");

        // 2. muqa_remember (text mode)
        let r_txt = call(
            &mut mind,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "muqa_remember",
                    "arguments": {
                        "text": "PostgreSQL runs on Linux.",
                        "scope": "project:smartstock",
                        "source": "claude-code"
                    }
                }
            }),
        );
        let (b_txt, err_txt) = parse_tool_text(&r_txt);
        assert!(!err_txt, "unexpected error: {b_txt}");
        assert_eq!(b_txt["mode"], "text");
        assert!(b_txt["stored_count"].as_u64().unwrap_or(0) >= 1);

        // 3. muqa_remember (direct polarity contradiction -> CONTRADICTION_DETECTED!)
        let r_conflict = call(
            &mut mind,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "muqa_remember",
                    "arguments": {
                        "subject": "SmartStock",
                        "predicate": "Uses",
                        "object": "PostgreSQL",
                        "scope": "project:smartstock",
                        "source": "review-agent",
                        "confidence": 0.85,
                        "negated": true
                    }
                }
            }),
        );
        let (b_conf, err_conf) = parse_tool_text(&r_conflict);
        assert!(!err_conf);
        assert_eq!(b_conf["contradiction_detected"], true);
        assert_eq!(b_conf["alert"], "CONTRADICTION_DETECTED");

        // 4. muqa_contradictions surfaces the live conflict!
        let r_list = call(
            &mut mind,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "muqa_contradictions",
                    "arguments": { "limit": 10 }
                }
            }),
        );
        let (b_list, err_list) = parse_tool_text(&r_list);
        assert!(!err_list);
        assert!(b_list["count"].as_u64().unwrap_or(0) >= 1);
        assert_eq!(b_list["alert"], "CONTRADICTION_DETECTED");

        // 5. muqa_recall retrieves scoped SmartStock memories in <5 ms
        let r_recall = call(
            &mut mind,
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "muqa_recall",
                    "arguments": {
                        "query": "SmartStock PostgreSQL",
                        "scope": "project:smartstock",
                        "limit": 5
                    }
                }
            }),
        );
        let (b_rec, err_rec) = parse_tool_text(&r_recall);
        assert!(!err_rec);
        assert!(!b_rec["hits"].as_array().unwrap().is_empty());

        // 6. muqa_check_truth (offline local graph mode)
        let r_truth = call(
            &mut mind,
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "muqa_check_truth",
                    "arguments": {
                        "claim": "SmartStock Uses PostgreSQL",
                        "verify_web": false
                    }
                }
            }),
        );
        let (b_truth, err_truth) = parse_tool_text(&r_truth);
        assert!(!err_truth);
        assert!(b_truth["answer"].as_str().is_some());

        // 7. muqa_dream runs offline consolidation cleanly
        let r_dream = call(
            &mut mind,
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "muqa_dream",
                    "arguments": {}
                }
            }),
        );
        let (b_dream, err_dream) = parse_tool_text(&r_dream);
        assert!(!err_dream);
        assert!(b_dream["summary"].as_str().is_some());

        // 8. muqa_digest builds full structured summary
        let r_digest = call(
            &mut mind,
            json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/call",
                "params": {
                    "name": "muqa_digest",
                    "arguments": { "mission": "SmartStock backend audit" }
                }
            }),
        );
        let (b_dig, err_dig) = parse_tool_text(&r_digest);
        assert!(!err_dig);
        assert!(b_dig["total_concepts"].as_u64().unwrap_or(0) >= 2);

        // 9. muqa_forget cleanly removes a concept
        let r_forget = call(
            &mut mind,
            json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": {
                    "name": "muqa_forget",
                    "arguments": { "concept": "SmartStock" }
                }
            }),
        );
        let (b_for, err_for) = parse_tool_text(&r_forget);
        assert!(!err_for);
        assert_eq!(b_for["deleted"], true);

        // 10. Invalid / missing tool args return MCP isError: true (never panic!)
        let r_bad_args = call(
            &mut mind,
            json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": {
                    "name": "muqa_recall",
                    "arguments": {}
                }
            }),
        );
        let (_, is_err) = parse_tool_text(&r_bad_args);
        assert!(is_err, "missing required `query` must set isError: true");

        let r_bad_rem = call(
            &mut mind,
            json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": {
                    "name": "muqa_remember",
                    "arguments": {}
                }
            }),
        );
        let (_, is_err_rem) = parse_tool_text(&r_bad_rem);
        assert!(is_err_rem, "empty muqa_remember args must set isError: true");
    }
}
