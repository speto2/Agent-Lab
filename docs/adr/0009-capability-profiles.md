# ADR 0009: Capability Profiles

- **Status:** Accepted
- **Date:** 2026-12-25
- **Area:** `src/model/capability.rs`, `src/runtime/claude.rs`, `src/runtime/capabilities.rs`, `src/runtime/capabilities/rule_mentions.rs`, `src/app/profiles.rs`, `src/ui/profile_dialog.rs`

## Context

1. Every `claude` agent loads all of the user's skills, plugins, sub-agents and MCP servers. In this repository the first call of a session had 55,870 tokens of context. With a lean selection it had 34,078, and every rules file still loaded (measured on 2026-12-25 with `claude` 2.1.357).
2. Agents need different things, and the user's own `~/.claude` files must not change.
3. `claude` applies only the last `--settings` flag. The measurement confirmed this. Sandbox mode already uses that flag.

## Decision

1. **Profiles are opt-in.** A `CapabilityProfile` has a selection for skills, plugins, sub-agents and MCP servers. An agent without a profile is "Full" and starts with exactly the arguments it had before. A deleted or unknown profile also means Full. A profile whose stored data cannot be read means Full too, but visibly: the picker and the manager warn, and the store refuses to write such a profile until the user chooses **Replace stored data**.
2. **One `--settings` flag.** `claude_settings_json` builds the only `--settings` value and merges the sandbox with the limits. A second flag would silently switch the sandbox off.
3. **Skills become `user-invocable-only`, not `off`.** The model does not see the skill in either case. With `off`, the skill also disappears from the CLI's `init` line, so the composer would lose `/name`.
4. **Plugins are whole units.** `skillOverrides` has no effect on plugin skills, so a plugin is on or off as a whole, with its skills, MCP servers and hooks. A new profile keeps every plugin until the user unticks it, because a disabled plugin can take a safety hook with it.
5. **The catalog fails open.** The CLI only accepts names to remove, so a profile is subtracted from a catalog of known names. A name that Agent Lab has not seen yet still loads: this costs tokens but does not break the agent. The catalog comes from `init` lines, a folder scan and `claude mcp list`. It only grows, because a lean agent reports less than what exists and a stale name in a deny list is harmless.
6. **MCP servers are denied by name.** `deniedMcpServers` needs no copy of server definitions or secrets, unlike `--strict-mcp-config` with a generated file. When the profile selects no claude.ai connector and at least one is known, `disableClaudeAiConnectors` replaces their single entries, so a new connector stays out too. A selected connector keeps the switch off even when the catalog does not know it, because the switch would also remove that one.
7. **Browser Access keeps control of `labbrowser`.** A profile never limits it.
8. **Instructions are not configurable.** `CLAUDE.md`, `AGENTS.md`, rules, memory and hooks from settings files always load. A new profile starts with the items that the user's rules name in backticks or in bold. The rules are the global `CLAUDE.md` and `~/.claude/rules/`, plus `CLAUDE.md`, `AGENTS.md` and `.claude/rules/` in each Lab. A rule with `paths:` counts only when a Lab has a matching file; without this filter, installed rules for unused languages would mark their reviewers too. The Config tab warns when an agent's own instructions name something the profile leaves out.
9. **Only the Environment Overseer assigns profiles.** `CreateAgent` and `EditAgent` take an optional `profile`: a name or id, or `""` for Full. An unknown name is rejected with the valid names, and a profile for an `agy` agent is rejected because it would have no effect. A Lab Overseer may not set the field, not even to Full, because it can widen access to MCP servers; `permission_mode` has the same rule. Both overseers see the profile of each Claude agent in their snapshot, but only the Environment Overseer sees the list of profiles. Overseers cannot create or change profiles.

## Consequences

- Resuming does not shrink a session: a resumed session grew by 6.9K tokens with lean settings. Savings start with a fresh session, which the Config tab offers. It keeps the chat transcript, but the agent forgets the conversation. It is refused while the agent is busy, has an open terminal or waits for approval, so it never drops a blocked request.
- Profiles have no effect on `agy` agents.
- Sub-agent names that contain parentheses cannot be denied, because they would break the `Agent(name)` rule. They always load.
- Skills that no longer exist stay in the catalog.
- A rule marks every known name that it contains, so a general rule that lists reviewers for other languages marks those too. A name that is not in the catalog, such as a skill that is not installed, is not shown.
- If the global `CLAUDE.md` cannot be read, the old marks stay. Any other rule file that cannot be read is logged and skipped. Linked rule folders are followed, each once.
- `paths:` globs are relative to the Lab folder and support `**`, `*`, `?` and `{a,b}`; `[` is literal. A glob with more than 256 brace alternatives is ignored with a warning, and its rule stays scoped: without another matching glob it does not count.
- The search for matching files ends when every scoped rule has one match, and after 50,000 entries in a Lab. At that limit, rules without a match so far count as needed, with a warning: a mark is only a hint, and a missing mark is worse than an extra one. Nearer folders are searched first, and linked folders are not followed.
- A rule whose frontmatter never closes has no usable scope, so it counts for every Lab, with a warning.
- A folder or file that cannot be scanned is only logged: its names are missing from the lists but still load. A catalog that cannot be loaded or saved is also shown in the profile manager, and a failed save is tried again at the next discovery.
- A CLI update can change these settings. Repeat the real check after an update. An ignored setting leads to more context, except `sandbox`, which must be checked separately.
- **Real check on 2026-12-25** (`claude` 2.1.357, Sonnet, low effort, this repository, arguments from `build_claude_args`): a Full session started with 55,300 tokens. A lean session in Sandbox mode that typed a hidden skill started with 34,459, including the body of that skill. The `instructions` attachment had the same size in both (35,637 characters). `init` still listed all hidden skills, and the hidden skill ran. `disableClaudeAiConnectors` removed all nine connectors without `--strict-mcp-config`. There was one `--settings` flag and `sandbox_enabled` was true, but the user's own settings also enable the sandbox, so that value alone does not prove that the flag did it.
