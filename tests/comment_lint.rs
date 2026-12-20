use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn count_rust_comment_lines(src: &str) -> usize {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    let mut count = 0;

    while i < n {
        let ch = bytes[i];

        if ch == b'r' || ch == b'b' || ch == b'c' {
            let mut j = i;
            if (ch == b'b' || ch == b'c') && j + 1 < n && bytes[j + 1] == b'r' {
                j += 1;
            }
            let prev_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            if prev_ok && bytes[j] == b'r' {
                let mut k = j + 1;
                let mut hashes = 0usize;
                while k < n && bytes[k] == b'#' {
                    hashes += 1;
                    k += 1;
                }
                if k < n && bytes[k] == b'"' {
                    k += 1;
                    while k < n {
                        if bytes[k] == b'"' {
                            let mut h = 0;
                            while h < hashes && k + 1 + h < n && bytes[k + 1 + h] == b'#' {
                                h += 1;
                            }
                            if h == hashes {
                                k += 1 + hashes;
                                break;
                            }
                        }
                        k += 1;
                    }
                    i = k;
                    continue;
                }
            }
            if prev_ok && (ch == b'b' || ch == b'c') && i + 1 < n && bytes[i + 1] == b'"' {
                i += 2;
                while i < n {
                    if bytes[i] == b'\\' {
                        i = (i + 2).min(n);
                        continue;
                    }
                    if bytes[i] == b'"' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
        }

        if ch == b'"' {
            i += 1;
            while i < n {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(n);
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }

        if ch == b'\'' {
            if i + 1 < n && bytes[i + 1] == b'\\' {
                let mut k = i + 2;
                while k < n && bytes[k] != b'\'' && bytes[k] != b'\n' {
                    k += 1;
                }
                if k < n && bytes[k] == b'\'' {
                    i = k + 1;
                    continue;
                }
            } else if i + 2 < n && bytes[i + 2] == b'\'' {
                i += 3;
                continue;
            }
            i += 1;
            continue;
        }

        if ch == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            count += 1;
            i += 2;
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        if ch == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            let mut depth = 1usize;
            let mut newlines = 0usize;
            i += 2;
            while i < n && depth > 0 {
                if bytes[i] == b'\n' {
                    newlines += 1;
                    i += 1;
                } else if bytes[i] == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < n && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            count += newlines + 1;
            continue;
        }

        i += 1;
    }

    count
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    if !dir.exists() {
        return;
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .expect("read_dir failed")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

#[test]
fn comment_ratchet_enforces_no_new_comments() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let ratchet_path = root.join(".comment-ratchet.json");
    let raw = fs::read_to_string(&ratchet_path)
        .expect("missing .comment-ratchet.json at repository root");
    let budgets: BTreeMap<String, usize> =
        serde_json::from_str(&raw).expect("invalid .comment-ratchet.json");

    let mut files = Vec::new();
    collect_rs_files(&root.join("src"), &mut files);
    collect_rs_files(&root.join("tests"), &mut files);

    let mut actual: BTreeMap<String, usize> = BTreeMap::new();
    for path in files {
        let rel = path
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let src = fs::read_to_string(&path).expect("failed to read rust source");
        actual.insert(rel, count_rust_comment_lines(&src));
    }

    let mut errors = Vec::new();

    for (rel, &count) in &actual {
        let allowed = budgets.get(rel).copied().unwrap_or(0);
        if count > allowed {
            errors.push(format!(
                "{rel}: {count} comment line(s), budget is {allowed} (new comments are banned; use ADRs in docs/adr/ for decision records)"
            ));
        } else if count < allowed {
            errors.push(format!(
                "{rel}: {count} comment line(s) < budget {allowed}; run `python3 scripts/comment_ratchet.py tighten` to lock in progress"
            ));
        }
    }

    for (rel, &allowed) in &budgets {
        if allowed == 0 {
            errors.push(format!(
                "{rel}: remove zero-budget entry from .comment-ratchet.json"
            ));
        } else if !actual.contains_key(rel) {
            errors.push(format!(
                "{rel}: file no longer exists; run `python3 scripts/comment_ratchet.py tighten`"
            ));
        }
    }

    assert!(
        errors.is_empty(),
        "Comment ratchet lint failed:\n  - {}",
        errors.join("\n  - ")
    );
}

#[test]
fn comment_scanner_ignores_strings_and_char_literals() {
    let sample = r###"
fn demo<'a>() {
    let url = "https://example.com /* not a comment */";
    let raw = r#"// also not a comment"#;
    let slash = '/';
    let _ = (url, raw, slash);
}
"###;
    assert_eq!(count_rust_comment_lines(sample), 0);

    let with_comments = "let x = 1; // inline\n/// doc\n/* a\n/* nested */\nb */\n";
    assert_eq!(count_rust_comment_lines(with_comments), 5);
}
