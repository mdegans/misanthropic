//! Shared filesystem helpers for the client-executed predefined tools whose
//! model commands operate on files — [`memory`](super::memory) (and other
//! file-oriented backends to come). The load-bearing, copy-hostile pieces
//! (path-jailing, line numbering, unique-match finding, line insertion) live
//! here so each backend keeps only its own tool-specific error strings and
//! directory presentation.
//!
//! All but [`symlink_below`] is pure (no I/O, no async): each function takes an
//! already-read string or a path and returns plain data, leaving the typed
//! errors and trained, model-facing strings to the caller.

use std::path::{Component, Path, PathBuf};

/// Map a model-supplied `path` onto `root`, returning `None` if it would escape
/// the jail (via `..`, an absolute path, or a virtual-root lookalike). This is
/// by the text of the path alone: see [`symlink_below`] for the rest.
///
/// `virtual_root` is the wire root the model addresses files under when the
/// tool uses one (the memory tool's `/memories`); pass `None` when paths are
/// taken as plain root-relative (the text editor). A matched `virtual_root` is
/// stripped; an absolute path that is *not* under it is rejected.
pub(crate) fn resolve_jailed(
    root: &Path,
    path: &str,
    virtual_root: Option<&str>,
) -> Option<PathBuf> {
    let rel: &str = match virtual_root {
        Some(vroot) => match path.strip_prefix(vroot) {
            // Exactly the root, e.g. "/memories".
            Some("") => "",
            // "/memories/foo" → "foo".
            Some(rest) if rest.starts_with('/') => rest.trim_start_matches('/'),
            // A "/memoriesX" lookalike (or any other absolute path): escape.
            _ if path.starts_with('/') => return None,
            // A relative path is taken as-is, under the root.
            None => path,
            // strip_prefix matched yet `path` is absolute — caught just above.
            Some(_) => return None,
        },
        // No virtual root: paths are root-relative; reject absolutes.
        None if path.starts_with('/') => return None,
        None => path,
    };
    // Any non-`Normal` component (`..`, a root, a drive prefix) could climb out
    // of `root`, so refuse before joining.
    Path::new(rel)
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        .then(|| root.join(rel))
}

/// The first symbolic link on the way from `root` to `path`, `path` itself
/// included, whether it leads anywhere or not. `root` may be one, or be under
/// one: it is the caller's. `None` if `path` is not under it.
///
/// Whoever else writes below `root` can put a link there right after this has
/// looked.
pub(crate) async fn symlink_below(
    root: &Path,
    path: &Path,
) -> std::io::Result<Option<PathBuf>> {
    use std::io::ErrorKind::{NotADirectory, NotFound};

    let mut at = root.to_path_buf();
    for part in path.strip_prefix(root).unwrap_or(Path::new("")) {
        at.push(part);
        match tokio::fs::symlink_metadata(&at).await {
            Ok(meta) if meta.is_symlink() => return Ok(Some(at)),
            Ok(_) => {}
            // Then there is nothing below it either.
            Err(e) if matches!(e.kind(), NotFound | NotADirectory) => break,
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// Render `content` with 6-wide, right-aligned, 1-indexed line numbers and a
/// tab separator — the coordinate system the model writes `insert` and
/// `str_replace` against. An optional inclusive 1-indexed `[start, end]` range
/// trims the output (clamped so `start >= 1`).
pub(crate) fn with_line_numbers(
    content: &str,
    range: Option<[u64; 2]>,
) -> String {
    let (start, end) = match range {
        Some([start, end]) => (start.max(1), end),
        None => (1, u64::MAX),
    };
    content
        .lines()
        .enumerate()
        .map(|(i, line)| (i as u64 + 1, line))
        .filter(|(n, _)| *n >= start && *n <= end)
        .map(|(n, line)| format!("{n:6}\t{line}\n"))
        .collect()
}

/// [`with_line_numbers`], for at most `max` characters of the file's own text
/// (from the start of `range`, which it chooses first). Cuts at a line's end,
/// unless the first line alone is too long, and says in a last line what was
/// left out and how to read on.
#[cfg_attr(not(feature = "text-editor-fs"), allow(dead_code))]
pub(crate) fn with_line_numbers_capped(
    content: &str,
    range: Option<[u64; 2]>,
    max: usize,
) -> String {
    let n_lines = content.lines().count() as u64;
    let [start, end] = range.unwrap_or([1, u64::MAX]);
    let (start, end) = (start.max(1), end.min(n_lines));
    let shown = content
        .lines()
        .skip(usize::try_from(start - 1).unwrap_or(usize::MAX))
        .take((end + 1).saturating_sub(start) as usize)
        // Each line with the line break before it, if any.
        .scan(None, |used: &mut Option<usize>, line| {
            let before = used.map_or(0, |used| used + 1);
            *used = Some(before + line.chars().count());
            *used
        })
        .take_while(|used| *used <= max)
        .count() as u64;
    if start > end || start + shown > end {
        return with_line_numbers(content, Some([start, end]));
    }

    let next = start + shown;
    if shown > 0 {
        let lines = with_line_numbers(content, Some([start, next - 1]));
        return format!(
            "{lines}[Cut at the limit of {max} characters: lines {next} to \
             {end} are not shown. To read on, view with view_range \
             [{next}, {end}].]\n"
        );
    }
    let line = content.lines().nth(start as usize - 1).unwrap_or_default();
    let head: String = line.chars().take(max).collect();
    let rest = match next < end {
        true => format!(
            " To read on after it, view with view_range [{}, {end}].",
            next + 1
        ),
        false => String::new(),
    };
    format!(
        "{start:6}\t{head}\n[Cut at the limit of {max} characters: line \
         {start} has {}, too many to view whole.{rest}]\n",
        line.chars().count()
    )
}

/// The 1-indexed line numbers at which `needle` occurs verbatim in `content`.
/// None (`[]`), unique (one entry), or ambiguous (several) drives the caller's
/// `str_replace` branch and its error message.
pub(crate) fn match_lines(content: &str, needle: &str) -> Vec<usize> {
    let mut breaks = content.match_indices('\n').map(|(at, _)| at).peekable();
    let mut line = 1;
    content
        .match_indices(needle)
        .map(|(offset, _)| {
            // One pass over the file for all matches, which may be as many as
            // it has characters.
            while breaks.next_if(|at| *at < offset).is_some() {
                line += 1;
            }
            line
        })
        .collect()
}

/// Insert `text` after (0-indexed-from-top) line `insert_line` (`0` =
/// beginning), returning the rewritten content, or `None` if `insert_line`
/// exceeds the file's line count. `text` becomes whole lines, ended as the
/// file's first line is (`\r\n` or `\n`); nothing else changes, but that a
/// last line without an ending gets one if `text` follows it.
pub(crate) fn insert_after(
    content: &str,
    insert_line: u64,
    text: &str,
) -> Option<String> {
    let insert_line = usize::try_from(insert_line).ok()?;
    let lines: Vec<&str> = content.split_inclusive('\n').collect();
    let (before, after) = lines.split_at_checked(insert_line)?;
    let (before, after) = (before.concat(), after.concat());

    let ending = match lines.first() {
        Some(line) if line.ends_with("\r\n") => "\r\n",
        _ => "\n",
    };
    let text = text.replace("\r\n", "\n");
    let text = text.strip_suffix('\n').unwrap_or(&text);
    let text = text.replace('\n', ending);
    let gap = match before.is_empty() || before.ends_with('\n') {
        true => "",
        false => ending,
    };
    Some(format!("{before}{gap}{text}{ending}{after}"))
}

/// Why a call to one of a tool's own commands (`names`) didn't parse as `K`,
/// from the fields its `Other` arm kept. `None` if `command` isn't one, so
/// that only such a command is called unsupported.
pub(crate) fn malformed<K: serde::de::DeserializeOwned>(
    names: &[&str],
    command: &str,
    mut rest: serde_json::Map<String, serde_json::Value>,
) -> Option<serde_json::Error> {
    if !names.contains(&command) {
        return None;
    }
    rest.insert("command".into(), command.into());
    serde_json::from_value::<K>(rest.into()).err()
}

/// Normalize a wire `view_range` into the range [`with_line_numbers`] expects:
/// a negative end (`-1`) reads to the end.
pub(crate) fn normalize_range(range: Option<[i64; 2]>) -> Option<[u64; 2]> {
    range.map(|[start, end]| {
        let start = start.max(1) as u64;
        let end = if end < 0 { u64::MAX } else { end as u64 };
        [start, end]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_jailed_virtual_root() {
        let root = Path::new("/srv/notes");
        // The bare root and paths under it map onto `root`.
        assert_eq!(
            resolve_jailed(root, "/memories", Some("/memories")),
            Some(root.to_path_buf())
        );
        assert_eq!(
            resolve_jailed(root, "/memories/a.md", Some("/memories")),
            Some(root.join("a.md"))
        );
        // A relative path is taken as-is under the root.
        assert_eq!(
            resolve_jailed(root, "a.md", Some("/memories")),
            Some(root.join("a.md"))
        );
        // Escapes: traversal, a foreign absolute path, a root lookalike.
        for evil in ["/memories/../escape.md", "/etc/passwd", "/memoriesX/a"] {
            assert_eq!(
                resolve_jailed(root, evil, Some("/memories")),
                None,
                "{evil}"
            );
        }
    }

    #[test]
    fn resolve_jailed_root_relative() {
        let root = Path::new("/work");
        assert_eq!(
            resolve_jailed(root, "primes.py", None),
            Some(root.join("primes.py"))
        );
        assert_eq!(
            resolve_jailed(root, "src/lib.rs", None),
            Some(root.join("src/lib.rs"))
        );
        // Absolutes and traversal escape the jail.
        for evil in ["/etc/passwd", "../../x", "a/../../b"] {
            assert_eq!(resolve_jailed(root, evil, None), None, "{evil}");
        }
    }

    #[test]
    fn line_numbers_and_range() {
        let body = "alpha\nbeta\ngamma\n";
        assert_eq!(
            with_line_numbers(body, None),
            "     1\talpha\n     2\tbeta\n     3\tgamma\n"
        );
        assert_eq!(with_line_numbers(body, Some([2, 2])), "     2\tbeta\n");
        // A start below 1 is clamped.
        assert_eq!(with_line_numbers(body, Some([0, 1])), "     1\talpha\n");
    }

    /// The range is chosen before the cap applies, and the reader is told
    /// what the cap left out.
    #[test]
    fn capped_view_says_what_it_cut() {
        let body: String = (1..=50).map(|n| format!("line {n}\n")).collect();
        let view = |range, max| with_line_numbers_capped(&body, range, max);

        let cut = view(None, 19);
        assert!(
            cut.starts_with("     1\tline 1\n     2\tline 2\n["),
            "{cut}"
        );
        assert!(cut.contains("lines 3 to 50 are not shown"), "{cut}");
        assert!(cut.contains("view_range [3, 50]"), "{cut}");

        // Three lines of 7 with two breaks: 23 fit exactly.
        let range = Some([30, 32]);
        assert_eq!(view(range, 23), with_line_numbers(&body, range));
        let cut = view(range, 22);
        assert!(cut.contains("    31\tline 31\n["), "{cut}");
        assert!(cut.contains("lines 32 to 32"), "{cut}");

        // Nothing cut, nothing said; and a range past the end is empty.
        assert_eq!(view(None, 10_000), with_line_numbers(&body, None));
        assert_eq!(view(Some([60, u64::MAX]), 20), "");
        assert_eq!(view(Some([5, 2]), 20), "");
        assert_eq!(with_line_numbers_capped("", None, 0), "");

        // A line longer than the cap can only be shown in part.
        let cut = with_line_numbers_capped("abcdef\nx\n", None, 3);
        assert_eq!(
            cut,
            "     1\tabc\n[Cut at the limit of 3 characters: line 1 has 6, too \
             many to view whole. To read on after it, view with view_range \
             [2, 2].]\n"
        );
    }

    #[test]
    fn match_lines_counts_occurrences() {
        assert_eq!(match_lines("dup\ndup\nx\n", "dup"), vec![1, 2]);
        assert_eq!(match_lines("a\nb\nc\n", "b"), vec![2]);
        assert!(match_lines("a\nb\n", "zzz").is_empty());
        assert_eq!(match_lines("é\né é\n", "é"), vec![1, 2, 2]);
        assert_eq!(match_lines("a\n\nb", "\n"), vec![1, 2]);
    }

    /// The bug: the lines before each match were counted anew, so a text that
    /// is on every line took time by the square of the file's length.
    #[test]
    fn match_lines_takes_one_pass() {
        let n = 1_000_000;
        let lines = match_lines(&"a\n".repeat(n), "a");
        assert_eq!((lines.len(), lines.last()), (n, Some(&n)));
        let listed = crate::tool::list_lines(&lines);
        assert!(listed.ends_with("99, 100 and 999900 more"), "{listed}");
        assert_eq!(crate::tool::list_lines(&[1, 3]), "1, 3");
    }

    #[test]
    fn insert_after_positions_and_bounds() {
        assert_eq!(
            insert_after("a\nb\n", 0, "top\n"),
            Some("top\na\nb\n".to_string())
        );
        assert_eq!(
            insert_after("a\nb\n", 2, "end"),
            Some("a\nb\nend\n".to_string())
        );
        // Out of range.
        assert_eq!(insert_after("a\nb\n", 3, "x"), None);
        assert_eq!(insert_after("", 0, "x"), Some("x\n".to_string()));
    }

    /// The other lines keep their bytes, and the new ones match them.
    #[test]
    fn insert_after_keeps_line_endings() {
        for (content, line, text, want) in [
            ("a\r\nb\r\n", 1, "x", "a\r\nx\r\nb\r\n"),
            ("a\r\nb\r\n", 0, "x\ny\n", "x\r\ny\r\na\r\nb\r\n"),
            ("a\r\nb", 2, "x\r\n", "a\r\nb\r\nx\r\n"),
            // Mixed: the untouched line is untouched.
            ("a\nb\r\nc\n", 2, "x", "a\nb\r\nx\nc\n"),
            // No final newline is invented.
            ("a\nb", 1, "x", "a\nx\nb"),
        ] {
            let got = insert_after(content, line, text);
            assert_eq!(got.as_deref(), Some(want), "{content:?}");
        }
    }
}
