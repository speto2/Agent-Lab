use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::model::rule_names;
use crate::runtime::slash::dir_paths;

const SKIPPED_FOLDERS: [&str; 3] = [".git", "target", "node_modules"];
const MAX_GLOB_ALTERNATIVES: usize = 256;

pub fn read_rule_mentions(
    user_claude_dir: &Path,
    lab_roots: &[PathBuf],
) -> Option<BTreeSet<String>> {
    let mut names = rule_names(&read_or_empty_if_missing(&user_claude_dir.join("CLAUDE.md")).ok()?);
    let roots: BTreeSet<&PathBuf> = lab_roots.iter().collect();
    for file in roots
        .iter()
        .flat_map(|root| [root.join("CLAUDE.md"), root.join("AGENTS.md")])
    {
        names.extend(rule_names(
            &read_or_empty_if_missing(&file).unwrap_or_default(),
        ));
    }

    let mut scoped = Vec::new();
    for file in rule_files(user_claude_dir, &roots) {
        let text = read_or_empty_if_missing(&file).unwrap_or_default();
        let globs = scope_globs(&text);
        if globs.is_empty() {
            names.extend(rule_names(&text));
        } else {
            scoped.push((globs, rule_names(&text)));
        }
    }
    let wanted = scoped.iter().flat_map(|(globs, _)| globs.clone()).collect();
    let unmatched = unmatched_globs(&roots, wanted);
    names.extend(
        scoped
            .into_iter()
            .filter(|(globs, _)| globs.iter().any(|glob| !unmatched.contains(glob)))
            .flat_map(|(_, names)| names),
    );
    Some(names)
}

fn read_or_empty_if_missing(path: &Path) -> std::io::Result<String> {
    match std::fs::read_to_string(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(e) => {
            tracing::warn!("Cannot read {}: {e}", path.display());
            Err(e)
        }
        text => text,
    }
}

fn rule_files(user_claude_dir: &Path, roots: &BTreeSet<&PathBuf>) -> Vec<PathBuf> {
    let mut folders = vec![user_claude_dir.join("rules")];
    folders.extend(roots.iter().map(|root| root.join(".claude/rules")));
    let mut visited = BTreeSet::new();
    let mut files = Vec::new();
    while let Some(folder) = folders.pop() {
        if !visited.insert(folder.canonicalize().unwrap_or_else(|_| folder.clone())) {
            continue;
        }
        for path in dir_paths(&folder) {
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|ext| ext == "md") {
                files.push(path);
            }
        }
    }
    files
}

fn unmatched_globs(roots: &BTreeSet<&PathBuf>, mut globs: BTreeSet<String>) -> BTreeSet<String> {
    for root in roots {
        let mut folders = vec![root.to_path_buf()];
        while let Some(folder) = folders.pop() {
            if globs.is_empty() {
                return globs;
            }
            for path in dir_paths(&folder) {
                let is_real_folder = path.symlink_metadata().is_ok_and(|meta| meta.is_dir());
                if is_real_folder {
                    let name = path.file_name().unwrap_or_default();
                    if !SKIPPED_FOLDERS.iter().any(|skipped| name == *skipped) {
                        folders.push(path);
                    }
                } else if let Ok(relative) = path.strip_prefix(root) {
                    let relative = relative.to_string_lossy();
                    globs.retain(|glob| !glob_matches(glob, &relative));
                }
            }
        }
    }
    globs
}

fn scope_globs(text: &str) -> Vec<String> {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    if lines.next().map(str::trim) != Some("---") {
        return Vec::new();
    }
    let mut block = lines.take_while(|line| line.trim() != "---");
    let Some(inline) = block.find_map(|line| line.strip_prefix("paths:")) else {
        return Vec::new();
    };
    let inline = without_comment(inline);
    let values: Vec<&str> = if inline.is_empty() {
        block
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map_while(|line| line.strip_prefix('-'))
            .map(without_comment)
            .collect()
    } else {
        let list = inline.strip_prefix('[').and_then(|l| l.strip_suffix(']'));
        split_outside_braces(list.unwrap_or(inline))
    };
    values
        .into_iter()
        .map(|value| value.trim().trim_matches(['"', '\'']).to_string())
        .filter(|glob| !glob.is_empty())
        .flat_map(|glob| brace_alternatives(&glob))
        .collect()
}

fn without_comment(value: &str) -> &str {
    value.split(" #").next().unwrap_or_default().trim()
}

fn glob_matches(glob: &str, path: &str) -> bool {
    let segments: Vec<&str> = path.split('/').collect();
    let glob = glob.trim_start_matches("./").trim_start_matches('/');
    let whole_folder = glob.ends_with('/').then_some("**");
    let parts = glob.trim_end_matches('/').split('/').chain(whole_folder);
    matches_sequence(
        parts,
        &segments,
        |p| *p == "**",
        |p, s| segment_matches(p, s),
    )
}

fn segment_matches(pattern: &str, name: &str) -> bool {
    let name: Vec<char> = name.chars().collect();
    let is_wildcard = |p: &char| *p == '*';
    matches_sequence(pattern.chars(), &name, is_wildcard, |p, c| {
        *p == '?' || p == c
    })
}

fn matches_sequence<P, T>(
    pattern: impl Iterator<Item = P>,
    items: &[T],
    is_wildcard: impl Fn(&P) -> bool,
    matches_one: impl Fn(&P, &T) -> bool,
) -> bool {
    let mut reachable = vec![false; items.len() + 1];
    reachable[0] = true;
    for part in pattern {
        if is_wildcard(&part) {
            let first = reachable.iter().position(|r| *r).unwrap_or(items.len() + 1);
            reachable[first..].fill(true);
        } else {
            for n in (0..items.len()).rev() {
                reachable[n + 1] = reachable[n] && matches_one(&part, &items[n]);
            }
            reachable[0] = false;
        }
    }
    reachable[items.len()]
}

fn brace_alternatives(glob: &str) -> Vec<String> {
    let mut pending = vec![glob.to_string()];
    let mut done = Vec::new();
    while let Some(glob) = pending.pop() {
        if done.len() + pending.len() >= MAX_GLOB_ALTERNATIVES {
            tracing::warn!("Too many alternatives in a rule path; some are ignored: {glob}");
            break;
        }
        match brace_group(&glob) {
            Some((before, group, after)) => pending.extend(
                split_outside_braces(group)
                    .into_iter()
                    .map(|choice| format!("{before}{choice}{after}")),
            ),
            None => done.push(glob),
        }
    }
    done
}

fn brace_group(glob: &str) -> Option<(&str, &str, &str)> {
    let open = glob.find('{')?;
    let mut depth = 0usize;
    for (i, c) in glob[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            let close = open + i;
            return Some((&glob[..open], &glob[open + 1..close], &glob[close + 1..]));
        }
    }
    None
}

fn split_outside_braces(text: &str) -> Vec<&str> {
    let mut depth = 0usize;
    text.split(|c| {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        c == ',' && depth == 0
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{logs_of, set, TempTree};
    use super::*;

    fn mentions(files: &[(&str, &str)]) -> Option<BTreeSet<String>> {
        let tree = TempTree::new(files);
        read_rule_mentions(&tree.0.join("home"), &[tree.0.join("lab")])
    }

    #[test]
    fn missing_folders_give_no_mentions() {
        let nowhere = std::env::temp_dir().join("agent-lab-rules-missing");
        let logs = logs_of(|| {
            let found = read_rule_mentions(&nowhere, &[nowhere.join("lab")]);
            assert_eq!(found, Some(BTreeSet::new()));
        });
        assert_eq!(logs, "");
    }

    #[test]
    fn the_global_claude_md_counts_without_any_lab() {
        let tree = TempTree::new(&[("CLAUDE.md", "Invoke the `caveman` skill, then **pr**.")]);
        assert_eq!(
            read_rule_mentions(&tree.0, &[]),
            Some(set(&["caveman", "pr"]))
        );
    }

    #[test]
    fn global_rules_are_read_from_nested_folders() {
        let found = mentions(&[
            ("home/rules/top.md", "Use **planner**."),
            ("home/rules/ecc/common/agents.md", "Use **tdd-guide**."),
            ("home/rules/ecc/notes.txt", "Use **not-markdown**."),
        ]);
        assert_eq!(found, Some(set(&["planner", "tdd-guide"])));
    }

    #[test]
    fn lab_instructions_and_lab_rules_count() {
        let found = mentions(&[
            ("lab/CLAUDE.md", "Use `one`."),
            ("lab/AGENTS.md", "Use `two`."),
            ("lab/.claude/rules/deep/three.md", "Use `three`."),
            ("lab/README.md", "Use `readme`."),
        ]);
        assert_eq!(found, Some(set(&["one", "two", "three"])));
    }

    #[test]
    fn a_scoped_rule_counts_only_when_a_lab_has_a_matching_file() {
        let found = mentions(&[
            (
                "home/rules/rust.md",
                "---\npaths:\n  - \"**/*.rs\"\n---\nUse **rust-reviewer**.",
            ),
            (
                "home/rules/go.md",
                "---\npaths:\n  - \"**/*.go\"\n  - \"**/go.mod\"\n---\nUse **go-reviewer**.",
            ),
            (
                "lab/.claude/rules/docs.md",
                "---\npaths: docs/*.md\n---\nUse **doc-updater**.",
            ),
            ("lab/src/main.rs", ""),
            ("lab/docs/adr/deep.md", ""),
        ]);
        assert_eq!(found, Some(set(&["rust-reviewer"])));
    }

    #[test]
    fn a_match_in_any_lab_is_enough() {
        let tree = TempTree::new(&[
            (
                "home/rules/go.md",
                "---\npaths: \"**/*.go\"\n---\nUse **go-reviewer**.",
            ),
            ("lab-a/main.rs", ""),
            ("lab-b/main.go", ""),
        ]);
        let labs = [tree.0.join("lab-a"), tree.0.join("lab-b")];
        assert_eq!(
            read_rule_mentions(&tree.0.join("home"), &labs),
            Some(set(&["go-reviewer"]))
        );
    }

    #[test]
    fn files_in_git_target_and_node_modules_do_not_count() {
        let found = mentions(&[
            (
                "home/rules/js.md",
                "---\npaths: \"**/*.js\"\n---\nUse **js-reviewer**.",
            ),
            ("lab/.git/a.js", ""),
            ("lab/target/doc/b.js", ""),
            ("lab/web/node_modules/c.js", ""),
        ]);
        assert_eq!(found, Some(BTreeSet::new()));
    }

    #[test]
    fn an_unreadable_global_claude_md_is_not_the_same_as_no_mentions() {
        let found = mentions(&[
            ("home/CLAUDE.md/keep", ""),
            ("home/rules/a.md", "Use **planner**."),
        ]);
        assert_eq!(found, None);
    }

    #[test]
    fn an_unreadable_rule_is_logged_and_the_others_still_count() {
        let tree = TempTree::new(&[
            ("home/rules/good.md", "Use **planner**."),
            ("lab/CLAUDE.md/keep", ""),
        ]);
        let broken = tree.0.join("home/rules/broken.md");
        std::fs::write(&broken, [0xff, 0xfe, 0x00]).unwrap();
        let logs = logs_of(|| {
            let found = read_rule_mentions(&tree.0.join("home"), &[tree.0.join("lab")]);
            assert_eq!(found, Some(set(&["planner"])));
        });
        for path in [broken, tree.0.join("lab/CLAUDE.md")] {
            let line = format!("Cannot read {}", path.display());
            assert!(logs.contains(&line), "{logs}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn linked_rule_folders_are_followed_once() {
        let tree = TempTree::new(&[
            ("shared/a.md", "Use **planner**."),
            ("home/rules/b.md", "Use **architect**."),
        ]);
        let rules = tree.0.join("home/rules");
        std::os::unix::fs::symlink(tree.0.join("shared"), rules.join("shared")).unwrap();
        std::os::unix::fs::symlink(&rules, tree.0.join("shared/loop")).unwrap();
        assert_eq!(
            read_rule_mentions(&tree.0.join("home"), &[]),
            Some(set(&["architect", "planner"]))
        );
    }

    #[test]
    fn scope_globs_reads_lists_and_single_values() {
        let expected = set(&["src/**/*.ts", "src/**/*.tsx", "**/go.mod"]);
        for paths in [
            "paths:\n  - \"src/**/*.{ts,tsx}\"\n  - '**/go.mod'",
            "paths:\n- src/**/*.{ts,tsx} # sources\n\n- **/go.mod\nname: x",
            "name: x\npaths: [\"src/**/*.{ts,tsx}\", '**/go.mod']",
            "paths: src/**/*.{ts,tsx}, **/go.mod",
        ] {
            let text = format!("---\n{paths}\n---\n- not a path");
            let found = BTreeSet::from_iter(scope_globs(&text));
            assert_eq!(found, expected, "{paths}");
        }
        for unscoped in [
            "paths: x",
            "---\nname: x\n---\npaths: y",
            "---\npaths:\n---\n",
        ] {
            assert!(scope_globs(unscoped).is_empty(), "{unscoped}");
        }
    }

    #[test]
    fn globs_match_paths_from_the_lab_root() {
        for (glob, path) in [
            ("**/*.rs", "main.rs"),
            ("**/*.rs", "src/ui/mod.rs"),
            ("*.md", "README.md"),
            ("./src/**", "src/a/b.txt"),
            ("src/", "src/a/b.txt"),
            ("**/app/**/*.ts", "web/app/x.ts"),
            ("lib/*.j?", "lib/a.js"),
            ("**/nuxt.config.*", "nuxt.config.ts"),
            ("pages/[id].tsx", "pages/[id].tsx"),
        ] {
            assert!(glob_matches(glob, path), "{glob} should match {path}");
        }
        for (glob, path) in [
            ("*.md", "docs/a.md"),
            ("**/*.rs", "main.rst"),
            ("src/*.rs", "src/ui/mod.rs"),
            ("**/*.ts", "a.tsx"),
            ("src/**/*.ts", "lib/a.ts"),
        ] {
            assert!(!glob_matches(glob, path), "{glob} should not match {path}");
        }
    }

    #[test]
    fn braces_are_written_out_up_to_a_limit() {
        let found = BTreeSet::from_iter(brace_alternatives("{src,lib/{a,b}}/*.{ts,js}"));
        let expected = [
            "lib/a/*.js",
            "lib/a/*.ts",
            "lib/b/*.js",
            "lib/b/*.ts",
            "src/*.js",
            "src/*.ts",
        ];
        assert_eq!(found, set(&expected));
        assert_eq!(brace_alternatives("open{a"), ["open{a"]);
        let logs = logs_of(|| {
            let many = brace_alternatives(&"{a,b}".repeat(40));
            assert!(many.len() <= MAX_GLOB_ALTERNATIVES);
        });
        assert!(logs.contains("Too many alternatives"), "{logs}");
    }
}
