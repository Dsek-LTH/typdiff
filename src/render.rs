use std::fmt::Write;

use crate::{
    Block, BlockKind, DiffResult, DiffSpan, SpanTag, TypstLabel, resolution_clause_prefix,
};

const PREAMBLE: &str = r##"#let diff-added(body) = {
  set text(fill: rgb("#0000ff"))
  underline(body)
}
#let diff-deleted(body) = {
  set text(fill: rgb("#cc0000"))
  strike(body)
}
"##;

/// Render a list of diff results into a compilable Typst source string.
pub fn render(results: &[DiffResult]) -> String {
    let mut out = String::new();
    out.push_str(PREAMBLE);
    out.push('\n');

    // Consecutive list-like blocks render tight (a single newline), like the
    // source; other block boundaries get a blank line (paragraph break).
    // Parbreaks are filtered out before diffing, so breaks are inserted
    // here instead.
    let mut prev_list: Option<bool> = None;
    for result in results {
        let is_list = is_list_like(result);
        if !matches!((prev_list, is_list), (Some(true), true)) {
            out.push('\n');
        }
        prev_list = Some(is_list);
        match result {
            DiffResult::Unchanged(block) => {
                render_block(block, &mut out);
                out.push('\n');
            }
            DiffResult::Added(block) => {
                render_added_or_deleted(block, DiffTag::Added, &mut out);
                out.push('\n');
            }
            DiffResult::Deleted(block) => {
                render_added_or_deleted(block, DiffTag::Deleted, &mut out);
                out.push('\n');
            }
            DiffResult::Modified { kind, spans } => {
                render_modified(kind, spans, &mut out);
                out.push('\n');
            }
        }
    }

    out
}

/// List-like results stay tight when consecutive (no paragraph break between
/// list items).
fn is_list_like(result: &DiffResult) -> bool {
    match result {
        DiffResult::Unchanged(block) | DiffResult::Added(block) | DiffResult::Deleted(block) => {
            matches!(
                block,
                Block::ListItem { .. } | Block::EnumItem { .. } | Block::TermItem { .. }
            )
        }
        DiffResult::Modified { kind, .. } => {
            matches!(
                kind,
                BlockKind::ListItem | BlockKind::EnumItem { .. } | BlockKind::TermItem
            )
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DiffTag {
    Added,
    Deleted,
}

impl DiffTag {
    fn func_name(self) -> &'static str {
        match self {
            DiffTag::Added => "diff-added",
            DiffTag::Deleted => "diff-deleted",
        }
    }
}

/// Render a block unchanged.
fn render_block(block: &Block, out: &mut String) {
    match block {
        Block::Paragraph { source_text } => out.push_str(source_text),
        Block::Heading { depth, body_text } => {
            write_heading_prefix(*depth, out);
            out.push_str(body_text);
        }
        Block::ListItem { body_text } => {
            out.push_str("- ");
            out.push_str(body_text);
        }
        Block::EnumItem { number, body_text } => {
            write_enum_prefix(*number, out);
            out.push_str(body_text);
        }
        Block::TermItem { term, description } => {
            out.push_str("/ ");
            out.push_str(term);
            out.push_str(": ");
            out.push_str(description);
        }
        Block::RawBlock { content } => out.push_str(content),
        Block::Equation { content, .. } => out.push_str(content),
        Block::FuncCall { content } => out.push_str(content),
        Block::Parbreak => {} // newline added by caller
    }
}

/// Returns true if the text consists only of a Typst label `<...>`.
fn is_label_only(text: &str) -> bool {
    TypstLabel::is_only(text)
}

/// Render a block wrapped in #diff-added[...] or #diff-deleted[...].
fn render_added_or_deleted(block: &Block, tag: DiffTag, out: &mut String) {
    let escape_refs = tag == DiffTag::Deleted;
    let func = tag.func_name();

    match block {
        Block::Paragraph { source_text } => {
            // Labels must be output bare so they attach to the preceding element.
            // Deleted labels are suppressed to avoid duplicates with added labels.
            if is_label_only(source_text) {
                if tag == DiffTag::Added {
                    out.push_str(source_text.trim());
                }
                return;
            }
            write!(
                out,
                "#{}[{}]",
                func,
                escape_content(source_text, escape_refs)
            )
            .unwrap();
        }
        Block::Heading { depth, body_text } => {
            write_heading_prefix(*depth, out);
            write!(out, "#{}[{}]", func, escape_content(body_text, escape_refs)).unwrap();
        }
        Block::ListItem { body_text } => {
            out.push_str("- ");
            // The dsek resolution-clause word `att` is fixed boilerplate and
            // stays outside the wrapper, like the `/` and `:` of term lists.
            match resolution_clause_prefix(body_text) {
                Some(fixed) => {
                    out.push_str(fixed);
                    let rest = &body_text[fixed.len()..];
                    if !rest.is_empty() {
                        write!(out, "#{}[{}]", func, escape_content(rest, escape_refs)).unwrap();
                    }
                }
                None => {
                    write!(out, "#{}[{}]", func, escape_content(body_text, escape_refs)).unwrap();
                }
            }
        }
        Block::EnumItem { number, body_text } => {
            write_enum_prefix(*number, out);
            write!(out, "#{}[{}]", func, escape_content(body_text, escape_refs)).unwrap();
        }
        Block::TermItem { term, description } => {
            // The `:` is term-list syntax: it must stay outside the diff
            // wrapper, or the term-list parser sees no colon ("expected
            // colon"). See https://github.com/sou1118/typdiff/issues/70
            out.push_str("/ ");
            write!(out, "#{}[{}]", func, escape_content(term, escape_refs)).unwrap();
            out.push_str(": ");
            render_term_description(description, func, escape_refs, out);
        }
        // Raw blocks and equations are content-mode; they can be wrapped.
        Block::RawBlock { content } | Block::Equation { content, .. } => {
            write!(out, "#{}[{}]", func, escape_content(content, escape_refs)).unwrap();
        }
        // FuncCall without content-block arguments is code-mode (#import,
        // #show, etc.): wrapping it in a content block would change its
        // semantics, so added code passes through bare and deleted code is
        // commented. With content-block arguments (#appendix("…")[ … ],
        // #footnote[...]) the brackets are markup: their interiors wrap like
        // any added/deleted content, and the code scaffolds stay bare.
        Block::FuncCall { content } => {
            if crate::decompose_func_call(content).is_some() {
                render_func_call_content(content, func, escape_refs, out);
            } else if tag == DiffTag::Added {
                out.push_str(content);
            } else {
                for line in content.lines() {
                    write!(out, "// {line}").unwrap();
                    out.push('\n');
                }
                // Remove the trailing newline since the caller adds one.
                if out.ends_with('\n') {
                    out.pop();
                }
            }
        }
        Block::Parbreak => {} // paragraph breaks have no visual content to mark
    }
}

/// Render a term-item description, keeping nested list-item structure outside
/// the wrappers: typst_syntax nests list items inside the description markup,
/// so each nested item's prefix (indent, marker, dsek `att` clause) is emitted
/// bare and only the item body is wrapped.
fn render_term_description(description: &str, func: &str, escape_refs: bool, out: &mut String) {
    let segs = crate::diff::split_description_segments(description);
    let has_items = segs
        .iter()
        .any(|s| crate::diff::nested_item_prefix(s).is_some());
    if !has_items {
        // An empty (or whitespace-only) description gets no wrapper: the
        // colon alone is the whole rendering.
        if !description.trim().is_empty() {
            write!(
                out,
                "#{}[{}]",
                func,
                escape_content(description, escape_refs)
            )
            .unwrap();
        }
        return;
    }
    for seg in segs {
        match crate::diff::nested_item_prefix(seg) {
            Some((prefix, rest)) => {
                out.push_str(prefix);
                let body = rest.strip_suffix('\n').unwrap_or(rest);
                if !body.is_empty() {
                    write!(out, "#{}[{}]", func, escape_content(body, escape_refs)).unwrap();
                }
                if body.len() != rest.len() {
                    out.push('\n');
                }
            }
            // A trailing newline is a separator, not content: inside the
            // wrapper it makes the closing ] land next to the following
            // "- att" line, which Typst then fails to parse as a list.
            None => {
                let body = seg.strip_suffix('\n').unwrap_or(seg);
                if !body.is_empty() {
                    write!(out, "#{}[{}]", func, escape_content(body, escape_refs)).unwrap();
                }
                if body.len() != seg.len() {
                    out.push('\n');
                }
            }
        }
    }
}

/// Render an added or deleted func call that has content-block arguments
/// (`#appendix("…")[ … ]`, `#footnote[...]`): the code scaffolds (including
/// the brackets themselves) stay bare, and each content-block interior is
/// walked as markup — call tokens (`#quote(...)`, `#emph(...)`) stay bare
/// with their content brackets, while bare `[square brackets]` in markup are
/// literal text (they only mean content in code mode) and wrap together with
/// the text around them. This keeps code never inside a wrapper, matching
/// the modified path.
fn render_func_call_content(content: &str, func: &str, escape_refs: bool, out: &mut String) {
    let Some(segs) = crate::decompose_func_call(content) else {
        out.push_str(content);
        return;
    };
    for (i, scaffold) in segs.scaffold.iter().enumerate() {
        out.push_str(scaffold);
        if let Some(interior) = segs.contents.get(i) {
            let mut run = String::new();
            // A `[` is a content bracket only when it directly follows a
            // call token; any other bracket is markup text. Brackets nest
            // uniformly in the token stream, so a `]` closes whatever opener
            // is innermost — the stack remembers whether that opener was a
            // content bracket (bare `]`) or literal text (joins the run).
            let mut prev_call = false;
            let mut bracket_stack: Vec<bool> = Vec::new();
            for tok in crate::diff::tokenize_mixed(interior) {
                if tok == "[" {
                    if prev_call {
                        flush_content_run(&run, func, escape_refs, out);
                        run.clear();
                        bracket_stack.push(true);
                        out.push_str(tok);
                    } else {
                        run.push_str(tok);
                        bracket_stack.push(false);
                    }
                    prev_call = false;
                } else if tok == "]" {
                    if bracket_stack.pop().is_some_and(|content| content) {
                        flush_content_run(&run, func, escape_refs, out);
                        run.clear();
                        out.push_str(tok);
                    } else {
                        run.push_str(tok);
                    }
                    prev_call = false;
                } else if crate::diff::is_structural_token(tok) {
                    flush_content_run(&run, func, escape_refs, out);
                    run.clear();
                    // Deleted content must not leave refs and labels live
                    // (a deleted ref can fail to compile; a deleted label
                    // would create a duplicate anchor) — match the modified
                    // path's escape semantics.
                    if escape_refs {
                        if let Some(name) = tok.strip_prefix('@') {
                            out.push_str("\\@");
                            out.push_str(name);
                            prev_call = false;
                            continue;
                        }
                        if tok.starts_with('<') {
                            // Deleted label: suppressed, like render_spans.
                            prev_call = false;
                            continue;
                        }
                    }
                    out.push_str(tok);
                    prev_call = tok.starts_with('#');
                } else {
                    run.push_str(tok);
                    prev_call = false;
                }
            }
            flush_content_run(&run, func, escape_refs, out);
        }
    }
}

/// Wrap one accumulated text run (if non-blank) with the diff wrapper;
/// whitespace-only runs pass through verbatim (once).
fn flush_content_run(run: &str, func: &str, escape_refs: bool, out: &mut String) {
    let core = run.trim();
    if core.is_empty() {
        if !out.ends_with(char::is_whitespace) {
            out.push_str(run);
        }
        return;
    }
    out.push_str(&run[..run.len() - run.trim_start().len()]);
    write!(out, "#{}[{}]", func, escape_content(core, escape_refs)).unwrap();
    out.push_str(&run[run.trim_end().len()..]);
}

/// Render a modified block with per-span diff markup.
fn render_modified(kind: &BlockKind, spans: &[DiffSpan], out: &mut String) {
    match kind {
        BlockKind::Heading { depth } => write_heading_prefix(*depth, out),
        BlockKind::ListItem => out.push_str("- "),
        BlockKind::EnumItem { number } => write_enum_prefix(*number, out),
        BlockKind::TermItem => out.push_str("/ "),
        BlockKind::Paragraph => {}
        BlockKind::Atomic | BlockKind::Parbreak => {}
    }
    render_spans(spans, out);
}

/// Render diff spans with markup for deleted/inserted text.
///
/// Whitespace renders outside the wrappers (`#diff-added[för]` reads better
/// than `#diff-added[för ]`), and adjacent deleted/added wrappers glue: the
/// whitespace *between* two diff spans is dropped, whitespace at the edges of
/// a diff run renders raw (Typst collapses whitespace runs, so nothing
/// doubles visually; the glue rule keeps the run's wrappers adjacent).
fn render_spans(spans: &[DiffSpan], out: &mut String) {
    // Re-merge spans that would place an unbalanced code-context bracket
    // inside a wrapper (breaks the document); see stabilize_spans.
    let spans = &crate::diff::stabilize_spans(spans)[..];
    let mut prev_was_diff = false;
    for (idx, span) in spans.iter().enumerate() {
        if span.text.is_empty() {
            continue;
        }
        match span.tag {
            SpanTag::Equal => {
                // After `#diff-added[...]` or `#diff-deleted[...]`, a `(` or `[`
                // would be parsed as function arguments by Typst. Insert a
                // zero-width space to break the call syntax.
                if prev_was_diff && (span.text.starts_with('(') || span.text.starts_with('[')) {
                    out.push('\u{200B}');
                }
                out.push_str(&span.text);
                prev_was_diff = false;
            }
            SpanTag::Deleted | SpanTag::Inserted => {
                let deleted = span.tag == SpanTag::Deleted;
                let (lead, core, trail) = crate::diff::split_ws_edges(&span.text);
                if core.is_empty() {
                    // Whitespace-only span: emit once, collapsed against the
                    // previous output.
                    if !out.ends_with(char::is_whitespace) {
                        out.push_str(&span.text);
                    }
                    continue;
                }
                // Leading whitespace: dropped after a wrapper (glue) or when
                // the output already ends with whitespace, emitted otherwise
                // (it separates two words).
                if !prev_was_diff && !out.ends_with(char::is_whitespace) {
                    out.push_str(lead);
                }
                if is_label_only(core) {
                    if deleted {
                        // Nothing is emitted, so keep `prev_was_diff` tied to
                        // the last actual output.
                        continue;
                    }
                    out.push_str(core);
                    prev_was_diff = false;
                } else {
                    write!(
                        out,
                        "#{}[{}]",
                        if deleted {
                            "diff-deleted"
                        } else {
                            "diff-added"
                        },
                        escape_content(core, deleted)
                    )
                    .unwrap();
                    prev_was_diff = true;
                }
                // Trailing whitespace: dropped between two diff spans (the
                // wrappers glue), emitted at the end of a run.
                if !spans.get(idx + 1).is_some_and(|next| {
                    next.tag == SpanTag::Deleted || next.tag == SpanTag::Inserted
                }) {
                    out.push_str(trail);
                    if !trail.is_empty() {
                        // The wrapper's `]` is no longer the last character.
                        prev_was_diff = false;
                    }
                }
            }
        }
    }
}

/// Write the heading prefix (`= `, `== `, etc.).
fn write_heading_prefix(depth: usize, out: &mut String) {
    for _ in 0..depth {
        out.push('=');
    }
    out.push(' ');
}

/// Write the enum item prefix (`+ ` for auto, `{n}. ` for explicit).
fn write_enum_prefix(number: Option<usize>, out: &mut String) {
    match number {
        Some(n) => write!(out, "{}. ", n).unwrap(),
        None => out.push_str("+ "),
    }
}

/// Escape content so it can safely be placed inside a Typst content block `[...]`.
///
/// - Tracks bracket depth so that balanced `[...]` pairs are left untouched.
/// - Unbalanced `]` is escaped as `\]`.
/// - If the content ends with an odd number of backslashes, a trailing space is
///   appended to prevent the closing `]` from being interpreted as `\]`.
/// - When `escape_refs` is true, `@` is escaped as `\@` and `<` is escaped
///   as `\<` to suppress reference resolution and label creation (used for
///   deleted content where the referenced label may no longer exist or would
///   create duplicates). Label literals inside `#ref(<label>, ...)` are left
///   unchanged because they are code arguments rather than content labels.
fn escape_content(s: &str, escape_refs: bool) -> String {
    let mut result = String::with_capacity(s.len());
    let mut depth: i32 = 0;
    for (i, ch) in s.char_indices() {
        match ch {
            '[' => {
                depth += 1;
                result.push(ch);
            }
            ']' => {
                if depth > 0 {
                    depth -= 1;
                    result.push(ch);
                } else {
                    result.push('\\');
                    result.push(']');
                }
            }
            '@' if escape_refs => {
                result.push('\\');
                result.push('@');
            }
            // Bare deleted labels are escaped so they do not create anchors.
            // In `#ref(<label>, ...)`, though, the label is code and must stay bare.
            '<' if escape_refs && !is_ref_label_arg(s, i) => {
                result.push('\\');
                result.push('<');
            }
            _ => result.push(ch),
        }
    }
    // If the result ends with an odd number of backslashes, the closing `]`
    // added by the caller would be interpreted as `\]` (an escaped bracket).
    // Append a space to break the escape sequence.
    let trailing_backslashes = result.chars().rev().take_while(|&c| c == '\\').count();
    if trailing_backslashes % 2 != 0 {
        result.push(' ');
    }
    result
}

/// True when `label_start` points at the `<` in the first argument to `#ref(...)`.
fn is_ref_label_arg(s: &str, label_start: usize) -> bool {
    // First require a real Typst label literal. Then look left: the first
    // argument is preceded by `(`, and the call before that must be `#ref`.
    TypstLabel::end(&s[label_start..]).is_some()
        && s[..label_start]
            .trim_end()
            .strip_suffix('(')
            .is_some_and(|prefix| prefix.trim_end().ends_with("#ref"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_escape_content_no_special() {
        assert_eq!(escape_content("hello world", false), "hello world");
    }

    #[test]
    fn test_escape_content_balanced_brackets() {
        assert_eq!(escape_content("a [b] c", false), "a [b] c");
    }

    #[test]
    fn test_escape_content_unbalanced_bracket() {
        assert_eq!(escape_content("a ] b", false), "a \\] b");
    }

    #[test]
    fn test_escape_content_trailing_backslash() {
        assert_eq!(escape_content("text\\", false), "text\\ ");
    }

    #[test]
    fn test_escape_content_trailing_double_backslash() {
        assert_eq!(escape_content("text\\\\", false), "text\\\\");
    }

    #[test]
    fn test_escape_content_refs_not_escaped_by_default() {
        assert_eq!(escape_content("see @ref here", false), "see @ref here");
    }

    #[test]
    fn test_escape_content_refs_escaped_when_requested() {
        assert_eq!(escape_content("see @ref here", true), "see \\@ref here");
    }

    #[test]
    fn test_escape_content_labels_escaped_when_requested() {
        assert_eq!(escape_content("text <my-label>", true), "text \\<my-label>");
    }

    #[test]
    fn test_escape_content_ref_call_label_not_escaped_when_requested() {
        assert_eq!(
            escape_content("compare #ref(<tbl-cobalt-notes>, supplement: [])", true),
            "compare #ref(<tbl-cobalt-notes>, supplement: [])"
        );
    }

    #[test]
    fn test_is_label_only() {
        assert!(is_label_only("<my-label>"));
        assert!(is_label_only("  <my-label>  "));
        assert!(!is_label_only("text <label>"));
        assert!(!is_label_only("<a> <b>"));
        assert!(!is_label_only("no label"));
    }

    #[test]
    fn test_render_preamble() {
        let output = render(&[]);
        assert!(output.contains("#let diff-added"));
        assert!(output.contains("#let diff-deleted"));
    }

    #[test]
    fn test_render_unchanged() {
        let results = vec![DiffResult::Unchanged(Block::Paragraph {
            source_text: "Hello".into(),
        })];
        let output = render(&results);
        assert!(output.contains("\nHello\n"));
        let body = output.split("\n\n").last().unwrap();
        assert!(!body.contains("#diff-added["));
        assert!(!body.contains("#diff-deleted["));
    }

    #[test]
    fn test_render_added_paragraph() {
        let results = vec![DiffResult::Added(Block::Paragraph {
            source_text: "New text".into(),
        })];
        let output = render(&results);
        assert!(output.contains("#diff-added[New text]"));
    }

    #[test]
    fn test_render_deleted_paragraph_escapes_refs() {
        let results = vec![DiffResult::Deleted(Block::Paragraph {
            source_text: "see @old-ref here".into(),
        })];
        let output = render(&results);
        assert!(output.contains("#diff-deleted[see \\@old-ref here]"));
    }

    #[test]
    fn test_render_label_only_paragraph_not_wrapped() {
        let results = vec![DiffResult::Added(Block::Paragraph {
            source_text: "<my-label>".into(),
        })];
        let output = render(&results);
        assert!(output.contains("<my-label>"));
        assert!(!output.contains("#diff-added[<my-label>]"));
    }

    #[test]
    fn test_render_modified() {
        let results = vec![DiffResult::Modified {
            kind: BlockKind::Paragraph,
            spans: vec![
                DiffSpan {
                    tag: SpanTag::Equal,
                    text: "Hello ".into(),
                },
                DiffSpan {
                    tag: SpanTag::Deleted,
                    text: "world".into(),
                },
                DiffSpan {
                    tag: SpanTag::Inserted,
                    text: "there".into(),
                },
            ],
        }];
        let output = render(&results);
        assert!(output.contains("Hello #diff-deleted[world]#diff-added[there]"));
    }

    #[test]
    fn test_render_modified_label_bare() {
        let results = vec![DiffResult::Modified {
            kind: BlockKind::Paragraph,
            spans: vec![
                DiffSpan {
                    tag: SpanTag::Deleted,
                    text: "<old-label>".into(),
                },
                DiffSpan {
                    tag: SpanTag::Inserted,
                    text: "<new-label>".into(),
                },
            ],
        }];
        let output = render(&results);
        assert!(output.contains("<new-label>"));
        assert!(!output.contains("#diff-added[<new-label>]"));
        assert!(!output.contains("#diff-deleted[\\<old-label>]"));
    }

    #[test]
    fn test_render_skipped_deleted_label_keeps_diff_call_guard() {
        let results = vec![DiffResult::Modified {
            kind: BlockKind::Paragraph,
            spans: vec![
                DiffSpan {
                    tag: SpanTag::Deleted,
                    text: "old".into(),
                },
                DiffSpan {
                    tag: SpanTag::Deleted,
                    text: "<old-label>".into(),
                },
                DiffSpan {
                    tag: SpanTag::Equal,
                    text: "(next)".into(),
                },
            ],
        }];
        let output = render(&results);
        assert!(output.contains("#diff-deleted[old]\u{200B}(next)"));
    }
}
