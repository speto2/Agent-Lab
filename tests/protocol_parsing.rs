use agent_lab::model::{McpStatus, Provider, StationKind};
use agent_lab::runtime::protocol::{
    classify_tool_station, parse_agy_mcp_list, parse_agy_models_output, parse_agy_usage_json,
    parse_claude_history_jsonl_as_of, parse_claude_mcp_list, parse_claude_stats_json_as_of,
    parse_stream_json_line, ParsedStreamItem,
};
use chrono::NaiveDate;
use serde_json::json;
use std::path::PathBuf;

#[test]
fn parses_agy_usage_json_snapshot() {
    let sample = r#"{
        "conversation_id": "",
        "status": "SUCCESS",
        "command": {
            "name": "usage",
            "data": {
                "groups": [
                    {
                        "name": "Gemini Models",
                        "description": "Gemini 4 models",
                        "buckets": [
                            {
                                "id": "gemini-weekly",
                                "name": "Weekly Limit Remaining",
                                "window": "weekly",
                                "remaining_fraction": 0.42,
                                "reset_time": "2026-12-14T23:39:34Z"
                            },
                            {
                                "id": "gemini-5h",
                                "name": "Five Hour Limit Remaining",
                                "window": "5h",
                                "remaining_fraction": 0.99
                            }
                        ]
                    }
                ]
            }
        }
    }"#;

    let snap = parse_agy_usage_json(sample).expect("valid agy usage JSON");
    assert_eq!(snap.groups.len(), 1);
    assert_eq!(snap.groups[0].name, "Gemini Models");
    assert_eq!(snap.groups[0].buckets.len(), 2);
    assert!((snap.groups[0].buckets[0].remaining_percent() - 42.0).abs() < 0.01);
}

#[test]
fn parses_agy_models_and_mcps() {
    let models_txt = "Fetching available models...\ngemini-4-neon-high\tGemini 4 Neon (High)\nclaude-opus-5-5-high\tClaude Opus 5.5 (High)\n";
    let models = parse_agy_models_output(models_txt);
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].id, "gemini-4-neon-high");
    assert_eq!(models[0].provider, Provider::Agy);

    let mcp_txt = "NAME             TYPE   STATUS   COMMAND/URL\nblender          stdio  enabled  /home/ty/.local/bin/uvx blender-mcp\ncontext7         http   enabled  https://mcp.context7.com/mcp\n";
    let mcps = parse_agy_mcp_list(mcp_txt);
    assert_eq!(mcps.len(), 2);
    assert_eq!(mcps[0].name, "blender");
    assert_eq!(mcps[0].status, McpStatus::Connected);
    assert_eq!(mcps[1].transport, "http");
}

#[test]
fn parses_claude_mcp_list_and_stats() {
    let raw = r#"Checking MCP server health…

claude.ai Gmail: https://gmailmcp.googleapis.com/mcp/v1 - ✔ Connected
claude.ai Slack: https://mcp.slack.com/mcp - ! Needs authentication
context7: https://mcp.context7.com/mcp (HTTP) - ✔ Connected
"#;
    let mcps = parse_claude_mcp_list(raw);
    assert_eq!(mcps.len(), 3);
    assert_eq!(mcps[0].name, "claude.ai Gmail");
    assert_eq!(mcps[0].status, McpStatus::Connected);
    assert_eq!(mcps[1].name, "claude.ai Slack");
    assert_eq!(mcps[1].status, McpStatus::NeedsAuth);
    assert_eq!(mcps[2].transport, "http");

    let stats_json = r#"{
        "version": 5,
        "lastComputedDate": "2026-12-13",
        "dailyActivity": [
            {"date": "2026-11-01", "messageCount": 9999, "sessionCount": 9, "toolCallCount": 500},
            {"date": "2026-12-12", "messageCount": 40, "sessionCount": 2, "toolCallCount": 15},
            {"date": "2026-12-13", "messageCount": 60, "sessionCount": 3, "toolCallCount": 25}
        ]
    }"#;
    let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
    let stats = parse_claude_stats_json_as_of(stats_json, today).expect("valid claude stats");
    assert_eq!(stats.latest_messages, 60);
    // Nov 1 entry must be excluded from the 7-day window
    assert_eq!(stats.total_messages_7d, 100);
    assert_eq!(stats.total_tool_calls_7d, 40);
    assert_eq!(stats.prompts_today, 0);

    // Real-time history.jsonl parser counts actual prompts/sessions in the exact last 7 calendar days
    let history = [
        r#"{"display":"old","timestamp":1793500000000,"sessionId":"s-old"}"#, // 2026-11-01
        r#"{"display":"prev","timestamp":1797120000000,"sessionId":"s-1"}"#,  // 2026-12-13 UTC
        r#"{"display":"t1","timestamp":1797250000000,"sessionId":"s-2"}"#,    // 2026-12-14 UTC
        r#"{"display":"t2","timestamp":1797250500000,"sessionId":"s-2"}"#,    // 2026-12-14 UTC
    ]
    .join("\n");
    let hsnap = parse_claude_history_jsonl_as_of(&history, today, true);
    assert_eq!(hsnap.source, "history.jsonl");
    assert_eq!(hsnap.prompts_today, 2);
    assert_eq!(hsnap.sessions_today, 1);
    assert_eq!(hsnap.prompts_7d, 3);
    assert_eq!(hsnap.sessions_7d, 2);
}

#[test]
fn parses_claude_rate_limit_stream_event() {
    let line = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","rateLimitType":"five_hour","utilization":0.28,"resetsAt":1797300000}}"#;
    let items = parse_stream_json_line(line);
    assert!(items.iter().any(|i| matches!(
        i,
        ParsedStreamItem::RateLimit(rl)
            if rl.window == "five_hour" && (rl.remaining_percent() - 72.0).abs() < 0.01
    )));
}

#[test]
fn parses_claude_and_agy_stream_json_events() {
    let init = r#"{"type":"system","subtype":"init","session_id":"sess-123"}"#;
    assert!(matches!(
        parse_stream_json_line(init).as_slice(),
        [ParsedStreamItem::SessionId(id)] if id == "sess-123"
    ));

    let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hello "}}}"#;
    assert!(matches!(
        parse_stream_json_line(delta).as_slice(),
        [ParsedStreamItem::TextDelta(t)] if t == "Hello "
    ));

    let tool = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"mcp__context7__query-docs","input":{"query":"egui"}}]}}"#;
    let items = parse_stream_json_line(tool);
    assert!(items.iter().any(|i| matches!(
        i,
        ParsedStreamItem::ToolUse { id, name, .. } if id == "t1" && name == "mcp__context7__query-docs"
    )));

    let agy_final = r#"{"conversation_id":"conv-9","status":"SUCCESS","response":"All set!","duration_seconds":2.5,"usage":{"input_tokens":120,"output_tokens":45,"thinking_tokens":30,"cache_read_tokens":500,"total_tokens":195}}"#;
    let final_items = parse_stream_json_line(agy_final);
    assert!(final_items.iter().any(|i| matches!(
        i,
        ParsedStreamItem::FinalResult {
            text: Some(t),
            usage,
            is_error: false,
            ..
        } if t == "All set!" && usage.input_tokens == 120 && usage.thinking_tokens == 30
    )));
}

#[test]
fn classifies_tools_to_visual_stations() {
    let root = PathBuf::from("/home/ty/project");
    let extra = PathBuf::from("/home/ty/shared-libs");
    let folders = vec![root.clone(), extra.clone()];

    assert_eq!(
        classify_tool_station("mcp__context7__query-docs", None, &folders),
        StationKind::Mcp("context7".to_string())
    );
    assert_eq!(
        classify_tool_station("mcp_blender_look", None, &folders),
        StationKind::Mcp("blender".to_string())
    );
    assert_eq!(
        classify_tool_station(
            "Read",
            Some(&json!({"file_path": "/home/ty/shared-libs/src/lib.rs"})),
            &folders
        ),
        StationKind::Folder(extra)
    );
    assert_eq!(
        classify_tool_station("Bash", Some(&json!({"command": "cargo test"})), &folders),
        StationKind::ToolTerminal
    );
    assert_eq!(
        classify_tool_station("Bash", Some(&json!({"command": "git status"})), &folders),
        StationKind::ToolGit
    );
    assert_eq!(
        classify_tool_station("WebSearch", Some(&json!({"query": "rust egui"})), &folders),
        StationKind::ToolWeb
    );
}
