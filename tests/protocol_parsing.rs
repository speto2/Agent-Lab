use agent_lab::model::{McpStatus, Provider, StationKind};
use agent_lab::runtime::protocol::{
    classify_tool_station, extract_skill_name, extract_subagent_spawns, parse_agy_mcp_list,
    parse_agy_models_output, parse_agy_usage_json, parse_claude_history_jsonl_as_of,
    parse_claude_mcp_list, parse_claude_stats_json_as_of, parse_git_status_porcelain,
    parse_stream_json_line, summarize_tool_call, ParsedStreamItem, SubAgentSpawn,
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
fn parses_claude_unified_windows_rate_limit_event() {
    // Real payload captured from claude 2.1.348: no top-level utilization.
    let line = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1797406200,"rateLimitType":"five_hour","overageStatus":"allowed","overageResetsAt":1798761600,"isUsingOverage":false,"unifiedWindows":{"five_hour":{"utilization":0.3,"resetsAt":1797406200,"status":"allowed"},"seven_day":{"utilization":0.13,"resetsAt":1797915600,"status":"allowed_warning"}},"usageScopes":{"others":{}}}}"#;
    let items = parse_stream_json_line(line);
    let windows: Vec<_> = items
        .iter()
        .filter_map(|i| match i {
            ParsedStreamItem::RateLimit(rl) => Some(rl),
            _ => None,
        })
        .collect();
    assert_eq!(windows.len(), 2);
    let five = windows.iter().find(|w| w.window == "five_hour").unwrap();
    assert!((five.remaining_percent() - 70.0).abs() < 0.01);
    assert!(five.resets_at.is_some());
    let seven = windows.iter().find(|w| w.window == "seven_day").unwrap();
    assert!((seven.remaining_percent() - 87.0).abs() < 0.01);
    assert_eq!(seven.status, "allowed_warning");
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
fn parses_agy_event_envelope_stream_json() {
    let init = r#"{"event":"init","conversation_id":"conv-42","init":{"cwd":"/tmp","tools":[]}}"#;
    assert!(matches!(
        parse_stream_json_line(init).as_slice(),
        [ParsedStreamItem::SessionId(id)] if id == "conv-42"
    ));

    let delta = r#"{"event":"step_update","step_update":{"conversation_id":"conv-42","step_index":2,"state":"ACTIVE","step_type":"agent_response","text_delta":"Hello world"}}"#;
    let delta_items = parse_stream_json_line(delta);
    assert!(delta_items
        .iter()
        .any(|i| matches!(i, ParsedStreamItem::TextDelta(t) if t == "Hello world")));

    let tool_start = r#"{"event":"step_update","step_update":{"conversation_id":"conv-42","step_index":3,"state":"ACTIVE","step_type":"tool","tool_name":"read_file","tool_info":{"name":"read_file","parameters":{"Path":"/tmp/Cargo.toml"}}}}"#;
    let tool_start_items = parse_stream_json_line(tool_start);
    assert!(tool_start_items.iter().any(|i| matches!(
        i,
        ParsedStreamItem::ToolUse { id, name, args: Some(a) }
            if id == "step-3" && name == "read_file" && a["Path"] == "/tmp/Cargo.toml"
    )));

    let tool_done = r#"{"event":"step_update","step_update":{"conversation_id":"conv-42","step_index":3,"state":"DONE","step_type":"tool","tool_name":"read_file","duration_seconds":0.4,"tool_info":{"name":"read_file","output":"31 lines"}}}"#;
    let tool_done_items = parse_stream_json_line(tool_done);
    assert!(tool_done_items.iter().any(|i| matches!(
        i,
        ParsedStreamItem::ToolResult { id, ok: true, summary }
            if id == "step-3" && summary == "31 lines"
    )));

    let result = r#"{"event":"result","result":{"conversation_id":"conv-42","status":"SUCCESS","response":"Hello world\n","duration_seconds":3.1,"num_turns":1,"usage":{"input_tokens":100,"output_tokens":20,"thinking_tokens":10,"cache_read_tokens":50,"total_tokens":120}}}"#;
    let result_items = parse_stream_json_line(result);
    assert!(result_items.iter().any(|i| matches!(
        i,
        ParsedStreamItem::FinalResult {
            text: Some(t),
            session_id: Some(sid),
            usage,
            duration_secs,
            is_error: false,
            ..
        } if t == "Hello world\n"
            && sid == "conv-42"
            && usage.input_tokens == 100
            && usage.output_tokens == 20
            && usage.thinking_tokens == 10
            && (duration_secs - 3.1).abs() < 1e-6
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

#[test]
fn folder_matching_respects_path_boundaries() {
    let root = PathBuf::from("/work/app");
    let other = PathBuf::from("/work/other");
    let folders = vec![other.clone(), root.clone()];
    let read =
        |path: &str| classify_tool_station("Read", Some(&json!({ "file_path": path })), &folders);

    assert_eq!(read("/work/app/src/main.rs"), StationKind::Folder(root));
    // Sibling that merely shares a name prefix is not inside `/work/app`.
    assert_eq!(read("/work/app2/src/main.rs"), StationKind::ToolCode);
    // Absolute path outside every folder is not drawn at a folder station.
    assert_eq!(read("/etc/hosts"), StationKind::ToolCode);
    // Relative paths still map to the primary (first) folder.
    assert_eq!(read("src/main.rs"), StationKind::Folder(other));
}

#[test]
fn huge_token_counts_do_not_overflow() {
    let line = format!(
        r#"{{"type":"result","is_error":false,"result":"ok","usage":{{"input_tokens":{m},"output_tokens":{m},"thinking_tokens":{m}}}}}"#,
        m = u64::MAX
    );
    let items = parse_stream_json_line(&line);
    let usage = items
        .iter()
        .find_map(|i| match i {
            ParsedStreamItem::FinalResult { usage, .. } => Some(usage.clone()),
            _ => None,
        })
        .expect("final result");
    assert_eq!(usage.total_tokens, u64::MAX);
    assert_eq!(usage.effective_total(), u64::MAX);
}

#[tokio::test]
async fn discovery_command_times_out_instead_of_hanging() {
    use agent_lab::runtime::protocol::run_discovery_command;
    use std::time::{Duration, Instant};

    let out = run_discovery_command("echo", &["hi"], Duration::from_secs(5))
        .await
        .expect("echo runs");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hi");

    let started = Instant::now();
    let hung = run_discovery_command("sleep", &["30"], Duration::from_millis(200)).await;
    assert!(hung.is_none());
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(
        run_discovery_command("agent-lab-no-such-cli", &[], Duration::from_secs(1))
            .await
            .is_none()
    );
}

#[test]
fn detects_claude_and_agy_skills_and_routes_to_skill_station() {
    let folders = vec![PathBuf::from("/home/ty/project")];

    // Claude Code `Skill` tool
    let claude_args = json!({ "skill": "/impeccable" });
    assert_eq!(
        extract_skill_name("Skill", Some(&claude_args)),
        Some("impeccable".to_string())
    );
    assert_eq!(
        classify_tool_station("Skill", Some(&claude_args), &folders),
        StationKind::Skill("impeccable".to_string())
    );
    assert_eq!(
        summarize_tool_call("Skill", Some(&claude_args)),
        "skill: impeccable"
    );

    // Antigravity file-based `SKILL.md` read
    let agy_args = json!({
        "Path": "/home/ty/Documents/Agent Lab/.agent/skills/impeccable/SKILL.md"
    });
    assert_eq!(
        extract_skill_name("read_file", Some(&agy_args)),
        Some("impeccable".to_string())
    );
    assert_eq!(
        classify_tool_station("read_file", Some(&agy_args), &folders),
        StationKind::Skill("impeccable".to_string())
    );
    assert_eq!(
        summarize_tool_call("read_file", Some(&agy_args)),
        "skill: impeccable"
    );

    // Normal file reads are not skills
    assert_eq!(
        extract_skill_name(
            "read_file",
            Some(&json!({ "Path": "/home/ty/project/README.md" }))
        ),
        None
    );
}

#[test]
fn parses_git_status_porcelain_branches_and_dirty_counts() {
    let clean = "## main...origin/main\n";
    let gs = parse_git_status_porcelain(clean);
    assert!(gs.is_git_repo);
    assert_eq!(gs.branch, "main");
    assert_eq!(gs.dirty_count, 0);

    let dirty = "## feat/canvas-upgrade...origin/feat/canvas-upgrade [ahead 2]\n M src/app.rs\n?? notes.txt\nA  new.rs\n";
    let gs = parse_git_status_porcelain(dirty);
    assert!(gs.is_git_repo);
    assert_eq!(gs.branch, "feat/canvas-upgrade");
    assert_eq!(gs.dirty_count, 3);

    let detached = "## HEAD (no branch)\n M Cargo.toml\n";
    let gs = parse_git_status_porcelain(detached);
    assert!(gs.is_git_repo);
    assert_eq!(gs.branch, "detached");
    assert_eq!(gs.dirty_count, 1);

    let unborn = "## No commits yet on main\n?? README.md\n";
    let gs = parse_git_status_porcelain(unborn);
    assert!(gs.is_git_repo);
    assert_eq!(gs.branch, "main");
    assert_eq!(gs.dirty_count, 1);
}

#[test]
fn station_kind_serde_keeps_old_names_and_adds_command() {
    // Stored tool calls (messages.tool_calls_json) must keep loading.
    for (kind, json) in [
        (StationKind::IdleLounge, "\"IdleLounge\""),
        (StationKind::ThinkingDesk, "\"ThinkingDesk\""),
        (StationKind::ToolCode, "\"ToolCode\""),
        (StationKind::ToolTerminal, "\"ToolTerminal\""),
        (StationKind::ToolWeb, "\"ToolWeb\""),
        (StationKind::ToolBrowser, "\"ToolBrowser\""),
        (StationKind::ToolGit, "\"ToolGit\""),
        (StationKind::Command, "\"Command\""),
    ] {
        assert_eq!(serde_json::to_string(&kind).unwrap(), json);
        assert_eq!(serde_json::from_str::<StationKind>(json).unwrap(), kind);
    }
    let old: StationKind = serde_json::from_value(json!({"Mcp": "github"})).unwrap();
    assert_eq!(old, StationKind::Mcp("github".into()));
    let old: StationKind = serde_json::from_value(json!({"Folder": "/tmp/x"})).unwrap();
    assert_eq!(old, StationKind::Folder(PathBuf::from("/tmp/x")));
}

#[test]
fn parses_claude_init_slash_commands_and_skills() {
    // Trimmed from a real `system/init` line captured from claude 2.1.351.
    let line = r#"{"type":"system","subtype":"init","cwd":"/tmp/lab","session_id":"804c2c4e","slash_commands":["agent-sort","compact","clarify-first:clarify-first","doctor"],"terminal_slash_commands":["doctor","color"],"skills":["agent-sort","clarify-first:clarify-first","design-sync"]}"#;
    let items = parse_stream_json_line(line);
    assert!(items
        .iter()
        .any(|i| matches!(i, ParsedStreamItem::SessionId(s) if s == "804c2c4e")));
    let commands = items
        .iter()
        .find_map(|i| match i {
            ParsedStreamItem::SlashCommands(c) => Some(c.clone()),
            _ => None,
        })
        .expect("init line yields a command list");
    let names: Vec<(&str, bool)> = commands
        .iter()
        .map(|c| (c.name.as_str(), c.is_skill))
        .collect();
    assert_eq!(
        names,
        vec![
            ("agent-sort", true),
            ("compact", false),
            ("clarify-first:clarify-first", true),
            ("design-sync", true),
        ]
    );
}

fn capabilities(line: &str) -> Option<agent_lab::model::CapabilityCatalog> {
    parse_stream_json_line(line)
        .into_iter()
        .find_map(|item| match item {
            ParsedStreamItem::Capabilities(found) => Some(found),
            _ => None,
        })
}

#[test]
fn a_claude_init_line_yields_its_capabilities() {
    let line = r#"{"type":"system","subtype":"init","session_id":"s1","skills":["caveman"],"agents":["Explore"],"mcp_servers":[{"name":"claude.ai Gmail","status":"connected"}],"plugins":[{"name":"ecc","path":"/p","source":"ecc@ecc"},{"name":"x","path":"/p","source":"x@builtin"},{"name":"y","path":"/p","source":"y@inline"}]}"#;
    let found = capabilities(line).expect("capabilities");
    let list =
        |names: &std::collections::BTreeSet<String>| names.iter().cloned().collect::<Vec<_>>();
    assert_eq!(list(&found.skills), ["caveman"]);
    assert_eq!(list(&found.subagents), ["Explore"]);
    assert_eq!(list(&found.mcp_servers), ["claude.ai Gmail"]);
    assert_eq!(list(&found.plugins), ["ecc@ecc"]);
}

#[test]
fn other_lines_yield_no_capabilities() {
    for line in [
        r#"{"type":"system","subtype":"init","session_id":"s1"}"#,
        r#"{"type":"system","subtype":"hook_started","skills":["x"]}"#,
        r#"{"event":"init","conversation_id":"c","init":{"skills":["ponytail"]}}"#,
    ] {
        assert_eq!(capabilities(line), None, "{line}");
    }
}

#[test]
fn non_init_system_lines_yield_no_command_list() {
    let line =
        r#"{"type":"system","subtype":"hook_started","session_id":"s1","slash_commands":["x"]}"#;
    let items = parse_stream_json_line(line);
    assert!(!items
        .iter()
        .any(|i| matches!(i, ParsedStreamItem::SlashCommands(_))));
}

#[test]
fn parses_agy_init_slash_commands_and_skills_if_present() {
    let nested = r#"{"event":"init","conversation_id":"conv-9","init":{"slash_commands":["plan","ponytail"],"skills":["ponytail"]}}"#;
    let items = parse_stream_json_line(nested);
    let commands = items
        .iter()
        .find_map(|i| match i {
            ParsedStreamItem::SlashCommands(c) => Some(c.clone()),
            _ => None,
        })
        .expect("nested agy init yields command list");
    let names: Vec<(&str, bool)> = commands
        .iter()
        .map(|c| (c.name.as_str(), c.is_skill))
        .collect();
    assert_eq!(names, vec![("plan", false), ("ponytail", true)]);
}

#[test]
fn parses_cache_creation_and_per_call_context_tokens() {
    // Claude result.usage carries cache_creation_input_tokens; context comes from assistant event.
    let claude_assistant = r#"{"type":"assistant","message":{"usage":{"input_tokens":500,"cache_read_input_tokens":12000,"cache_creation_input_tokens":3000},"content":[{"type":"text","text":"hi"}]}}"#;
    let items = parse_stream_json_line(claude_assistant);
    assert!(items.contains(&ParsedStreamItem::ContextTokens(15_500)));

    let claude_result = r#"{"type":"result","subtype":"success","is_error":false,"result":"hi","usage":{"input_tokens":9000,"output_tokens":400,"cache_read_input_tokens":50000,"cache_creation_input_tokens":4500}}"#;
    let res = parse_stream_json_line(claude_result);
    let usage = res
        .iter()
        .find_map(|i| match i {
            ParsedStreamItem::FinalResult { usage, .. } => Some(usage.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(usage.cache_creation_tokens, 4_500);
    assert_eq!(usage.cache_read_tokens, 50_000);
    assert_eq!(usage.context_tokens, 0, "result.usage is cumulative");

    // agy DONE step_update carries per-step input + cache_read tokens.
    let agy_step = r#"{"event":"step_update","step_update":{"conversation_id":"c1","step_index":5,"state":"DONE","step_type":"agent_response","usage":{"input_tokens":2768,"output_tokens":98,"cache_read_tokens":18353,"total_tokens":2866}}}"#;
    let agy_items = parse_stream_json_line(agy_step);
    assert!(agy_items.contains(&ParsedStreamItem::ContextTokens(21_121)));

    // ACTIVE step_update does not emit context tokens.
    let agy_active = r#"{"event":"step_update","step_update":{"conversation_id":"c1","step_index":5,"state":"ACTIVE","step_type":"agent_response","usage":{"input_tokens":2768,"cache_read_tokens":18353}}}"#;
    assert!(!parse_stream_json_line(agy_active)
        .iter()
        .any(|i| matches!(i, ParsedStreamItem::ContextTokens(_))));
}

#[test]
fn extract_subagent_spawns_matches_agent_and_task_case_insensitively() {
    for name in ["Agent", "agent", "AGENT", "Task", "task", "TASK"] {
        let args = json!({
            "description": "Audit parser",
            "subagent_type": "Explore"
        });
        let spawns = extract_subagent_spawns("call-1", name, Some(&args));
        assert_eq!(
            spawns,
            vec![SubAgentSpawn {
                key: "call-1".to_string(),
                label: "Audit parser".to_string(),
                kind: "Explore".to_string(),
                background: false,
            }]
        );
    }
}

#[test]
fn extract_subagent_spawns_ignores_other_tools() {
    let args = json!({ "description": "ignored" });
    for name in ["Read", "Bash", "Skill", "mcp__github__list_prs"] {
        assert!(extract_subagent_spawns("call-x", name, Some(&args)).is_empty());
    }
}

#[test]
fn extract_subagent_spawns_label_falls_back_description_then_type_then_default() {
    let with_desc = json!({ "description": "  Find files  ", "subagent_type": "Explore" });
    assert_eq!(
        extract_subagent_spawns("c1", "Agent", Some(&with_desc))[0].label,
        "Find files"
    );

    let blank_desc = json!({ "description": "   ", "subagent_type": "  Explore  " });
    let s = &extract_subagent_spawns("c2", "Agent", Some(&blank_desc))[0];
    assert_eq!(s.label, "Explore");
    assert_eq!(s.kind, "Explore");

    let empty = json!({});
    let s = &extract_subagent_spawns("c3", "Agent", Some(&empty))[0];
    assert_eq!(s.label, "sub-agent");
    assert_eq!(s.kind, "");

    let none_s = &extract_subagent_spawns("c4", "Agent", None)[0];
    assert_eq!(none_s.label, "sub-agent");
    assert_eq!(none_s.kind, "");
}

#[test]
fn extract_subagent_spawns_reads_run_in_background() {
    let bg = json!({ "description": "Bg job", "run_in_background": true });
    assert!(extract_subagent_spawns("c1", "Agent", Some(&bg))[0].background);

    let fg = json!({ "description": "Fg job", "run_in_background": false });
    assert!(!extract_subagent_spawns("c2", "Agent", Some(&fg))[0].background);
}

#[test]
fn parses_claude_subagent_fixtures() {
    let single = include_str!("fixtures/sub_agents/claude_single_agent.ndjson");
    let items: Vec<ParsedStreamItem> = single.lines().flat_map(parse_stream_json_line).collect();
    let agent_calls: Vec<SubAgentSpawn> = items
        .iter()
        .filter_map(|i| match i {
            ParsedStreamItem::ToolUse { id, name, args } => {
                Some(extract_subagent_spawns(id, name, args.as_ref()))
            }
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(agent_calls.len(), 2);
    assert_eq!(agent_calls[0].key, "toolu_agent_single_1");
    assert_eq!(agent_calls[0].label, "sub-agent");
    assert_eq!(agent_calls[1].key, "toolu_agent_single_1");
    assert_eq!(agent_calls[1].label, "List Cargo.toml files");
    assert_eq!(agent_calls[1].kind, "Explore");
    assert!(!agent_calls[1].background);

    let parallel = include_str!("fixtures/sub_agents/claude_parallel_agents.ndjson");
    let par_keys: Vec<String> = parallel
        .lines()
        .flat_map(parse_stream_json_line)
        .filter_map(|i| match i {
            ParsedStreamItem::ToolUse { id, name, args } => {
                let s = extract_subagent_spawns(&id, &name, args.as_ref());
                s.into_iter().next().map(|x| x.key)
            }
            _ => None,
        })
        .collect();
    assert!(par_keys.contains(&"toolu_agent_par_1".to_string()));
    assert!(par_keys.contains(&"toolu_agent_par_2".to_string()));

    let background = include_str!("fixtures/sub_agents/claude_background_agent.ndjson");
    let bg_items: Vec<ParsedStreamItem> = background
        .lines()
        .flat_map(parse_stream_json_line)
        .collect();
    assert!(bg_items.iter().any(
        |i| matches!(i, ParsedStreamItem::SubAgentBackgrounded(id) if id == "toolu_agent_bg_1")
    ));

    let auto_bg = include_str!("fixtures/sub_agents/claude_auto_background_agent.ndjson");
    let auto_bg_items: Vec<ParsedStreamItem> =
        auto_bg.lines().flat_map(parse_stream_json_line).collect();
    let auto_spawns: Vec<SubAgentSpawn> = auto_bg_items
        .iter()
        .filter_map(|i| match i {
            ParsedStreamItem::ToolUse { id, name, args } => {
                Some(extract_subagent_spawns(id, name, args.as_ref()))
            }
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(auto_spawns.len(), 2);
    assert!(!auto_spawns[1].background);
    let bg_idx = auto_bg_items.iter().position(
        |i| matches!(i, ParsedStreamItem::SubAgentBackgrounded(id) if id == "toolu_agent_autobg_1"),
    );
    let res_idx = auto_bg_items.iter().position(
        |i| matches!(i, ParsedStreamItem::ToolResult { id, .. } if id == "toolu_agent_autobg_1"),
    );
    assert!(bg_idx.is_some() && res_idx.is_some() && bg_idx.unwrap() < res_idx.unwrap());
}

#[test]
fn parses_agy_subagent_fixtures_with_stable_index_keys() {
    let single = include_str!("fixtures/sub_agents/agy_single_subagent.ndjson");
    let active_and_done: Vec<Vec<SubAgentSpawn>> = single
        .lines()
        .flat_map(parse_stream_json_line)
        .filter_map(|i| match i {
            ParsedStreamItem::SubAgents { id, spawns } => {
                assert_eq!(id, "step-3");
                Some(spawns)
            }
            _ => None,
        })
        .collect();
    assert_eq!(active_and_done.len(), 2);
    assert_eq!(active_and_done[0], active_and_done[1]);
    assert_eq!(
        active_and_done[0],
        vec![SubAgentSpawn {
            key: "step-3:0".to_string(),
            label: "Workspace Researcher".to_string(),
            kind: "research".to_string(),
            background: true,
        }]
    );

    let parallel = include_str!("fixtures/sub_agents/agy_parallel_subagents.ndjson");
    let par_spawns: Vec<SubAgentSpawn> = parallel
        .lines()
        .flat_map(parse_stream_json_line)
        .filter_map(|i| match i {
            ParsedStreamItem::SubAgents { spawns, .. } => Some(spawns),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(par_spawns.len(), 4);
    assert_eq!(par_spawns[0].key, "step-3:0");
    assert_eq!(par_spawns[1].key, "step-3:0");
    assert_eq!(par_spawns[2].key, "step-4:0");
    assert_eq!(par_spawns[3].key, "step-4:0");

    let multi = r#"{"event":"step_update","step_update":{"conversation_id":"c1","step_index":7,"step_type":"subagent","state":"DONE","subagent_info":{"subagents":[{"type_name":"research","role":"A","conversation_id":"u1"},{"type_name":"coder","role":""}]}}}"#;
    let items = parse_stream_json_line(multi);
    let spawns = items
        .iter()
        .find_map(|i| match i {
            ParsedStreamItem::SubAgents { id, spawns } if id == "step-7" => Some(spawns.clone()),
            _ => None,
        })
        .expect("multi subagent_info yields SubAgents");
    assert_eq!(spawns.len(), 2);
    assert_eq!(spawns[0].key, "step-7:0");
    assert_eq!(spawns[0].label, "A");
    assert_eq!(spawns[0].kind, "research");
    assert_eq!(spawns[1].key, "step-7:1");
    assert_eq!(spawns[1].label, "coder");
    assert_eq!(spawns[1].kind, "coder");
}

#[test]
fn agy_step_without_subagent_info_yields_no_subagents_item() {
    let line = r#"{"event":"step_update","step_update":{"conversation_id":"c1","step_index":2,"step_type":"tool","state":"ACTIVE","tool_name":"read_file","tool_info":{"name":"read_file","parameters":{"Path":"Cargo.toml"}}}}"#;
    let items = parse_stream_json_line(line);
    assert!(!items
        .iter()
        .any(|i| matches!(i, ParsedStreamItem::SubAgents { .. })));
}

#[test]
fn classifies_browser_mcp_tools_to_tool_browser_station() {
    let folders = vec![PathBuf::from("/tmp/work")];
    assert_eq!(
        classify_tool_station(
            "mcp__labbrowser__navigate_page",
            Some(&json!({"url": "https://example.com"})),
            &folders,
        ),
        StationKind::ToolBrowser
    );
    assert_eq!(
        classify_tool_station("mcp_labbrowser_new_page", None, &folders),
        StationKind::ToolBrowser
    );
    assert_eq!(
        classify_tool_station(
            "call_mcp_tool",
            Some(&json!({"ServerName": "labbrowser", "ToolName": "list_pages"})),
            &folders,
        ),
        StationKind::ToolBrowser
    );
    assert_eq!(
        classify_tool_station(
            "call_mcp_tool",
            Some(&json!({"ServerName": "chrome-devtools", "ToolName": "list_pages"})),
            &folders,
        ),
        StationKind::ToolBrowser
    );
    assert_eq!(
        classify_tool_station("mcp__playwright__browser_navigate", None, &folders),
        StationKind::ToolBrowser
    );
    assert_eq!(
        classify_tool_station("mcp__claude-in-chrome__navigate", None, &folders),
        StationKind::ToolBrowser
    );
    assert_eq!(
        classify_tool_station("mcp__github__list_issues", None, &folders),
        StationKind::Mcp("github".to_string())
    );
    assert_eq!(
        classify_tool_station(
            "call_mcp_tool",
            Some(&json!({"ServerName": "context7", "ToolName": "query-docs"})),
            &folders,
        ),
        StationKind::Mcp("context7".to_string())
    );
    assert_eq!(
        classify_tool_station("WebSearch", Some(&json!({"query": "rust"})), &folders),
        StationKind::ToolWeb
    );
    assert_eq!(StationKind::ToolBrowser.short_label(), "Browser");
}

#[test]
fn denied_mcp_call_is_suppressed_only_for_expected_servers_and_never_hides_other_denials() {
    use agent_lab::runtime::protocol::{is_expected_agy_mcp_deny, looks_like_permission_block};
    use std::collections::BTreeSet;

    let denied: BTreeSet<String> = ["context7", "agy-fast_fast", "labbrowser"]
        .into_iter()
        .map(String::from)
        .collect();

    assert!(is_expected_agy_mcp_deny(
        "Permission denied for mcp(context7/query-docs)",
        &denied
    ));
    assert!(is_expected_agy_mcp_deny(
        "Encountered error in tool execution: permission check failed for mcp \"agy-fast_fast/quick_outline\": Permission denied for mcp(agy-fast_fast/quick_outline). Matches user-configured deny rule.",
        &denied
    ));
    assert!(is_expected_agy_mcp_deny(
        "Permission denied for mcp(labbrowser/new_page)",
        &denied
    ));
    assert!(!is_expected_agy_mcp_deny(
        "Permission denied for mcp(other-server/tool)",
        &denied
    ));
    assert!(!is_expected_agy_mcp_deny(
        "Permission denied for mcp(context7/query-docs)\nPermission denied for Bash: rm -rf /tmp",
        &denied
    ));
    assert!(!is_expected_agy_mcp_deny(
        "Permission denied for mcp(context7/query-docs)",
        &BTreeSet::new()
    ));
    assert!(looks_like_permission_block(
        "Permission denied for Bash: rm -rf /tmp/foo"
    ));
    assert!(looks_like_permission_block(
        "Tool requires approval in plan mode (permission blocked)"
    ));
}

#[test]
fn parse_agy_mcp_list_ignores_no_mcp_servers_configured() {
    assert!(parse_agy_mcp_list("No MCP servers configured.\n").is_empty());
    assert!(parse_agy_mcp_list("no mcp servers configured.").is_empty());
}

#[test]
fn parse_agy_mcp_list_maps_unlisted_status_to_unknown_and_rejects_prose_or_error_lines() {
    let raw = "\
Error: failed to contact daemon
Warning: retrying in background
Failed to list MCP servers: timeout
NAME             TYPE   STATUS    COMMAND/URL
blender          stdio  pending   /home/ty/.local/bin/uvx blender-mcp
context7         http   degraded  https://mcp.context7.com/mcp
Error:           http   enabled   https://should-not-parse
Warning: some free text warning inside output

Error: trailing error message here
";
    let mcps = parse_agy_mcp_list(raw);
    assert_eq!(mcps.len(), 2, "{mcps:?}");
    assert_eq!(mcps[0].name, "blender");
    assert_eq!(mcps[0].status, McpStatus::Unknown);
    assert_eq!(mcps[1].name, "context7");
    assert_eq!(mcps[1].status, McpStatus::Unknown);

    assert!(parse_agy_mcp_list("Error: something went wrong\n").is_empty());
    assert!(parse_agy_mcp_list("Warning: server config unreadable\n").is_empty());
    assert!(parse_agy_mcp_list("Some random prose line with words\n").is_empty());
}

#[test]
fn parse_agy_mcp_list_requires_header_and_warns_on_unparseable_output() {
    #[derive(Clone, Default)]
    struct LogBuf(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for LogBuf {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let capture_logs = |f: &dyn Fn()| -> String {
        let buf = LogBuf::default();
        let writer = buf.clone();
        let sub = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(sub, f);
        let bytes = buf.0.lock().unwrap().clone();
        String::from_utf8(bytes).unwrap()
    };

    let headerless = "blender          stdio  enabled  /home/ty/.local/bin/uvx blender-mcp\n";
    let logs = capture_logs(&|| {
        assert!(parse_agy_mcp_list(headerless).is_empty());
    });
    assert!(
        logs.contains("Could not parse non-empty `agy mcp list` output"),
        "{logs}"
    );

    let bad_row_in_table = "\
NAME             TYPE   STATUS   COMMAND/URL
blender          stdio  enabled  /home/ty/.local/bin/uvx blender-mcp
Error: failed mid-table
";
    let row_logs = capture_logs(&|| {
        assert_eq!(parse_agy_mcp_list(bad_row_in_table).len(), 1);
    });
    assert!(
        row_logs.contains("Skipped unparseable row(s) in `agy mcp list` output"),
        "{row_logs}"
    );

    let no_mcp_logs = capture_logs(&|| {
        assert!(parse_agy_mcp_list("No MCP servers configured.\n").is_empty());
    });
    assert!(no_mcp_logs.is_empty(), "unexpected warn: {no_mcp_logs}");
}

#[test]
fn mixed_mcp_and_bash_denial_still_triggers_permission_block() {
    use agent_lab::runtime::protocol::looks_like_permission_block;

    assert!(looks_like_permission_block(
        "Permission denied for mcp(context7/query-docs)\nPermission denied for Bash: rm -rf /tmp"
    ));
}
