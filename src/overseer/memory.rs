//! Overseer memory policy: pure functions for normalization, deduplication,
//! caps, expiry and snapshot/worker rendering.

use chrono::{DateTime, Local, NaiveDate, Utc};
use std::fmt::Write;

use crate::model::MemoryEntry;

/// Longest note an overseer `Remember` or `ReplaceMemory` action may store.
pub const MAX_NOTE_CHARS: usize = 300;
/// Longest note a user may save from the Memory tab.
pub const MAX_USER_NOTE_CHARS: usize = 2000;
/// Unlocked note count at which snapshots show a maintenance directive.
pub const SOFT_NOTES: usize = 15;
/// Maximum unlocked notes an overseer may hold before `Remember` is rejected.
pub const HARD_NOTES: usize = 25;
/// Maximum unlocked bytes an overseer may hold before `Remember` is rejected.
pub const UNLOCKED_BUDGET_BYTES: usize = 2560; // 2.5 KB
/// Locked byte threshold above which the Memory tab shows a warning color.
pub const LOCKED_WARN_BYTES: usize = 1536; // 1.5 KB
/// Age (since `updated_at`) after which unlocked notes auto-expire when enabled.
pub const MEMORY_TTL_DAYS: i64 = 45;
/// Maximum `Remember` actions allowed per overseer reply.
pub const MAX_REMEMBER_PER_REPLY: usize = 2;
/// Maximum bytes for the memory section of an overseer snapshot.
pub const SNAPSHOT_MEMORY_MAX_BYTES: usize = 4096; // 4 KB
/// Maximum bytes of user notes appended to a worker's system prompt.
pub const WORKER_NOTES_MAX_BYTES: usize = 2048; // 2 KB

/// Collapses all whitespace to single spaces and strips one or more leading
/// `YYYY-MM-DD` date prefixes (e.g. doubled dates like `2026-12-18 2026-12-18`).
pub fn normalize_note(raw: &str) -> String {
    let flat = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    strip_leading_dates(&flat).trim().to_string()
}

/// Strips one or more leading valid `YYYY-MM-DD` prefixes separated by whitespace.
pub fn strip_leading_dates(mut s: &str) -> &str {
    loop {
        let trimmed = s.trim_start();
        if let Some(candidate) = trimmed.get(..10) {
            if candidate.is_ascii() && NaiveDate::parse_from_str(candidate, "%Y-%m-%d").is_ok() {
                let rest = &trimmed[10..];
                if rest.is_empty() {
                    return "";
                }
                if rest.starts_with(char::is_whitespace) {
                    s = rest.trim_start();
                    continue;
                }
            }
        }
        return trimmed;
    }
}

/// True if `a` and `b` normalize to the same text or one contains the other
/// (case-insensitive). Empty strings never match.
pub fn is_duplicate(a: &str, b: &str) -> bool {
    let na = normalize_note(a).to_lowercase();
    let nb = normalize_note(b).to_lowercase();
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    na == nb || na.contains(&nb) || nb.contains(&na)
}

/// Validates and normalizes an overseer `Remember` note against `existing`.
pub fn check_remember(existing: &[MemoryEntry], raw: &str) -> Result<String, String> {
    let note = normalize_note(raw);
    if note.is_empty() {
        return Err("note must not be empty".to_string());
    }
    let char_count = note.chars().count();
    if char_count > MAX_NOTE_CHARS {
        return Err(format!(
            "note too long ({char_count} chars, max {MAX_NOTE_CHARS}); shorten it"
        ));
    }
    if let Some(dup) = existing.iter().find(|e| is_duplicate(&e.note, &note)) {
        return Err(format!(
            "duplicate of #{}; use ReplaceMemory to update or skip it",
            dup.id
        ));
    }
    let unlocked_count = existing.iter().filter(|e| !e.locked).count();
    if unlocked_count >= HARD_NOTES {
        return Err(format!(
            "memory full ({unlocked_count}/{HARD_NOTES} notes): ReplaceMemory or ForgetMemory first"
        ));
    }
    let unlocked_bytes: usize = existing
        .iter()
        .filter(|e| !e.locked)
        .map(|e| e.note.len())
        .sum();
    if unlocked_bytes + note.len() > UNLOCKED_BUDGET_BYTES {
        return Err(format!(
            "memory budget full ({:.1}/{:.1} KB): ReplaceMemory or ForgetMemory first",
            unlocked_bytes as f64 / 1024.0,
            UNLOCKED_BUDGET_BYTES as f64 / 1024.0
        ));
    }
    Ok(note)
}

/// Validates and normalizes an overseer `ReplaceMemory` note for `target_id`.
/// Allows shrinking or equal-byte edits while over budget so consolidation can
/// proceed, but rejects edits that grow unlocked memory past [`UNLOCKED_BUDGET_BYTES`].
pub fn check_replace(
    existing: &[MemoryEntry],
    target_id: i64,
    raw: &str,
) -> Result<String, String> {
    let note = normalize_note(raw);
    if note.is_empty() {
        return Err("note must not be empty".to_string());
    }
    let char_count = note.chars().count();
    if char_count > MAX_NOTE_CHARS {
        return Err(format!(
            "note too long ({char_count} chars, max {MAX_NOTE_CHARS}); shorten it"
        ));
    }
    if let Some(dup) = existing
        .iter()
        .find(|e| e.id != target_id && is_duplicate(&e.note, &note))
    {
        return Err(format!(
            "duplicate of #{}; use ForgetMemory or merge them",
            dup.id
        ));
    }
    let unlocked_bytes: usize = existing
        .iter()
        .filter(|e| !e.locked)
        .map(|e| e.note.len())
        .sum();
    let old_bytes = existing
        .iter()
        .find(|e| e.id == target_id && !e.locked)
        .map(|e| e.note.len())
        .unwrap_or(0);
    let new_bytes = note.len();
    let new_total = unlocked_bytes.saturating_sub(old_bytes) + new_bytes;
    if new_bytes > old_bytes && new_total > UNLOCKED_BUDGET_BYTES {
        return Err(format!(
            "memory budget full ({:.1}/{:.1} KB): shorten note or ForgetMemory first",
            new_total as f64 / 1024.0,
            UNLOCKED_BUDGET_BYTES as f64 / 1024.0
        ));
    }
    Ok(note)
}

/// True if `entry` is unlocked and older than `ttl_days` relative to `now`.
pub fn expired(entry: &MemoryEntry, now: DateTime<Utc>, ttl_days: i64) -> bool {
    !entry.locked && (now - entry.updated_at) > chrono::Duration::days(ttl_days)
}

/// Renders the structured Memory section for an overseer snapshot, capped at
/// [`SNAPSHOT_MEMORY_MAX_BYTES`].
pub fn render_for_snapshot(entries: &[MemoryEntry], auto_prune: bool) -> String {
    let unlocked_count = entries.iter().filter(|e| !e.locked).count();
    let unlocked_bytes: usize = entries
        .iter()
        .filter(|e| !e.locked)
        .map(|e| e.note.len())
        .sum();
    let locked_count = entries.len() - unlocked_count;
    let locked_bytes: usize = entries
        .iter()
        .filter(|e| e.locked)
        .map(|e| e.note.len())
        .sum();
    let ttl = if auto_prune {
        format!("auto-removal after {MEMORY_TTL_DAYS} days")
    } else {
        "auto-removal off".to_string()
    };

    let mut out = String::new();
    let _ = write!(
        out,
        "Memory {unlocked_count}/{HARD_NOTES} notes, {:.1}/{:.1} KB, {ttl}",
        unlocked_bytes as f64 / 1024.0,
        UNLOCKED_BUDGET_BYTES as f64 / 1024.0,
    );
    if locked_count > 0 {
        let _ = write!(
            out,
            " (+{locked_count} locked, {:.1} KB)",
            locked_bytes as f64 / 1024.0
        );
    }
    out.push('\n');

    if unlocked_count >= SOFT_NOTES || unlocked_bytes * 5 >= UNLOCKED_BUDGET_BYTES * 4 {
        out.push_str(
            "  MAINTENANCE REQUIRED: merge or drop notes with ReplaceMemory/ForgetMemory before other work.\n",
        );
    }

    if entries.is_empty() {
        out.push_str("  (empty)\n");
        return out;
    }

    let omitted_marker = "  (older notes omitted)\n";
    let mut omitted = false;
    for entry in entries {
        let date = entry.updated_at.with_timezone(&Local).format("%Y-%m-%d");
        let lock_tag = if entry.locked { " [locked]" } else { "" };
        let line = format!("  #{} {date}{lock_tag} {}\n", entry.id, entry.note);
        if out.len() + line.len() + omitted_marker.len() > SNAPSHOT_MEMORY_MAX_BYTES {
            omitted = true;
            break;
        }
        out.push_str(&line);
    }
    if omitted {
        out.push_str(omitted_marker);
    }
    out
}

/// Formats user notes for a worker's system prompt, keeping the newest notes
/// within [`WORKER_NOTES_MAX_BYTES`] (oldest dropped from the prompt only).
pub fn format_worker_notes(entries: &[MemoryEntry]) -> Option<String> {
    if entries.is_empty() {
        return None;
    }
    let header = "## Notes from the user (keep in mind)\n\n";
    let mut sorted: Vec<&MemoryEntry> = entries.iter().collect();
    sorted.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| b.id.cmp(&a.id))
    });

    let mut chosen = Vec::new();
    let mut used = header.len();
    for entry in sorted {
        let line = format!("- {}\n", entry.note.trim().replace('\n', " "));
        if used + line.len() > WORKER_NOTES_MAX_BYTES {
            continue;
        }
        used += line.len();
        chosen.push(line);
    }
    if chosen.is_empty() {
        return None;
    }
    chosen.reverse();
    let mut out = String::from(header);
    for line in chosen {
        out.push_str(&line);
    }
    Some(out.trim_end().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MemorySource;
    use chrono::Duration;
    use uuid::Uuid;

    fn entry(id: i64, note: &str, locked: bool, days_ago: i64) -> MemoryEntry {
        let ts = Utc::now() - Duration::days(days_ago);
        MemoryEntry {
            id,
            agent_id: Uuid::nil(),
            note: note.to_string(),
            locked,
            source: if locked {
                MemorySource::User
            } else {
                MemorySource::Overseer
            },
            created_at: ts,
            updated_at: ts,
        }
    }

    #[test]
    fn normalize_collapses_whitespace_and_strips_leading_dates() {
        assert_eq!(
            normalize_note("  2026-12-18   2026-12-18   prefer\n\tclaude  "),
            "prefer claude"
        );
        assert_eq!(normalize_note("2026-12-18"), "");
        assert_eq!(
            normalize_note("2026-99-99 not a date"),
            "2026-99-99 not a date"
        );
    }

    #[test]
    fn duplicate_checks_equality_and_containment() {
        assert!(is_duplicate("User prefers claude", "user prefers claude"));
        assert!(is_duplicate(
            "2026-12-18 User prefers claude for reviews",
            "prefers claude"
        ));
        assert!(is_duplicate("2026-12-18 日本語のメモ", "日本語のメモ"));
        assert!(!is_duplicate("日本語のメモ", "別の内容です"));
        assert!(!is_duplicate("alpha", "beta"));
        assert!(!is_duplicate("", "alpha"));
    }

    #[test]
    fn utf8_straddling_byte_10_does_not_panic() {
        // 3-byte CJK chars: byte 10 sits inside the 4th character ('の', bytes 9..12).
        let cjk = "日本語のメモ";
        assert!(!cjk.is_char_boundary(10));
        assert_eq!(normalize_note(cjk), cjk);
        assert_eq!(normalize_note("2026-12-18 日本語のメモ"), cjk);
        assert!(is_duplicate(cjk, "日本語"));
        assert_eq!(check_remember(&[], cjk).unwrap(), cjk);
    }

    #[test]
    fn check_remember_enforces_caps_and_ignores_locked_notes() {
        assert!(check_remember(&[], "   \n  ").is_err());
        assert!(check_remember(&[], "2026-12-18").is_err());
        assert!(check_remember(&[], &"x".repeat(MAX_NOTE_CHARS + 1)).is_err());
        assert!(check_remember(&[], &"é".repeat(MAX_NOTE_CHARS)).is_ok());

        let existing = vec![entry(1, "User prefers claude", false, 0)];
        let dup = check_remember(&existing, "prefers claude").unwrap_err();
        assert!(dup.contains("#1"), "{dup}");

        // 25 unlocked notes -> hard cap reached.
        let full: Vec<MemoryEntry> = (1..=HARD_NOTES as i64)
            .map(|i| entry(i, &format!("unique-note-{i:03}"), false, 0))
            .collect();
        let err = check_remember(&full, "brand new fact").unwrap_err();
        assert!(err.contains("25/25"), "{err}");

        // Locked notes do not count toward HARD_NOTES or UNLOCKED_BUDGET_BYTES.
        let locked: Vec<MemoryEntry> = (1..=30)
            .map(|i| {
                entry(
                    i,
                    &format!("locked-item-{i:03}-{}", "z".repeat(120)),
                    true,
                    0,
                )
            })
            .collect();
        assert!(check_remember(&locked, "unlocked fact").is_ok());

        // Byte budget cap on unlocked notes (10 * 255 = 2550 bytes; +13 > 2560).
        let heavy: Vec<MemoryEntry> = (1..=10)
            .map(|i| entry(i, &format!("h{i:02}-{}", "a".repeat(251)), false, 0))
            .collect();
        let err = check_remember(&heavy, "one more fact").unwrap_err();
        assert!(err.contains("budget full"), "{err}");
    }

    #[test]
    fn check_replace_enforces_byte_budget_while_allowing_shrinking() {
        // Over budget (~2.8 KB): shrinking or equal-byte replace succeeds; growing fails.
        let mut full: Vec<MemoryEntry> = (1..=HARD_NOTES as i64)
            .map(|i| entry(i, &format!("fact-{i:03}-{}", "b".repeat(110)), false, 0))
            .collect();
        full.push(entry(99, "User prefers claude", false, 0));
        assert!(check_replace(&full, 99, "User prefers").is_ok());
        assert!(check_replace(&full, 99, "User prefers codecs").is_ok());
        let err = check_replace(&full, 99, "User prefers claude for reviews").unwrap_err();
        assert!(err.contains("budget full"), "{err}");
        assert!(check_replace(&full, 99, "fact-001").is_err());

        // Under budget (2500 bytes): growing within budget succeeds; past budget fails.
        let mut near_cap: Vec<MemoryEntry> = (1..=9)
            .map(|i| entry(i, &format!("item-{i:02}-{}", "a".repeat(258)), false, 0))
            .collect();
        // 9 * 266 = 2394 bytes; target is 106 bytes -> total = 2500 bytes.
        near_cap.push(entry(50, &format!("t-{}", "c".repeat(104)), false, 0));
        // 166 bytes -> total 2560 (exact budget limit, allowed).
        assert!(check_replace(&near_cap, 50, &format!("t-{}", "c".repeat(164))).is_ok());
        // 167 bytes -> total 2561 (over budget, rejected).
        let err = check_replace(&near_cap, 50, &format!("t-{}", "c".repeat(165))).unwrap_err();
        assert!(err.contains("budget full"), "{err}");
    }

    #[test]
    fn expired_respects_lock_and_ttl() {
        let now = Utc::now();
        assert!(expired(
            &entry(1, "old", false, MEMORY_TTL_DAYS + 1),
            now,
            MEMORY_TTL_DAYS
        ));
        assert!(!expired(
            &entry(2, "locked old", true, MEMORY_TTL_DAYS + 10),
            now,
            MEMORY_TTL_DAYS
        ));
        assert!(!expired(
            &entry(3, "fresh", false, MEMORY_TTL_DAYS - 1),
            now,
            MEMORY_TTL_DAYS
        ));
    }

    #[test]
    fn render_for_snapshot_shows_header_directive_and_caps_bytes() {
        let empty = render_for_snapshot(&[], true);
        assert!(empty.contains("Memory 0/25 notes, 0.0/2.5 KB, auto-removal after 45 days"));
        assert!(empty.contains("(empty)"));
        assert!(!empty.contains("MAINTENANCE REQUIRED"));

        let off = render_for_snapshot(&[], false);
        assert!(off.contains("auto-removal off"));

        let entries: Vec<MemoryEntry> = (1..=SOFT_NOTES as i64)
            .map(|i| entry(i, &format!("note-{i}"), i == 1, 0))
            .collect();
        let soft = render_for_snapshot(&entries, true);
        assert!(soft.contains("14/25 notes"));
        assert!(soft.contains("(+1 locked"));
        assert!(soft.contains("[locked]"));

        let entries_soft: Vec<MemoryEntry> = (1..=SOFT_NOTES as i64)
            .map(|i| entry(i, &format!("note-{i}"), false, 0))
            .collect();
        assert!(render_for_snapshot(&entries_soft, true).contains("MAINTENANCE REQUIRED"));

        let huge: Vec<MemoryEntry> = (1..=40)
            .map(|i| entry(i, &format!("big-{i:02}-{}", "c".repeat(200)), true, 0))
            .collect();
        let capped = render_for_snapshot(&huge, true);
        assert!(
            capped.len() <= SNAPSHOT_MEMORY_MAX_BYTES,
            "len {}",
            capped.len()
        );
        assert!(capped.contains("(older notes omitted)"));
    }

    #[test]
    fn format_worker_notes_keeps_newest_within_cap() {
        assert!(format_worker_notes(&[]).is_none());
        let old = entry(1, &"o".repeat(1200), true, 10);
        let mid = entry(2, &"m".repeat(1200), true, 5);
        let new = entry(3, "latest note", true, 1);
        let rendered = format_worker_notes(&[old, mid, new]).unwrap();
        assert!(rendered.starts_with("## Notes from the user (keep in mind)"));
        assert!(rendered.contains("latest note"));
        assert!(rendered.contains(&"m".repeat(100)));
        assert!(!rendered.contains(&"o".repeat(100)));
        assert!(rendered.len() <= WORKER_NOTES_MAX_BYTES);
    }
}
