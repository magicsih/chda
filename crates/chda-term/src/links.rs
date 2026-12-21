//! Links under the mouse: OSC 8 hyperlinks, plain URLs and file paths
//! (optionally with `:line[:column]`) in the visible rows. Soft-wrapped rows
//! are joined, so a long URL that wraps is found as a whole.
//!
//! Paths may contain spaces when parenthesized, also after prose
//! (`(see /tmp/My Notes/todo.md)`), quoted (`"My Notes/todo.md"`) or escaped
//! with a backslash (`My\ Notes/todo.md`); `file://` URLs are paths too.
//! Any word can name a file (`ls` prints bare names), so paths are only
//! candidates: the caller keeps the first that exists.

use std::sync::LazyLock;

use regex::Regex;

use crate::frame::{CellWidth, Frame};

/// An OSC 8 hyperlink: cells `start..=end` of viewport row `row`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hyperlink {
    pub row: u16,
    pub start: u16,
    pub end: u16,
    pub uri: String,
}

/// What a link points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget {
    Url(String),
    /// A path as printed, possibly relative or starting with `~`; the caller
    /// resolves it against the pane's directory and checks it exists.
    Path {
        path: String,
        line: Option<u32>,
        column: Option<u32>,
    },
}

/// A link and the cells it covers, as `(row, start, end)` with `end`
/// inclusive, one entry per viewport row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub target: LinkTarget,
    pub cells: Vec<(u16, u16, u16)>,
}

static URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b(?:https?|file|ftp)://[^\s<>"'`]+"#).expect("valid URL pattern")
});

/// Runs of characters that can make up a path: no blanks, quotes or
/// brackets, except a backslash-escaped space.
static TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?:\\ |[^\s"'`<>()\[\]{}|,;])+"#).expect("valid token pattern"));

/// A single- or double-quoted string on one logical line.
static QUOTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""([^"]+)"|'([^']+)'"#).expect("valid quote pattern"));

static LINE_SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.+?):(\d+)(?::(\d+))?:?$").expect("valid suffix pattern"));

/// Links covering cell `(x, y)` of the viewport, most specific first: an
/// OSC 8 hyperlink, a URL, a quoted or parenthesized path, then the plain token. Paths are
/// only candidates; the caller keeps the first that exists.
pub const MAX_BARE_PATH_CHECKS: usize = 16;

pub fn links_at(frame: &Frame, x: u16, y: u16) -> Vec<Link> {
    let mut result = Vec::new();
    if let Some(h) = frame
        .hyperlinks
        .iter()
        .find(|h| h.row == y && (h.start..=h.end).contains(&x))
    {
        result.push(Link {
            target: url_target(&h.uri),
            cells: vec![(h.row, h.start, h.end)],
        });
        return result;
    }
    let Some(line) = LogicalLine::around(frame, y) else {
        return result;
    };
    let Some(byte) = line.byte_at(y, x) else {
        return result;
    };
    if let Some((start, url)) = url_at(&line.text, byte) {
        result.push(Link {
            cells: line.cells(start, start + url.len()),
            target: url_target(url),
        });
        return result;
    }
    let mut out = Vec::new();
    if let Some((range, inner)) = QUOTED.captures_iter(&line.text).find_map(|c| {
        let inner = c.get(1).or_else(|| c.get(2))?;
        c.get(0)?
            .range()
            .contains(&byte)
            .then_some((inner.range(), inner.as_str()))
    }) && inner.trim() == inner
        && !inner.contains(['"', '\''])
        && let Some(target) = path_target(inner)
    {
        out.push(Link {
            cells: line.cells(range.start, range.end),
            target,
        });
    }
    // Balanced outer bounds retain parentheses in filenames. Prefer the
    // complete bounded candidate over a shorter token that also exists;
    // after leading prose (`(see /tmp/a b.md)`), the path runs from its
    // start to the closing parenthesis.
    let mut stack = Vec::new();
    let mut bounded = Vec::new();
    for (offset, ch) in line.text.char_indices() {
        match ch {
            '(' => stack.push(offset + 1),
            ')' => {
                if let Some(start) = stack.pop()
                    && (start..offset).contains(&byte)
                {
                    bounded.push(start..offset);
                }
            }
            _ => {}
        }
    }
    bounded.sort_by_key(|range| std::cmp::Reverse(range.len()));
    let bare = bare_segment(&line.text, byte);
    for range in bounded {
        // Parentheses inside an explicit filename are not prose bounds.
        let opening = range.start.saturating_sub(1);
        let before = line.text[..opening].chars().next_back();
        let tail = &line.text[range.end + 1..];
        let after = tail.chars().next();
        let extension = tail
            .strip_prefix('.')
            .is_some_and(|rest| rest.chars().next().is_some_and(|c| c.is_alphanumeric()));
        let escaped_blank =
            before == Some(' ') && line.text[..opening.saturating_sub(1)].ends_with('\\');
        if bare.as_ref().is_some_and(|segment| segment.start < opening)
            && (matches!(before, Some('/')) || after == Some('/') || extension || escaped_blank)
        {
            continue;
        }
        let inner = &line.text[range.clone()];
        let starts = path_starts(inner).filter(|&s| range.start + s <= byte);
        for start in std::iter::once(0).chain(starts) {
            let candidate = &inner[start..];
            if candidate.trim() == candidate
                && !candidate.contains(['"', '\''])
                && let Some(target) = path_target(&candidate.replace("\\ ", " "))
            {
                out.push(Link {
                    cells: line.cells(range.start + start, range.end),
                    target,
                });
            }
        }
    }
    let mut exceeded = false;
    if let Some(segment) = bare {
        let mut ends = vec![segment.end];
        ends.extend(
            line.text[segment.clone()]
                .char_indices()
                .rev()
                .filter_map(|(i, ch)| matches!(ch, ' ' | '(' | ')').then_some(segment.start + i)),
        );
        let mut candidates: Vec<Link> = Vec::new();
        for end in ends {
            let raw = trim_url(line.text[segment.start..end].trim_end());
            if segment.start + raw.len() <= byte {
                continue;
            }
            let Some(target) = path_target(&raw.replace("\\ ", " ")) else {
                continue;
            };
            let candidate = Link {
                cells: line.cells(segment.start, segment.start + raw.len()),
                target,
            };
            if candidates.last() == Some(&candidate) {
                continue;
            }
            if candidates.len() == MAX_BARE_PATH_CHECKS {
                exceeded = true;
                break;
            }
            candidates.push(candidate);
        }
        out.extend(candidates);
    }
    if !exceeded
        && let Some(m) = TOKEN
            .find_iter(&line.text)
            .find(|m| m.range().contains(&byte))
    {
        let token = m.as_str().trim_end_matches(['.', ',', ':', ';', '!', '?']);
        if m.start() + token.len() > byte
            && let Some(target) = path_target(&token.replace("\\ ", " "))
        {
            out.push(Link {
                cells: line.cells(m.start(), m.start() + token.len()),
                target,
            });
        }
    }
    // All path candidates share one lookup budget, including the prior
    // quoted/parenthesized forms and a distinct legacy token. Keep the
    // earliest (highest-priority) cells for repeated targets.
    let mut unique = Vec::new();
    for link in out {
        if !unique
            .iter()
            .any(|known: &Link| known.target == link.target)
        {
            unique.push(link);
            if unique.len() == MAX_BARE_PATH_CHECKS {
                break;
            }
        }
    }
    unique
}

fn explicit_starts(text: &str) -> impl Iterator<Item = usize> + '_ {
    text.char_indices().filter_map(move |(at, _)| {
        let previous = text[..at].chars().next_back();
        let boundary = previous.is_none_or(|ch| {
            ch.is_whitespace() || matches!(ch, '(' | '\'' | '"' | '<' | '>' | '|')
        });
        let escaped_blank = previous == Some(' ') && text[..at.saturating_sub(1)].ends_with('\\');
        (boundary
            && !escaped_blank
            && ["/", "~/", "./", "../"]
                .iter()
                .any(|prefix| text[at..].starts_with(prefix)))
        .then_some(at)
    })
}

fn bare_segment(text: &str, byte: usize) -> Option<std::ops::Range<usize>> {
    let starts: Vec<_> = explicit_starts(text).collect();
    let start = *starts.iter().rev().find(|&&start| start <= byte)?;
    let boundary = text[start..]
        .char_indices()
        .find_map(|(offset, ch)| {
            matches!(ch, '\t' | '\'' | '"' | '`' | '<' | '>' | '|').then_some(start + offset)
        })
        .unwrap_or(text.len());
    let end = starts
        .into_iter()
        .find(|&at| at > start)
        .unwrap_or(boundary)
        .min(boundary);
    let end = start + text[start..end].trim_end().len();
    (byte < end).then_some(start..end)
}

/// Where a path starts after prose inside parentheses: `/`, `~/`, `./` or
/// `../` after a blank, outside nested parentheses, left to right.
fn path_starts(inner: &str) -> impl Iterator<Item = usize> + '_ {
    let mut depth = 0usize;
    let mut after_blank = false;
    inner.char_indices().filter_map(move |(i, ch)| {
        let start = depth == 0
            && after_blank
            && ["/", "~/", "./", "../"]
                .iter()
                .any(|p| inner[i..].starts_with(p));
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        after_blank = ch.is_whitespace();
        start.then_some(i)
    })
}

/// A path with an optional `:line[:column]` suffix.
fn path_target(text: &str) -> Option<LinkTarget> {
    let (path, line, column) = match LINE_SUFFIX.captures(text) {
        Some(c) => (
            c.get(1)?.as_str(),
            c.get(2).and_then(|n| n.as_str().parse().ok()),
            c.get(3).and_then(|n| n.as_str().parse().ok()),
        ),
        None => (text, None, None),
    };
    could_be_path(path).then(|| LinkTarget::Path {
        path: path.to_owned(),
        line,
        column,
    })
}

/// `file://` URLs are local paths (`file:///a%20b`, `file://host/a`);
/// everything else stays a URL.
fn url_target(url: &str) -> LinkTarget {
    file_url_path(url).map_or_else(
        || LinkTarget::Url(url.to_owned()),
        |path| LinkTarget::Path {
            path,
            line: None,
            column: None,
        },
    )
}

/// The decoded path of a `file://` URL. The host part (empty, `localhost`
/// or this machine's name, as `ls --hyperlink` writes) is dropped.
fn file_url_path(url: &str) -> Option<String> {
    let rest = url
        .get(..7)
        .filter(|scheme| scheme.eq_ignore_ascii_case("file://"))
        .map(|_| &url[7..])?;
    let path = &rest[rest.find('/')?..];
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match (bytes[i], bytes.get(i + 1), bytes.get(i + 2)) {
            (b'%', Some(&h), Some(&l)) if hex(h).is_some() && hex(l).is_some() => {
                out.push((hex(h)? * 16 + hex(l)?) as u8);
                i += 3;
            }
            (b, _, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Anything but URLs, command-line options and runs of `.`, `/` and `~`.
fn could_be_path(s: &str) -> bool {
    !s.contains("://")
        && !s.starts_with('-')
        && !s.chars().all(|c| c == '.' || c == '/' || c == '~')
}

/// The URL covering byte `byte` of `text`, with its start. What a URL loses
/// to [`url_prefix`] can hold the next one, as in `[https://a](https://b)`.
fn url_at(text: &str, byte: usize) -> Option<(usize, &str)> {
    let mut from = 0;
    while let Some(m) = URL.find_at(text, from) {
        if m.start() > byte {
            return None;
        }
        let url = url_prefix(m.as_str());
        let end = m.start() + url.len();
        if byte < end {
            return Some((m.start(), url));
        }
        from = end;
    }
    None
}

/// A URL ends at a closing bracket it never opened, as in
/// `(https://example.com/)에서`, then loses trailing punctuation.
fn url_prefix(url: &str) -> &str {
    let mut open = [0usize; 3];
    for (at, ch) in url.char_indices() {
        let (kind, opens) = match ch {
            '(' => (0, true),
            ')' => (0, false),
            '[' => (1, true),
            ']' => (1, false),
            '{' => (2, true),
            '}' => (2, false),
            _ => continue,
        };
        if opens {
            open[kind] += 1;
        } else if open[kind] == 0 {
            return trim_url(&url[..at]);
        } else {
            open[kind] -= 1;
        }
    }
    trim_url(url)
}

/// Drop trailing punctuation that usually ends a sentence, and a closing
/// parenthesis or bracket that has no opening one in the URL.
fn trim_url(url: &str) -> &str {
    let mut url = url;
    loop {
        let Some(last) = url.chars().next_back() else {
            return url;
        };
        let unbalanced = |open: char, close: char| {
            last == close && url.matches(open).count() < url.matches(close).count()
        };
        if matches!(last, '.' | ',' | ':' | ';' | '!' | '?' | '\'' | '"')
            || unbalanced('(', ')')
            || unbalanced('[', ']')
            || unbalanced('{', '}')
        {
            url = &url[..url.len() - last.len_utf8()];
        } else {
            return url;
        }
    }
}

/// Visible rows joined across soft wraps, with each character's cell.
struct LogicalLine {
    text: String,
    /// `(byte offset, row, first col, last col)` per character.
    chars: Vec<(usize, u16, u16, u16)>,
}

impl LogicalLine {
    fn around(frame: &Frame, y: u16) -> Option<Self> {
        let rows = frame.size.rows;
        if y >= rows {
            return None;
        }
        let wrapped = |r: u16| frame.rows.get(usize::from(r)).is_some_and(|r| r.wrapped);
        let mut first = y;
        while first > 0 && wrapped(first - 1) {
            first -= 1;
        }
        let mut last = y;
        while last + 1 < rows && wrapped(last) {
            last += 1;
        }
        let mut line = Self {
            text: String::new(),
            chars: Vec::new(),
        };
        for row in first..=last {
            for (x, cell) in frame.row_cells(row).iter().enumerate() {
                let x = x as u16;
                if matches!(cell.width, CellWidth::SpacerTail | CellWidth::SpacerHead) {
                    continue;
                }
                let end = if cell.width == CellWidth::Wide {
                    x + 1
                } else {
                    x
                };
                let text = if cell.has_text() {
                    frame.cell_text(cell)
                } else {
                    " "
                };
                line.chars.push((line.text.len(), row, x, end));
                line.text.push_str(text);
            }
        }
        Some(line)
    }

    fn byte_at(&self, row: u16, col: u16) -> Option<usize> {
        self.chars
            .iter()
            .find(|c| c.1 == row && (c.2..=c.3).contains(&col))
            .map(|c| c.0)
    }

    /// Cells covered by bytes `start..end`, merged per row.
    fn cells(&self, start: usize, end: usize) -> Vec<(u16, u16, u16)> {
        let mut out: Vec<(u16, u16, u16)> = Vec::new();
        for &(at, row, from, to) in &self.chars {
            if at < start || at >= end {
                continue;
            }
            match out.last_mut() {
                Some(last) if last.0 == row => last.2 = to,
                _ => out.push((row, from, to)),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{Cell, Row, Size};

    fn link_at(frame: &Frame, x: u16, y: u16) -> Option<Link> {
        links_at(frame, x, y).into_iter().next()
    }

    fn is_url(link: Option<Link>) -> bool {
        matches!(
            link,
            Some(Link {
                target: LinkTarget::Url(_),
                ..
            })
        )
    }

    /// A frame whose rows hold `lines`, `cols` wide; rows listed in `wrapped`
    /// continue on the next row.
    fn frame(cols: u16, lines: &[&str], wrapped: &[u16]) -> Frame {
        let mut f = Frame {
            size: Size {
                cols,
                rows: lines.len() as u16,
            },
            ..Default::default()
        };
        for (y, line) in lines.iter().enumerate() {
            let chars: Vec<char> = line.chars().collect();
            for x in 0..cols {
                let mut cell = Cell::default();
                if let Some(c) = chars.get(usize::from(x)) {
                    let (start, len) = f.push_cell_text(&c.to_string());
                    Frame::set_cell_text(&mut cell, start, len);
                }
                f.cells.push(cell);
            }
            f.rows.push(Row {
                wrapped: wrapped.contains(&(y as u16)),
                ..Default::default()
            });
        }
        f
    }

    #[test]
    fn bare_space_parenthesis_paths_cover_every_cell_and_beat_existing_prefixes() {
        for raw in [
            "/tmp/bare/Notes Folder/file.txt:3:2",
            "/tmp/bare/(draft dir)/f.txt:3",
            r"/tmp/bare/Notes\ (draft)/file.txt",
            "./Notes Folder/file.txt:2:5",
            "~/작업 문서/설계 (초안).md",
        ] {
            let f = frame(100, &[raw], &[]);
            let target = path_target(&raw.replace("\\ ", " ")).unwrap();
            let LinkTarget::Path { path, .. } = &target else {
                unreachable!()
            };
            for x in 0..raw.chars().count() as u16 {
                let link = opened(
                    &f,
                    x,
                    0,
                    &[path, "/tmp/bare/Notes", "/tmp/bare/", "./Notes"],
                );
                assert_eq!(
                    link.as_ref().map(|l| &l.target),
                    Some(&target),
                    "{raw} at {x}"
                );
                assert_eq!(
                    link.unwrap().cells,
                    vec![(0, 0, raw.chars().count() as u16 - 1)]
                );
            }
        }
    }

    #[test]
    fn bare_paths_join_soft_wraps_but_separate_newlines_and_neighbors() {
        let f = frame(
            15,
            &["/tmp/Notes Fold", "er/file.md:3", "/tmp/A /tmp/B"],
            &[0],
        );
        for (x, y) in [(0, 0), (13, 0), (0, 1), (8, 1)] {
            assert_eq!(
                opened(&f, x, y, &["/tmp/Notes Folder/file.md", "/tmp/Notes"])
                    .unwrap()
                    .target,
                path_target("/tmp/Notes Folder/file.md:3").unwrap()
            );
        }
        assert_eq!(
            opened(&f, 2, 2, &["/tmp/A", "/tmp/B"]).unwrap().target,
            path_target("/tmp/A").unwrap()
        );
        assert_eq!(
            opened(&f, 10, 2, &["/tmp/A", "/tmp/B"]).unwrap().target,
            path_target("/tmp/B").unwrap()
        );
        let hard = frame(16, &["/tmp/Notes Fold", "er/file.md"], &[]);
        assert!(opened(&hard, 2, 0, &["/tmp/Notes Folder/file.md"]).is_none());
    }

    #[test]
    fn bare_exploration_stops_at_sixteen_checks_without_a_cut_prefix_fallback() {
        let text = format!(
            "/tmp/Notes {}",
            (0..30)
                .map(|n| format!("part{n}"))
                .collect::<Vec<_>>()
                .join(" ")
        );
        let f = frame(400, &[&text], &[]);
        let candidates = links_at(&f, 2, 0);
        assert_eq!(candidates.len(), MAX_BARE_PATH_CHECKS);
        assert!(
            !candidates
                .iter()
                .any(|link| link.target == path_target("/tmp/Notes").unwrap())
        );
        let mut checks = 0;
        let found = candidates.into_iter().find(|link| {
            checks += 1;
            link.target == path_target("/tmp/Notes").unwrap()
        });
        assert!(found.is_none());
        assert_eq!(checks, 16);
    }

    #[test]
    fn exact_limit_includes_legacy_and_parenthesized_candidates() {
        let words = (0..16)
            .map(|n| format!("part{n}"))
            .collect::<Vec<_>>()
            .join(" ");
        for text in [
            format!("/tmp/Notes {words}"),
            format!("(see /tmp/Notes {words})"),
        ] {
            let f = frame(400, &[&text], &[]);
            let x = text.find("part0").unwrap() as u16 + 2;
            let candidates = links_at(&f, x, 0);
            assert!(
                candidates.len() <= MAX_BARE_PATH_CHECKS,
                "{} candidates: {candidates:?}",
                candidates.len()
            );
            assert!(
                candidates
                    .iter()
                    .all(|link| link.target != path_target("part0").unwrap()),
                "exhausted lookup must not open a cut token"
            );
        }
    }

    #[test]
    fn bare_candidates_stop_at_hard_delimiters_and_cover_the_complete_target() {
        for delimiter in ["\t", "|", "<", ">", "\"", "'"] {
            let text = format!("./Notes Folder/file.md{delimiter}other prose");
            let f = frame(100, &[&text], &[]);
            for x in [0, 10, 20] {
                assert_eq!(
                    opened(&f, x, 0, &["./Notes Folder/file.md", "./Notes"])
                        .unwrap()
                        .target,
                    path_target("./Notes Folder/file.md").unwrap()
                );
                assert_eq!(
                    opened(&f, x, 0, &["./Notes Folder/file.md"]).unwrap().cells,
                    vec![(0, 0, 21)]
                );
            }
        }
        let f = frame(40, &["./Notes Folder/file.md:4:2 trailing prose"], &[]);
        let expected = path_target("./Notes Folder/file.md:4:2").unwrap();
        assert_eq!(
            opened(&f, 2, 0, &["./Notes Folder/file.md", "./Notes"])
                .unwrap()
                .target,
            expected
        );
        let f = frame(40, &["./Notes missing-file.md"], &[]);
        assert_eq!(
            opened(&f, 2, 0, &["./Notes"]).unwrap().target,
            path_target("./Notes").unwrap()
        );
    }

    #[test]
    fn trailing_relative_paths_and_prose_parentheses_keep_legacy_precedence() {
        let f = frame(80, &["cp /tmp/a.txt README.md"], &[]);
        assert_eq!(
            opened(&f, 20, 0, &["/tmp/a.txt", "README.md"])
                .unwrap()
                .target,
            path_target("README.md").unwrap()
        );
        let f = frame(80, &["Error in /repo/build.log (src/My Module/a.rs)."], &[]);
        assert_eq!(
            opened(&f, 33, 0, &["/repo/build.log", "src/My Module/a.rs"])
                .unwrap()
                .target,
            path_target("src/My Module/a.rs").unwrap()
        );
    }

    #[test]
    fn finds_urls_and_trims_punctuation() {
        let f = frame(40, &["see (https://example.com/a_(b)) now."], &[]);
        let link = link_at(&f, 10, 0).unwrap();
        assert_eq!(
            link.target,
            LinkTarget::Url("https://example.com/a_(b)".into())
        );
        assert_eq!(link.cells, vec![(0, 5, 29)]);
        assert!(
            !is_url(link_at(&f, 31, 0)),
            "the closing paren is not the link"
        );
        assert!(!is_url(link_at(&f, 0, 0)));
    }

    #[test]
    fn a_url_ends_at_a_closing_bracket_it_never_opened() {
        // Korean prose puts a particle right after the parenthesis.
        let text = "공개 URL(https://seorilabs.github.io/cosmic-slime/)에 배포했습니다.";
        let f = frame(80, &[text], &[]);
        let url = "https://seorilabs.github.io/cosmic-slime/";
        let start = text.chars().position(|c| c == 'h').unwrap() as u16;
        let end = start + url.len() as u16 - 1;
        let link = link_at(&f, start + 3, 0).unwrap();
        assert_eq!(link.target, LinkTarget::Url(url.into()));
        assert_eq!(link.cells, vec![(0, start, end)]);
        assert!(!is_url(link_at(&f, end + 1, 0)), "the parenthesis is prose");
        assert!(!is_url(link_at(&f, end + 2, 0)), "the particle is prose");

        // A URL that a cut URL gave back is found as well, and Unicode in
        // the path stays part of the URL.
        let text =
            "[https://a.example/x](https://b.example/y)를 https://ko.wikipedia.org/wiki/서울";
        let f = frame(120, &[text], &[]);
        let col = |needle: &str| text[..text.find(needle).unwrap()].chars().count() as u16;
        let at = |x: u16| link_at(&f, x, 0).map(|l| l.target);
        assert_eq!(
            at(col("a.example") + 1),
            Some(LinkTarget::Url("https://a.example/x".into()))
        );
        assert_eq!(
            at(col("b.example") + 1),
            Some(LinkTarget::Url("https://b.example/y".into()))
        );
        assert_eq!(
            at(col("ko.wikipedia")),
            Some(LinkTarget::Url("https://ko.wikipedia.org/wiki/서울".into()))
        );
    }

    #[test]
    fn joins_soft_wrapped_rows() {
        let f = frame(
            10,
            &["PR: https:", "//github.c", "om/x/y/1", "next"],
            &[0, 1],
        );
        let link = link_at(&f, 3, 2).unwrap();
        assert_eq!(
            link.target,
            LinkTarget::Url("https://github.com/x/y/1".into())
        );
        assert_eq!(link.cells, vec![(0, 4, 9), (1, 0, 9), (2, 0, 7)]);
        assert!(!is_url(link_at(&f, 1, 3)));
    }

    #[test]
    fn finds_paths_with_line_numbers() {
        let f = frame(
            60,
            &[
                "error at src/main.rs:12:5: oops",
                "lib.rs:7 and plain words",
                "~/notes.md.",
            ],
            &[],
        );
        assert_eq!(
            link_at(&f, 12, 0).unwrap().target,
            LinkTarget::Path {
                path: "src/main.rs".into(),
                line: Some(12),
                column: Some(5)
            }
        );
        assert_eq!(link_at(&f, 12, 0).unwrap().cells, vec![(0, 9, 24)]);
        assert_eq!(
            link_at(&f, 2, 1).unwrap().target,
            LinkTarget::Path {
                path: "lib.rs".into(),
                line: Some(7),
                column: None
            }
        );
        assert!(
            matches!(link_at(&f, 15, 1).unwrap().target, LinkTarget::Path { path, .. } if path == "plain"),
            "bare words are candidates; the caller checks they exist"
        );
        assert!(link_at(&f, 2, 1).unwrap().cells == vec![(1, 0, 7)]);
        assert_eq!(link_at(&f, 3, 2).unwrap().cells, vec![(2, 0, 9)]);
    }

    #[test]
    fn parenthesized_paths_cover_spaces_unicode_and_suffixes() {
        for path in [
            "/tmp/Notes Folder/workflow.html",
            "작업 문서/설계안.md:12:5",
            "/tmp/My Notes/file (draft).md",
        ] {
            let text = format!("Plan ({path}) next");
            let f = frame(100, &[&text], &[]);
            let expected = path_target(path).unwrap();
            for x in 6..6 + path.chars().count() as u16 {
                let links = links_at(&f, x, 0);
                assert_eq!(
                    links.first().map(|l| &l.target),
                    Some(&expected),
                    "{path} at {x}"
                );
                assert_eq!(
                    links[0].cells,
                    vec![(0, 6, 5 + path.chars().count() as u16)]
                );
            }
        }
    }

    #[test]
    fn parenthesized_path_crosses_only_soft_wraps() {
        let f = frame(
            16,
            &[
                "Plan (/tmp/Notes",
                " Folder/file.md)",
                "Other (a b.md)",
                "Broken (/tmp/A",
                "B/file.md)",
            ],
            &[0],
        );
        for (x, y) in [(8, 0), (1, 1), (10, 1)] {
            assert_eq!(
                links_at(&f, x, y)[0].target,
                path_target("/tmp/Notes Folder/file.md").unwrap()
            );
        }
        assert_eq!(links_at(&f, 9, 2)[0].target, path_target("a b.md").unwrap());
        assert_eq!(
            links_at(&f, 10, 3)[0].target,
            path_target("/tmp/A").unwrap()
        );
        assert_eq!(
            links_at(&f, 3, 4)[0].target,
            path_target("B/file.md").unwrap()
        );
    }

    #[test]
    fn parenthesized_adjacent_paths_and_urls_stay_distinct() {
        let f = frame(100, &["(a b.md) (c d.md) (https://example.com/x)"], &[]);
        assert_eq!(links_at(&f, 2, 0)[0].target, path_target("a b.md").unwrap());
        assert_eq!(
            links_at(&f, 11, 0)[0].target,
            path_target("c d.md").unwrap()
        );
        assert_eq!(
            links_at(&f, 25, 0)[0].target,
            LinkTarget::Url("https://example.com/x".into())
        );
    }

    /// The candidate the caller opens: a URL, or the first path in `existing`.
    fn opened(frame: &Frame, x: u16, y: u16, existing: &[&str]) -> Option<Link> {
        links_at(frame, x, y).into_iter().find(|l| match &l.target {
            LinkTarget::Url(_) => true,
            LinkTarget::Path { path, .. } => existing.contains(&path.as_str()),
        })
    }

    fn paths_at(frame: &Frame, x: u16, y: u16) -> Vec<String> {
        links_at(frame, x, y)
            .into_iter()
            .filter_map(|l| match l.target {
                LinkTarget::Path { path, .. } => Some(path),
                LinkTarget::Url(_) => None,
            })
            .collect()
    }

    #[test]
    fn parenthesized_paths_after_prose_exclude_the_prose() {
        for (text, path, line, column, prefix) in [
            (
                "Notes (see /tmp/x/Notes Folder/workflow.html:5) next",
                "/tmp/x/Notes Folder/workflow.html",
                Some(5),
                None,
                "/tmp/x/Notes",
            ),
            (
                "Plan (details in ~/work/작업 문서/설계안.md)",
                "~/work/작업 문서/설계안.md",
                None,
                None,
                "~/work/작업",
            ),
            (
                "Done (wrote ./out dir/report.md:3:2)",
                "./out dir/report.md",
                Some(3),
                Some(2),
                "./out",
            ),
            (
                "Moved (now in ../shared notes/a.md)",
                "../shared notes/a.md",
                None,
                None,
                "../shared",
            ),
            (
                "Saved (see /tmp/My Notes/file (draft).md:7)",
                "/tmp/My Notes/file (draft).md",
                Some(7),
                None,
                "/tmp/My",
            ),
        ] {
            let f = frame(100, &[text], &[]);
            let col = |byte: usize| text[..byte].chars().count() as u16;
            let open = col(text.find('(').unwrap());
            let start = col(text.find(path).unwrap());
            let end = col(text.rfind(')').unwrap()) - 1;
            let expected = LinkTarget::Path {
                path: path.into(),
                line,
                column,
            };
            for x in start..=end {
                let link = opened(&f, x, 0, &[path, prefix]);
                assert_eq!(
                    link.as_ref().map(|l| &l.target),
                    Some(&expected),
                    "{text} at {x}"
                );
                assert_eq!(link.unwrap().cells, vec![(0, start, end)], "{text} at {x}");
            }
            for x in open..start {
                assert_eq!(
                    opened(&f, x, 0, &[path, prefix]),
                    None,
                    "the prose and the parenthesis are not links: {text} at {x}"
                );
            }
        }
    }

    #[test]
    fn parenthesized_paths_after_prose_cross_only_soft_wraps_and_stay_apart() {
        let path = "/tmp/Notes Folder/a.md";
        let existing = [path, "/tmp/Notes"];
        let f = frame(
            16,
            &["Plan (see /tmp/N", "otes Folder/a.md", ":5:2) done"],
            &[0, 1],
        );
        for (x, y) in [(10, 0), (15, 0), (0, 1), (8, 1), (15, 1), (0, 2), (3, 2)] {
            let link = opened(&f, x, y, &existing).unwrap();
            assert_eq!(
                link.target,
                LinkTarget::Path {
                    path: path.into(),
                    line: Some(5),
                    column: Some(2)
                },
                "({x}, {y})"
            );
            assert_eq!(link.cells, vec![(0, 10, 15), (1, 0, 15), (2, 0, 3)]);
        }

        let f = frame(
            40,
            &[
                "(see /tmp/a b.md) (see /tmp/c d.md)",
                "Broken (see /tmp/A",
                "B/file.md)",
            ],
            &[],
        );
        let existing = ["/tmp/a b.md", "/tmp/c d.md", "/tmp/a", "/tmp/c"];
        let first = opened(&f, 12, 0, &existing).unwrap();
        assert_eq!(first.target, path_target("/tmp/a b.md").unwrap());
        assert_eq!(first.cells, vec![(0, 5, 15)]);
        let second = opened(&f, 30, 0, &existing).unwrap();
        assert_eq!(second.target, path_target("/tmp/c d.md").unwrap());
        assert_eq!(second.cells, vec![(0, 23, 33)]);
        assert!(
            paths_at(&f, 14, 1)
                .iter()
                .chain(&paths_at(&f, 3, 2))
                .all(|p| !p.contains("/tmp/A B")),
            "hard newlines are not joined"
        );
    }

    #[test]
    fn parenthesized_prose_without_a_path_start_adds_no_candidates() {
        let f = frame(
            80,
            &["(see my notes/todo.md) (see the docs) (see https://example.com/x)"],
            &[],
        );
        assert_eq!(
            paths_at(&f, 16, 0),
            ["see my notes/todo.md", "notes/todo.md"],
            "words are not path starts"
        );
        assert_eq!(paths_at(&f, 32, 0), ["see the docs", "docs"]);
        let url = link_at(&f, 50, 0).unwrap();
        assert_eq!(url.target, LinkTarget::Url("https://example.com/x".into()));
        assert_eq!(url.cells, vec![(0, 43, 63)]);
    }

    #[test]
    fn finds_quoted_and_escaped_paths_with_spaces() {
        let f = frame(
            60,
            &[
                r#"open "/tmp/My Notes/todo.md" now"#,
                "cp 'a b/c' x; \"My File.txt\"",
                r"ls My\ Notes/todo.md:3",
                "it's in src/x.rs",
            ],
            &[],
        );
        let quoted = links_at(&f, 12, 0);
        assert_eq!(
            quoted[0].target,
            LinkTarget::Path {
                path: "/tmp/My Notes/todo.md".into(),
                line: None,
                column: None
            }
        );
        assert_eq!(quoted[0].cells, vec![(0, 6, 26)]);
        assert_eq!(
            quoted[1].target,
            LinkTarget::Path {
                path: "/tmp/My".into(),
                line: None,
                column: None
            },
            "the plain token is the fallback"
        );
        assert!(matches!(
            link_at(&f, 5, 1).unwrap().target,
            LinkTarget::Path { path, .. } if path == "a b/c"
        ));
        assert!(matches!(
            link_at(&f, 18, 1).unwrap().target,
            LinkTarget::Path { path, .. } if path == "My File.txt"
        ));
        assert_eq!(
            link_at(&f, 6, 2).unwrap().target,
            LinkTarget::Path {
                path: "My Notes/todo.md".into(),
                line: Some(3),
                column: None
            }
        );
        assert_eq!(link_at(&f, 6, 2).unwrap().cells, vec![(2, 3, 21)]);
        assert!(matches!(
            link_at(&f, 10, 3).unwrap().target,
            LinkTarget::Path { path, .. } if path == "src/x.rs"
        ));
    }

    #[test]
    fn file_urls_are_paths() {
        let f = frame(60, &["see file:///tmp/My%20Notes/a.md."], &[]);
        assert_eq!(
            link_at(&f, 8, 0).unwrap().target,
            LinkTarget::Path {
                path: "/tmp/My Notes/a.md".into(),
                line: None,
                column: None
            }
        );
        let mut f = frame(20, &["build"], &[]);
        f.hyperlinks.push(Hyperlink {
            row: 0,
            start: 0,
            end: 4,
            uri: "file://mac.local/Users/me/build".into(),
        });
        assert!(matches!(
            link_at(&f, 2, 0).unwrap().target,
            LinkTarget::Path { path, .. } if path == "/Users/me/build"
        ));
    }

    #[test]
    fn osc8_hyperlinks_win() {
        let mut f = frame(20, &["click here please"], &[]);
        f.hyperlinks.push(Hyperlink {
            row: 0,
            start: 6,
            end: 9,
            uri: "https://chda.dev".into(),
        });
        let link = link_at(&f, 7, 0).unwrap();
        assert_eq!(link.target, LinkTarget::Url("https://chda.dev".into()));
        assert_eq!(link.cells, vec![(0, 6, 9)]);
    }
}

#[cfg(test)]
mod terminal_wrap_regression {
    use super::*;
    use crate::{Size, Terminal};
    #[test]
    fn wrapped_paths_survive_resize_and_scrollback_without_joining_hard_newlines() {
        let path = "/tmp/prefix/long-directory/another-directory/file.rs:12:5";
        let expected = LinkTarget::Path {
            path: "/tmp/prefix/long-directory/another-directory/file.rs".into(),
            line: Some(12),
            column: Some(5),
        };
        let mut terminal = Terminal::new(Size { cols: 30, rows: 8 }, 1_000_000).unwrap();
        terminal.feed(path.as_bytes());
        let frame = terminal.frame().unwrap();
        assert_eq!(links_at(&frame, 4, 1)[0].target, expected);
        assert_eq!(links_at(&frame, 4, 1)[0].cells.len(), 2);
        terminal.resize(Size { cols: 20, rows: 8 }, 8, 16).unwrap();
        let frame = terminal.frame().unwrap();
        for row in 0..3 {
            assert_eq!(links_at(&frame, 4, row)[0].target, expected);
        }
        terminal.feed(b"\r\nnext\r\nnext\r\nnext\r\nnext\r\nnext\r\nnext\r\nnext");
        terminal.scroll(-100);
        let frame = terminal.frame().unwrap();
        for row in 0..3 {
            assert_eq!(links_at(&frame, 4, row)[0].target, expected);
        }
        let mut separate = Terminal::new(Size { cols: 40, rows: 8 }, 1_000_000).unwrap();
        separate.feed(b"/tmp/one.rs:1\r\n/tmp/two.rs:2");
        let frame = separate.frame().unwrap();
        assert_eq!(
            links_at(&frame, 4, 0)[0].target,
            LinkTarget::Path {
                path: "/tmp/one.rs".into(),
                line: Some(1),
                column: None
            }
        );
        assert_eq!(
            links_at(&frame, 4, 1)[0].target,
            LinkTarget::Path {
                path: "/tmp/two.rs".into(),
                line: Some(2),
                column: None
            }
        );
    }

    #[test]
    fn real_terminal_frames_preserve_complete_wrapped_paths() {
        let path = "/tmp/prefix/long-directory/another-directory/file.rs:12:5";
        let mut terminal = Terminal::new(Size { cols: 20, rows: 8 }, 1_000_000).unwrap();
        terminal.feed(path.as_bytes());
        let frame = terminal.frame().unwrap();
        assert!(frame.rows[0].wrapped, "{:?}", frame.rows);
        for row in 0..3 {
            let links = links_at(&frame, 4, row);
            assert!(links.iter().any(|l| matches!(&l.target, LinkTarget::Path { path, line: Some(12), column: Some(5) } if path == "/tmp/prefix/long-directory/another-directory/file.rs")), "row {row}: {links:?}");
        }
    }
}
