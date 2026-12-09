use similar::{Algorithm, ChangeTag, DiffOp, TextDiff};

use crate::{
    Block, DiffResult, DiffSpan, SpanTag, TypstLabel, decompose_func_call, resolution_clause_prefix,
};

/// Diff two sequences of blocks, returning a list of diff results.
///
/// Uses Patience diff at the block level and word-level diff for modified blocks.
pub fn diff(old_blocks: &[Block], new_blocks: &[Block]) -> Vec<DiffResult> {
    let old_sigs: Vec<String> = old_blocks.iter().map(|b| b.signature()).collect();
    let new_sigs: Vec<String> = new_blocks.iter().map(|b| b.signature()).collect();

    let old_refs: Vec<&str> = old_sigs.iter().map(|s| s.as_str()).collect();
    let new_refs: Vec<&str> = new_sigs.iter().map(|s| s.as_str()).collect();

    let text_diff = TextDiff::configure()
        .algorithm(Algorithm::Patience)
        .diff_slices(&old_refs, &new_refs);

    let mut results = Vec::new();

    for op in text_diff.ops() {
        match *op {
            DiffOp::Equal { old_index, len, .. } => {
                for b in &old_blocks[old_index..(old_index + len)] {
                    results.push(DiffResult::Unchanged(b.clone()));
                }
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => {
                for b in &old_blocks[old_index..(old_index + old_len)] {
                    results.push(DiffResult::Deleted(b.clone()));
                }
            }
            DiffOp::Insert {
                new_index, new_len, ..
            } => {
                for b in &new_blocks[new_index..(new_index + new_len)] {
                    results.push(DiffResult::Added(b.clone()));
                }
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                process_replace(
                    &old_blocks[old_index..(old_index + old_len)],
                    &new_blocks[new_index..(new_index + new_len)],
                    &mut results,
                );
            }
        }
    }

    results
}

/// Compute character-level similarity ratio between two strings (0.0–1.0).
fn text_similarity(a: &str, b: &str) -> f32 {
    TextDiff::from_chars(a, b).ratio()
}

/// Process a Replace operation using similarity-based greedy matching.
///
/// Instead of pairing blocks by position, we compute similarity scores for all
/// compatible pairs and greedily match the most similar ones first. This produces
/// better word-level diffs when blocks are inserted or removed within a Replace region.
fn process_replace(old_range: &[Block], new_range: &[Block], results: &mut Vec<DiffResult>) {
    // 1. Build candidate pairs with similarity scores.
    let mut candidates: Vec<(usize, usize, f32)> = Vec::new();
    for (oi, old_b) in old_range.iter().enumerate() {
        if old_b.is_atomic() {
            continue;
        }
        let old_text = match old_b.diff_text() {
            Some(t) => t,
            None => continue,
        };
        for (ni, new_b) in new_range.iter().enumerate() {
            if new_b.is_atomic() || old_b.kind() != new_b.kind() {
                continue;
            }
            let new_text = match new_b.diff_text() {
                Some(t) => t,
                None => continue,
            };
            // Func-call blocks pair only when their scaffolds are identical:
            // the rendered spans keep a single copy of the scaffold, so a
            // scaffold difference would be silently dropped. Letting the pair
            // through would lose e.g. a function rename.
            let mut scaffold_matched = false;
            if let (
                Block::FuncCall {
                    content: old_content,
                },
                Block::FuncCall {
                    content: new_content,
                },
            ) = (old_b, new_b)
            {
                let (Some(old_segs), Some(new_segs)) = (
                    decompose_func_call(old_content),
                    decompose_func_call(new_content),
                ) else {
                    continue;
                };
                if old_segs.scaffold != new_segs.scaffold {
                    // Scaffolds differ: the pair may still be handled by the
                    // structural group differ (e.g. a dsek history entry was
                    // added inside a grouped argument). If not, the pair is
                    // skipped and the block falls back to delete + add — the
                    // rename-protection the gate exists for.
                    if diff_code_fragments(old_content, new_content).is_none() {
                        continue;
                    }
                }
                scaffold_matched = true;
            }
            // Same-depth headings pair like func-call scaffolds: the `=`/`==`
            // prefix is fixed structure and the title is exactly what should
            // be diffed — a replaced heading merges in place instead of
            // delete + add blocks.
            if let (
                Block::Heading {
                    depth: old_depth, ..
                },
                Block::Heading {
                    depth: new_depth, ..
                },
            ) = (old_b, new_b)
            {
                scaffold_matched |= old_depth == new_depth;
            }
            let ratio = text_similarity(&old_text, &new_text);
            // Identical scaffolds make pairing safe regardless of how
            // dissimilar the contents are (e.g. "hello" vs "goodbye" scores
            // far below the 0.5 threshold) — the contents are exactly what
            // should be diffed.
            if ratio < 0.5 && !scaffold_matched {
                continue;
            }
            candidates.push((oi, ni, ratio));
        }
    }

    // 2. Greedy match: sort by similarity descending, assign pairs.
    candidates.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap());

    // matched_old[oi] = Some(ni), matched_new[ni] = Some(oi)
    let mut matched_old: Vec<Option<usize>> = vec![None; old_range.len()];
    let mut matched_new: Vec<Option<usize>> = vec![None; new_range.len()];

    for (oi, ni, _ratio) in &candidates {
        if matched_old[*oi].is_none() && matched_new[*ni].is_none() {
            matched_old[*oi] = Some(*ni);
            matched_new[*ni] = Some(*oi);
        }
    }

    // 3. Emit results in document order.
    // First: unmatched old blocks as Deleted.
    for (oi, old_b) in old_range.iter().enumerate() {
        if matched_old[oi].is_none() {
            results.push(DiffResult::Deleted(old_b.clone()));
        }
    }

    // Then: new blocks in order — Modified if matched, Added if unmatched.
    for (ni, new_b) in new_range.iter().enumerate() {
        if let Some(oi) = matched_new[ni] {
            let old_b = &old_range[oi];
            let old_text = old_b.diff_text().unwrap();
            let new_text = new_b.diff_text().unwrap();
            // For term items, diff the term and the description separately with
            // the `:` separator as a fixed Equal span between them. The colon is
            // term-list syntax and must never be absorbed into a diff wrapper,
            // which would make the output a syntax error.
            let spans = match (old_b, new_b) {
                (
                    Block::TermItem {
                        term: old_term,
                        description: old_desc,
                    },
                    Block::TermItem {
                        term: new_term,
                        description: new_desc,
                    },
                ) => {
                    let mut spans = word_diff(old_term, new_term);
                    spans.push(DiffSpan {
                        tag: SpanTag::Equal,
                        text: ": ".into(),
                    });
                    spans.extend(diff_term_description(old_desc, new_desc));
                    coalesce_spans(spans)
                }
                // For list items starting with the resolution-clause word
                // `att`, that word is fixed Equal structure (like the term
                // item's colon) and only the rest is word-diffed. If either
                // side lacks the prefix, the whole body is diffed normally so
                // the clause's change of shape stays visible.
                (
                    Block::ListItem {
                        body_text: old_body,
                    },
                    Block::ListItem {
                        body_text: new_body,
                    },
                ) => {
                    match (
                        resolution_clause_prefix(old_body),
                        resolution_clause_prefix(new_body),
                    ) {
                        (Some(old_fixed), Some(new_fixed)) => {
                            let mut spans = vec![DiffSpan {
                                tag: SpanTag::Equal,
                                text: old_fixed.into(),
                            }];
                            spans.extend(word_diff(
                                &old_body[old_fixed.len()..],
                                &new_body[new_fixed.len()..],
                            ));
                            coalesce_spans(spans)
                        }
                        _ => word_diff(&old_text, &new_text),
                    }
                }
                // For func calls, the code scaffold is fixed Equal structure
                // and only the content-block arguments are word-diffed, so the
                // scaffold can never end up inside a diff wrapper.
                (
                    Block::FuncCall {
                        content: old_content,
                    },
                    Block::FuncCall {
                        content: new_content,
                    },
                ) => build_func_call_spans(old_content, new_content)
                    .or_else(|| diff_code_fragments(old_content, new_content))
                    .unwrap_or_else(|| word_diff(&old_text, &new_text)),
                _ => word_diff(&old_text, &new_text),
            };
            results.push(DiffResult::Modified {
                kind: old_b.kind(),
                spans,
            });
        } else {
            results.push(DiffResult::Added(new_b.clone()));
        }
    }
}

/// Build the spans for a paired func-call block: fixed `Equal` scaffold parts
/// around the word-diff of each content-block argument.
///
/// The pairing gate in `process_replace` guarantees both sides decompose to
/// segments with identical scaffolds; the `debug_assert` catches a gate that
/// stops honoring that, and the `None` return degrades to a plain word diff of
/// the whole block instead of a panic.
fn build_func_call_spans(old_content: &str, new_content: &str) -> Option<Vec<DiffSpan>> {
    let old_segs = decompose_func_call(old_content)?;
    let new_segs = decompose_func_call(new_content)?;
    if old_segs.scaffold != new_segs.scaffold {
        return None;
    }

    let mut spans = Vec::new();
    for (seg_index, (old_seg, new_seg)) in old_segs
        .contents
        .iter()
        .zip(new_segs.contents.iter())
        .enumerate()
    {
        spans.push(DiffSpan {
            tag: SpanTag::Equal,
            text: old_segs.scaffold[seg_index].clone(),
        });
        spans.extend(word_diff(old_seg, new_seg));
    }
    spans.push(DiffSpan {
        tag: SpanTag::Equal,
        text: old_segs.scaffold.last().unwrap().clone(),
    });
    Some(coalesce_spans(spans))
}

/// One top-level piece of a code fragment: plain text or a `( ... )` group.
#[derive(Debug, PartialEq)]
enum CodeFrag<'a> {
    Text(&'a str),
    Group(&'a str),
}

/// Split a code fragment into plain-text chunks and its top-level paren
/// groups (strings and comments are skipped; unclosed groups make this
/// return `None`). Bracket groups `[...]` count as plain text here — they
/// are handled by the leaf differ.
fn scan_code_fragments(s: &str) -> Option<Vec<CodeFrag<'_>>> {
    let mut frags = Vec::new();
    let mut text_start = 0;
    let mut i = 0;

    while i < s.len() {
        let c = s[i..].chars().next().unwrap();
        match c {
            '"' => {
                i += 1;
                while i < s.len() {
                    let sc = s[i..].chars().next().unwrap();
                    i += sc.len_utf8();
                    if sc == '\\' {
                        if let Some(ec) = s[i..].chars().next() {
                            i += ec.len_utf8();
                        }
                    } else if sc == '"' {
                        break;
                    }
                }
            }
            '/' if s[i + 1..].starts_with("//") || s[i + 1..].starts_with("/*") => {
                let rest = &s[i + 1..];
                i = if rest.starts_with("//") {
                    i + 1 + rest.find('\n').map_or(rest.len(), |p| p + 1)
                } else {
                    i + 1 + rest.find("*/").map_or(rest.len(), |p| p + 2)
                };
            }
            '(' => {
                if text_start < i {
                    frags.push(CodeFrag::Text(&s[text_start..i]));
                }
                let end = skip_balanced_checked(s, i, '(', ')')?;
                frags.push(CodeFrag::Group(&s[i..end]));
                i = end;
                text_start = i;
            }
            _ => i += c.len_utf8(),
        }
    }
    if text_start < s.len() {
        frags.push(CodeFrag::Text(&s[text_start..]));
    }
    Some(frags)
}

/// One top-level comma-separated item of a paren-group interior: its leading
/// whitespace (indentation) and its content, with separators stripped.
#[derive(Debug, PartialEq)]
struct CodeItem<'a> {
    leading_ws: &'a str,
    content: &'a str,
}

/// Split a paren-group interior on its top-level commas into items plus the
/// trailing whitespace after the last comma (or the whole interior when
/// there are no items). The third element says whether the interior ends
/// with a top-level trailing comma: in Typst that comma is load-bearing for
/// one-item groups (`(x,)` is a one-element array, `(x)` is a grouped
/// expression), so it must survive diffing. Strings, comments, and nested
/// paren groups do not split.
fn split_top_level_commas(s: &str) -> (Vec<CodeItem<'_>>, &str, bool) {
    let mut comma_positions = Vec::new();
    let mut depth: usize = 0;
    let mut i = 0;

    while i < s.len() {
        let c = s[i..].chars().next().unwrap();
        match c {
            '"' => {
                i += 1;
                while i < s.len() {
                    let sc = s[i..].chars().next().unwrap();
                    i += sc.len_utf8();
                    if sc == '\\' {
                        if let Some(ec) = s[i..].chars().next() {
                            i += ec.len_utf8();
                        }
                    } else if sc == '"' {
                        break;
                    }
                }
            }
            '/' if s[i + 1..].starts_with("//") || s[i + 1..].starts_with("/*") => {
                let rest = &s[i + 1..];
                i = if rest.starts_with("//") {
                    i + 1 + rest.find('\n').map_or(rest.len(), |p| p + 1)
                } else {
                    i + 1 + rest.find("*/").map_or(rest.len(), |p| p + 2)
                };
            }
            '(' => {
                depth += 1;
                i += 1;
            }
            ')' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            ',' if depth == 0 => {
                comma_positions.push(i);
                i += 1;
            }
            _ => i += c.len_utf8(),
        }
    }

    let mut bounds: Vec<&str> = Vec::with_capacity(comma_positions.len() + 1);
    let mut start = 0;
    for &p in &comma_positions {
        bounds.push(&s[start..p]);
        start = p + 1;
    }
    bounds.push(&s[start..]);

    let mut items = Vec::new();
    let mut tail = "";
    let mut trailing_comma = false;
    let last_idx = bounds.len().saturating_sub(1);
    for (idx, segment) in bounds.iter().enumerate() {
        let trimmed_start = segment.trim_start();
        let content = trimmed_start.trim_end();
        if content.is_empty() && idx == last_idx {
            // Whitespace-only final segment: tail, not an item. A whitespace
            // tail can only follow a comma, so this is a trailing comma —
            // except for a wholly empty interior, which has none.
            tail = segment;
            trailing_comma = !comma_positions.is_empty();
            break;
        }
        items.push(CodeItem {
            leading_ws: &segment[..segment.len() - trimmed_start.len()],
            content,
        });
        if idx == last_idx {
            // The item consumed the segment's content; only its trailing
            // whitespace is tail.
            tail = &trimmed_start[content.len()..];
        }
    }
    (items, tail, trailing_comma)
}

/// Wrap the content brackets of an added or deleted code item for highlight:
/// `[x]` becomes `[#diff-added[x]]` (or `#diff-deleted`). The output is
/// structural text (never inside a diff wrapper), so brackets at any paren
/// depth can be wrapped — the code keeps executing and the entry still
/// renders as a real row. Brackets inside strings or comments are left
/// alone. Deleted interiors escape refs, like other deleted content.
fn wrap_bracket_interiors(s: &str, func: &str, escape_refs: bool) -> String {
    let mut out = String::with_capacity(s.len() + 32);
    let mut i = 0;

    while i < s.len() {
        let c = s[i..].chars().next().unwrap();
        match c {
            '"' => {
                out.push(c);
                i += 1;
                while i < s.len() {
                    let sc = s[i..].chars().next().unwrap();
                    out.push(sc);
                    i += sc.len_utf8();
                    if sc == '\\' {
                        if let Some(ec) = s[i..].chars().next() {
                            out.push(ec);
                            i += ec.len_utf8();
                        }
                    } else if sc == '"' {
                        break;
                    }
                }
            }
            '/' if s[i + 1..].starts_with("//") || s[i + 1..].starts_with("/*") => {
                let rest = &s[i + 1..];
                let end = if rest.starts_with("//") {
                    i + 1 + rest.find('\n').map_or(rest.len(), |p| p + 1)
                } else {
                    i + 1 + rest.find("*/").map_or(rest.len(), |p| p + 2)
                };
                out.push_str(&s[i..end]);
                i = end;
            }
            '[' => match skip_balanced_checked(s, i, '[', ']') {
                Some(end) => {
                    let interior = &s[i + 1..end - 1];
                    out.push('[');
                    if !interior.is_empty() {
                        out.push('#');
                        out.push_str(func);
                        out.push('[');
                        out.push_str(&escape_bracket_interior(interior, escape_refs));
                        out.push(']');
                    }
                    out.push(']');
                    i = end;
                }
                None => {
                    out.push(c);
                    i += 1;
                }
            },
            _ => {
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    out
}

/// Diff two leaf items (no paren groups): when the text outside their
/// top-level content brackets is identical, the interiors word-diff.
/// Returns `None` when the scaffolds differ or either side has no brackets.
fn diff_bracket_leaf(old: &str, new: &str) -> Option<Vec<DiffSpan>> {
    let old_groups = scan_bracket_groups(old)?;
    let new_groups = scan_bracket_groups(new)?;
    if old_groups.1.len() != new_groups.1.len() {
        return None;
    }

    let mut spans = Vec::new();
    for (idx, (otext, ntext)) in old_groups.0.iter().zip(new_groups.0.iter()).enumerate() {
        if otext != ntext {
            return None;
        }
        spans.push(DiffSpan {
            tag: SpanTag::Equal,
            text: otext.to_string(),
        });
        if idx < old_groups.1.len() {
            // The brackets are scaffold and must be re-emitted around the
            // word-diff of the interior.
            spans.push(DiffSpan {
                tag: SpanTag::Equal,
                text: "[".into(),
            });
            spans.extend(word_diff(&old_groups.1[idx], &new_groups.1[idx]));
            spans.push(DiffSpan {
                tag: SpanTag::Equal,
                text: "]".into(),
            });
        }
    }
    Some(coalesce_spans(spans))
}

/// Split a leaf item into the text between top-level bracket groups and the
/// bracket interiors. Returns `None` when there are no brackets at all.
/// The text list has one more element than the interiors list.
fn scan_bracket_groups(s: &str) -> Option<(Vec<&str>, Vec<String>)> {
    let mut texts = Vec::new();
    let mut interiors = Vec::new();
    let mut text_start = 0;
    let mut i = 0;

    while i < s.len() {
        let c = s[i..].chars().next().unwrap();
        match c {
            '"' => {
                i += 1;
                while i < s.len() {
                    let sc = s[i..].chars().next().unwrap();
                    i += sc.len_utf8();
                    if sc == '\\' {
                        if let Some(ec) = s[i..].chars().next() {
                            i += ec.len_utf8();
                        }
                    } else if sc == '"' {
                        break;
                    }
                }
            }
            '/' if s[i + 1..].starts_with("//") || s[i + 1..].starts_with("/*") => {
                let rest = &s[i + 1..];
                i = if rest.starts_with("//") {
                    i + 1 + rest.find('\n').map_or(rest.len(), |p| p + 1)
                } else {
                    i + 1 + rest.find("*/").map_or(rest.len(), |p| p + 2)
                };
            }
            // Brackets at any paren depth: dsek history entries nest their
            // content brackets inside the entry's own parens.
            '[' => match skip_balanced_checked(s, i, '[', ']') {
                Some(end) => {
                    texts.push(&s[text_start..i]);
                    interiors.push(s[i + 1..end - 1].to_string());
                    i = end;
                    text_start = i;
                }
                None => i += 1,
            },
            _ => i += c.len_utf8(),
        }
    }
    if interiors.is_empty() {
        None
    } else {
        texts.push(&s[text_start..]);
        Some((texts, interiors))
    }
}

/// Escape a bracket interior for placement inside `#diff-added[...]` /
/// `#diff-deleted[...]`: an unbalanced `]` must be escaped so the wrapper
/// closes correctly, and on the deleted side refs and labels are suppressed
/// like in other deleted content.
fn escape_bracket_interior(s: &str, escape_refs: bool) -> String {
    let mut result = String::with_capacity(s.len());
    let mut depth: i32 = 0;
    for ch in s.chars() {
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
            '<' if escape_refs => {
                result.push('\\');
                result.push('<');
            }
            _ => result.push(ch),
        }
    }
    // A trailing odd number of backslashes would escape the wrapper's closing
    // bracket; append a space to break the sequence.
    let trailing_backslashes = result.chars().rev().take_while(|&c| c == '\\').count();
    if trailing_backslashes % 2 != 0 {
        result.push(' ');
    }
    result
}

/// Diff two code fragments structurally: descend into paren groups and diff
/// their top-level comma-separated items (dsek history entries, argument
/// lists, arrays). All structure is emitted as `Equal` spans — added items
/// keep their code shape with bracket interiors wrapped, deleted items are
/// commented out — so code is never placed inside a diff wrapper, where it
/// would render as literal text. Real diff spans appear only inside bracket
/// interiors of paired leaves. Returns `None` when the fragments cannot be
/// handled structurally; the caller falls back to a plain word diff.
fn diff_code_fragments(old: &str, new: &str) -> Option<Vec<DiffSpan>> {
    if old == new {
        return Some(vec![eq_span(old)]);
    }
    let old_frags = scan_code_fragments(old)?;
    let new_frags = scan_code_fragments(new)?;
    if old_frags.len() != new_frags.len() {
        return None;
    }

    let mut spans = Vec::new();
    for (of, nf) in old_frags.iter().zip(new_frags.iter()) {
        match (of, nf) {
            (CodeFrag::Text(ot), CodeFrag::Text(nt)) => {
                if ot != nt {
                    return None;
                }
                spans.push(eq_span(ot));
            }
            (CodeFrag::Group(og), CodeFrag::Group(ng)) => {
                let oi = og.strip_prefix('(')?.strip_suffix(')')?;
                let ni = ng.strip_prefix('(')?.strip_suffix(')')?;
                if oi == ni {
                    spans.push(eq_span(og));
                } else {
                    // The parens are structure and must survive verbatim.
                    spans.push(eq_span("("));
                    spans.extend(diff_group_interiors(oi, ni)?);
                    spans.push(eq_span(")"));
                }
            }
            _ => return None,
        }
    }
    Some(spans)
}

/// Diff the top-level comma items of two paren-group interiors. Items are
/// compared by content; separators are re-emitted uniformly (a comma after
/// every emitted item), since code-mode whitespace between items is
/// insignificant. The comma after the last item follows the side the tail is
/// taken from: a trailing comma is significant in Typst for one-item groups
/// (`(x,)` is a one-element array, `(x)` is a grouped expression), so it is
/// preserved rather than dropped.
fn diff_group_interiors(old: &str, new: &str) -> Option<Vec<DiffSpan>> {
    let (old_items, old_tail, old_trailing_comma) = split_top_level_commas(old);
    let (new_items, new_tail, new_trailing_comma) = split_top_level_commas(new);
    let old_contents: Vec<&str> = old_items.iter().map(|it| it.content).collect();
    let new_contents: Vec<&str> = new_items.iter().map(|it| it.content).collect();

    let text_diff = TextDiff::configure()
        .algorithm(Algorithm::Patience)
        .diff_slices(&old_contents, &new_contents);

    // Items equal up to trailing whitespace produce adjacent Delete and
    // Insert ops instead of a Replace; merge those so the paired-item logic
    // (recursion, leaf diffing) gets a chance before falling back to
    // wrapping both sides whole.
    let mut ops: Vec<DiffOp> = Vec::new();
    for op in text_diff.ops().iter().copied() {
        match (ops.last_mut(), op) {
            (
                Some(DiffOp::Delete {
                    old_index, old_len, ..
                }),
                DiffOp::Insert {
                    new_index, new_len, ..
                },
            ) => {
                let idx = *old_index;
                let len = *old_len;
                *ops.last_mut().unwrap() = DiffOp::Replace {
                    old_index: idx,
                    old_len: len,
                    new_index,
                    new_len,
                };
            }
            (
                Some(DiffOp::Insert {
                    new_index, new_len, ..
                }),
                DiffOp::Delete {
                    old_index, old_len, ..
                },
            ) => {
                let idx = *new_index;
                let len = *new_len;
                *ops.last_mut().unwrap() = DiffOp::Replace {
                    old_index,
                    old_len,
                    new_index: idx,
                    new_len: len,
                };
            }
            _ => ops.push(op),
        }
    }

    // Each emitted item is (leading_ws, transformed content); the item's
    // transform decides the tag. Structure itself is always Equal.
    let mut parts: Vec<(String, bool)> = Vec::new(); // (text, from_new_side)
    for op in ops {
        match op {
            DiffOp::Equal { old_index, len, .. } => {
                for item in &old_items[old_index..old_index + len] {
                    parts.push((format!("{}{}", item.leading_ws, item.content), false));
                }
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => {
                for item in &old_items[old_index..old_index + old_len] {
                    parts.push((
                        format!("{}{}", item.leading_ws, wrap_or_comment_old(item.content)),
                        false,
                    ));
                }
            }
            DiffOp::Insert {
                new_index, new_len, ..
            } => {
                for item in &new_items[new_index..new_index + new_len] {
                    parts.push((
                        format!(
                            "{}{}",
                            item.leading_ws,
                            wrap_bracket_interiors(item.content, "diff-added", false)
                        ),
                        true,
                    ));
                }
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                let paired = old_len.min(new_len);
                for k in 0..paired {
                    let o = &old_items[old_index + k];
                    let n = &new_items[new_index + k];
                    parts.extend(paired_item_parts(o, n));
                }
                for item in &old_items[old_index + paired..old_index + old_len] {
                    parts.push((
                        format!(
                            "{}{}",
                            item.leading_ws,
                            wrap_bracket_interiors(item.content, "diff-deleted", true)
                        ),
                        false,
                    ));
                }
                for item in &new_items[new_index + paired..new_index + new_len] {
                    parts.push((
                        format!(
                            "{}{}",
                            item.leading_ws,
                            wrap_bracket_interiors(item.content, "diff-added", false)
                        ),
                        true,
                    ));
                }
            }
        }
    }

    let tail = if new_items.is_empty() {
        old_tail
    } else {
        new_tail
    };
    // The tail comes from the new side when it has items, otherwise from the
    // old side; keep the trailing comma consistent with that side.
    let trailing_comma = if new_items.is_empty() {
        old_trailing_comma
    } else {
        new_trailing_comma
    };
    let mut spans = Vec::new();
    for (idx, (text, _)) in parts.iter().enumerate() {
        spans.push(eq_span(text));
        if idx + 1 != parts.len() || trailing_comma {
            spans.push(eq_span(","));
        }
    }
    if !parts.is_empty() {
        spans.push(eq_span(tail));
    }
    Some(spans)
}

/// Flatten spans into structural text: Equal spans pass through raw; real
/// diff spans are rendered as `#diff-deleted[...]` / `#diff-added[...]`
/// wrappers (with the deleted-side ref escaping), since the flatten step
/// re-emits them as literal code. Whitespace renders outside the wrappers
/// and adjacent diff wrappers glue, matching `render_spans`.
fn spans_to_text(spans: &[DiffSpan]) -> String {
    let mut out = String::new();
    let mut prev_was_diff = false;
    let stabilized = stabilize_spans(spans);
    for (idx, span) in stabilized.iter().enumerate() {
        if span.text.is_empty() {
            continue;
        }
        match span.tag {
            SpanTag::Equal => {
                out.push_str(&span.text);
                prev_was_diff = false;
            }
            SpanTag::Deleted | SpanTag::Inserted => {
                let deleted = span.tag == SpanTag::Deleted;
                let (lead, core, trail) = split_ws_edges(&span.text);
                if core.is_empty() {
                    if !out.ends_with(char::is_whitespace) {
                        out.push_str(&span.text);
                    }
                    continue;
                }
                if !prev_was_diff && !out.ends_with(char::is_whitespace) {
                    out.push_str(lead);
                }
                if !core.is_empty() {
                    out.push_str(if deleted {
                        "#diff-deleted["
                    } else {
                        "#diff-added["
                    });
                    out.push_str(&escape_bracket_interior(core, deleted));
                    out.push(']');
                    prev_was_diff = true;
                }
                if !stabilized.get(idx + 1).is_some_and(|next| {
                    next.tag == SpanTag::Deleted || next.tag == SpanTag::Inserted
                }) {
                    out.push_str(trail);
                    if !trail.is_empty() {
                        prev_was_diff = false;
                    }
                }
            }
        }
    }
    out
}

/// Emit the parts for two comma items in a Replace op: recursion when
/// possible, leaf bracket diffing next, and as the last resort a commented
/// old side plus a bare new side (a string or code value cannot carry a
/// highlight, and duplicating it would produce duplicate dict keys).
fn paired_item_parts(o: &CodeItem<'_>, n: &CodeItem<'_>) -> Vec<(String, bool)> {
    if o.content == n.content {
        return vec![(format!("{}{}", o.leading_ws, o.content), false)];
    }
    if let Some(s) = diff_code_fragments(o.content, n.content) {
        return vec![(format!("{}{}", o.leading_ws, spans_to_text(&s)), true)];
    }
    if let Some(s) = diff_bracket_leaf(o.content, n.content) {
        return vec![(format!("{}{}", o.leading_ws, spans_to_text(&s)), true)];
    }
    // The comment must be line-terminated: the separator logic appends the
    // comma (harmless inside the comment line), so the new side starts with
    // an explicit newline to escape the commented line.
    vec![
        (
            format!("{}{}", o.leading_ws, comment_out_item(o.content)),
            false,
        ),
        (
            format!("\n{}{}", n.leading_ws, wrap_or_add_new(n.content)),
            true,
        ),
    ]
}

/// Comment out a deleted code item, line by line (the established code-mode
/// deletion convention; used when an item has no content brackets to wrap).
fn comment_out_item(s: &str) -> String {
    s.lines()
        .map(|line| format!("// {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Deleted side of the last-resort pair fallback: keep the code shape with
/// bracket interiors struck when the item has content brackets (the entry
/// still renders, struck through); comment it out when it has none (a bare
/// string or code value cannot carry a highlight, and duplicating it would
/// produce duplicate dict keys).
fn wrap_or_comment_old(old_item: &str) -> String {
    if scan_bracket_groups(old_item).is_some() {
        wrap_bracket_interiors(old_item, "diff-deleted", true)
    } else {
        comment_out_item(old_item)
    }
}

/// Added side of the last-resort pair fallback: wrap bracket interiors when
/// present, otherwise pass the item through bare.
fn wrap_or_add_new(new_item: &str) -> String {
    if scan_bracket_groups(new_item).is_some() {
        wrap_bracket_interiors(new_item, "diff-added", false)
    } else {
        new_item.to_string()
    }
}

fn eq_span(text: &str) -> DiffSpan {
    DiffSpan {
        tag: SpanTag::Equal,
        text: text.to_string(),
    }
}

/// The fixed prefix of a nested structural line inside a term-item
/// description or content-block interior: leading whitespace, the line
/// marker (`-`, `+`, `/`, `=…` heading run, or `1.`-style enum), the
/// whitespace after it, and — for dsek resolution clauses — the standalone
/// word `att` plus its trailing whitespace. Returns `(prefix, rest)`, or
/// `None` for lines that do not start a structural line.
pub(crate) fn nested_item_prefix(s: &str) -> Option<(&str, &str)> {
    let after_indent = s.trim_start();
    let indent = &s[..s.len() - after_indent.len()];
    let marker_len = if after_indent.starts_with(['-', '+', '/']) {
        1
    } else if after_indent.starts_with('=') {
        // Heading markers are runs of `=` ("=", "==", …).
        after_indent.chars().take_while(|&c| c == '=').count()
    } else {
        let digits = after_indent
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .count();
        if digits > 0 && after_indent[digits..].starts_with(['.', ')']) {
            digits + 1
        } else {
            return None;
        }
    };
    let after_marker = &after_indent[marker_len..];
    // Typst requires whitespace (or line end) after the marker.
    if !after_marker.starts_with(char::is_whitespace) {
        return None;
    }
    let ws_len: usize = after_marker
        .chars()
        .take_while(|c| c.is_whitespace())
        .map(|c| c.len_utf8())
        .sum();
    let after_ws = &after_marker[ws_len..];
    // The dsek resolution-clause word stays outside the wrapper, like the
    // marker itself (mirrors the standalone ListItem treatment).
    if let Some(att) = resolution_clause_prefix(after_ws) {
        Some((
            &s[..indent.len() + marker_len + ws_len + att.len()],
            &after_ws[att.len()..],
        ))
    } else {
        Some((&s[..indent.len() + marker_len + ws_len], after_ws))
    }
}

/// Split a term-item description into segments: every nested list-item line
/// starts a new segment; other (continuation) lines are appended to the
/// current segment. Concatenating the segments reconstructs the description
/// verbatim.
pub(crate) fn split_description_segments(desc: &str) -> Vec<&str> {
    let mut segs: Vec<&str> = Vec::new();
    let mut seg_start = 0;
    let mut offset = 0;
    for line in desc.split_inclusive('\n') {
        if nested_item_prefix(line).is_some() {
            if offset > seg_start {
                segs.push(&desc[seg_start..offset]);
            }
            seg_start = offset;
        }
        offset += line.len();
    }
    if seg_start < desc.len() {
        segs.push(&desc[seg_start..]);
    }
    segs
}

/// Spans for a single added/removed description segment (or structural line
/// inside a content-block interior): the line keeps its prefix (indent,
/// marker, `att` clause) as Equal scaffold and wraps only the body; a plain
/// text segment wraps whole. Trailing newlines are separators, not content:
/// stripped from the body and re-emitted as Equal.
fn item_segment_spans(seg: &str, tag: SpanTag) -> Vec<DiffSpan> {
    match nested_item_prefix(seg) {
        Some((prefix, rest)) => {
            let mut spans = vec![eq_span(prefix)];
            let body = rest.trim_end_matches('\n');
            if !body.is_empty() {
                spans.push(DiffSpan {
                    tag,
                    text: body.into(),
                });
            }
            for _ in 0..rest.len() - body.len() {
                spans.push(eq_span("\n"));
            }
            spans
        }
        None => vec![DiffSpan {
            tag,
            text: seg.into(),
        }],
    }
}

/// Spans for a Replace run of description segments: zip old and new pairwise.
/// Two list items with an identical prefix keep the prefix Equal and word-diff
/// the bodies; anything else falls back to a plain word diff of the segments.
fn replace_description_segments(spans: &mut Vec<DiffSpan>, old_segs: &[&str], new_segs: &[&str]) {
    let paired = old_segs.len().min(new_segs.len());
    for k in 0..paired {
        let (o, n) = (&old_segs[k], &new_segs[k]);
        match (nested_item_prefix(o), nested_item_prefix(n)) {
            (Some((old_prefix, _)), Some((new_prefix, _))) if old_prefix == new_prefix => {
                spans.push(eq_span(old_prefix));
                let old_rest = &o[old_prefix.len()..];
                let new_rest = &n[new_prefix.len()..];
                // The segment's trailing newline is a separator, not content:
                // one side may lack it (last item). Diff the bodies without
                // it and follow the new side's newline as Equal scaffold.
                let old_body = old_rest.strip_suffix('\n').unwrap_or(old_rest);
                let (new_body, new_had_nl) = match new_rest.strip_suffix('\n') {
                    Some(b) => (b, true),
                    None => (new_rest, false),
                };
                spans.extend(word_diff(old_body, new_body));
                // Keep the separator if either side had it: a removed item
                // after this one still needs to start on its own line.
                if new_had_nl || old_body.len() != old_rest.len() {
                    spans.push(eq_span("\n"));
                }
            }
            _ => spans.extend(word_diff(o, n)),
        }
    }
    for seg in &old_segs[paired..] {
        spans.extend(item_segment_spans(seg, SpanTag::Deleted));
    }
    for seg in &new_segs[paired..] {
        spans.extend(item_segment_spans(seg, SpanTag::Inserted));
    }
}

/// Diff the descriptions of a paired term item at the nested-list-item level.
///
/// typst_syntax nests list items inside a term item's description markup, so
/// plain word-diffing lumps added/removed items into one big wrapper, `- att`
/// clauses included. Instead the description is split into segments (each
/// nested list-item line starts a segment) and the segments diff as units:
/// unchanged segments verbatim, added/removed items keep their fixed prefix
/// bare and wrap only the item body, replaced items word-diff pairwise after
/// their prefixes. Descriptions without nested items take the plain
/// word_diff path.
pub(crate) fn diff_term_description(old_desc: &str, new_desc: &str) -> Vec<DiffSpan> {
    let old_segs = split_description_segments(old_desc);
    let new_segs = split_description_segments(new_desc);
    let has_items = old_segs
        .iter()
        .chain(new_segs.iter())
        .any(|s| nested_item_prefix(s).is_some());
    if !has_items {
        return word_diff(old_desc, new_desc);
    }

    let diff = TextDiff::configure().diff_slices(&old_segs, &new_segs);
    let mut spans = Vec::new();
    let mut i = 0;
    while i < diff.ops().len() {
        match diff.ops()[i] {
            DiffOp::Equal { old_index, len, .. } => {
                spans.push(eq_span(&old_segs[old_index..old_index + len].concat()));
                i += 1;
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => {
                // A Replace may surface as adjacent Delete + Insert ops.
                if let Some(DiffOp::Insert {
                    new_index, new_len, ..
                }) = diff.ops().get(i + 1).copied()
                {
                    replace_description_segments(
                        &mut spans,
                        &old_segs[old_index..old_index + old_len],
                        &new_segs[new_index..new_index + new_len],
                    );
                    i += 2;
                } else {
                    for seg in &old_segs[old_index..old_index + old_len] {
                        spans.extend(item_segment_spans(seg, SpanTag::Deleted));
                    }
                    i += 1;
                }
            }
            DiffOp::Insert {
                new_index, new_len, ..
            } => {
                for seg in &new_segs[new_index..new_index + new_len] {
                    spans.extend(item_segment_spans(seg, SpanTag::Inserted));
                }
                i += 1;
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                replace_description_segments(
                    &mut spans,
                    &old_segs[old_index..old_index + old_len],
                    &new_segs[new_index..new_index + new_len],
                );
                i += 1;
            }
        }
    }
    spans
}

/// Tokenize text for diffing: ASCII alphanumeric runs form word tokens,
/// everything else (CJK characters, punctuation, whitespace) becomes an
/// individual single-character token.
///
/// Typst code expressions (`#func(...)`, references (`@label`), labels
/// (`<label>`), inline equations (`$...$`), and escape sequences (`\x`) are
/// treated as atomic tokens so the diff never fragments valid Typst syntax.
/// The trailing content block of a call (`#func[...]`) is recursed into: the
/// code part `#func(...)` stays atomic, while the bracket interior is
/// tokenized as normal markup so nested calls and words inside it are diffed.
///
/// This gives word-level granularity for Latin text while allowing
/// character-level precision for CJK text (which has no whitespace boundaries).
pub(crate) fn tokenize_mixed(s: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    tokenize_mixed_inner(s, &mut tokens);
    tokens
}

/// True when a token is structural (stays bare in Added/Deleted rendering):
/// func/code calls, bracket tokens, equations, refs, labels, escapes.
pub(crate) fn is_structural_token(tok: &str) -> bool {
    matches!(tok.chars().next(), Some('#' | '$' | '@' | '<' | '\\')) || tok == "[" || tok == "]"
}

/// Split text into `(leading whitespace, core, trailing whitespace)`.
pub(crate) fn split_ws_edges(text: &str) -> (&str, &str, &str) {
    (
        &text[..text.len() - text.trim_start().len()],
        text.trim(),
        &text[text.trim_end().len()..],
    )
}

fn tokenize_mixed_inner<'a>(s: &'a str, tokens: &mut Vec<&'a str>) {
    let mut i = 0;

    while i < s.len() {
        let c = s[i..].chars().next().unwrap();
        let c_len = c.len_utf8();

        if c == '#' {
            // Typst code expression: #identifier followed by (...) groups.
            // A trailing content block `[...]` is NOT consumed into the token:
            // the code scaffold stays one atomic token, the bracket interior is
            // tokenized recursively (so nested calls and words inside it are
            // diffed), and the closing `]` becomes its own token.
            let start = i;
            i += 1; // skip '#'
            if i < s.len() && s[i..].chars().next().unwrap().is_ascii_alphabetic() {
                // Consume identifier (letters, digits, hyphens, underscores)
                while i < s.len() {
                    let next = s[i..].chars().next().unwrap();
                    if next.is_ascii_alphanumeric() || next == '-' || next == '_' {
                        i += next.len_utf8();
                    } else {
                        break;
                    }
                }
                // Consume trailing paren (...) groups
                while i < s.len() {
                    let next = s[i..].chars().next().unwrap();
                    if next == '(' {
                        i = skip_balanced(s, i, '(', ')');
                    } else {
                        break;
                    }
                }
                tokens.push(&s[start..i]);
                if i < s.len() && s[i..].starts_with('[') {
                    match skip_balanced_checked(s, i, '[', ']') {
                        Some(end) => {
                            let interior = &s[i + 1..end - 1];
                            i = end;
                            // The opening bracket must be its own token (not
                            // merged into the `#func` prefix): a callee rename
                            // then deletes the balanced `#func` token, and the
                            // bracket is never carried inside a diff wrapper,
                            // where an unbalanced `[` in code context would
                            // swallow the wrapper's closing bracket.
                            tokens.push("[");
                            tokenize_mixed_inner(interior, tokens);
                            tokens.push("]");
                        }
                        None => {
                            // Unclosed bracket: cannot recurse safely; keep the
                            // whole remainder as one token (replacing the
                            // scaffold prefix just pushed).
                            tokens.pop();
                            tokens.push(&s[start..]);
                            i = s.len();
                        }
                    }
                }
            } else {
                // Standalone '#'
                tokens.push(&s[start..i]);
            }
        } else if c == '$' {
            // Inline equation: keep `$...$` as one atomic token. An unclosed
            // `$` falls back to a single-character token, like `<label>`.
            let start = i;
            i += find_closing_dollar(&s[start..]).unwrap_or(c_len);
            tokens.push(&s[start..i]);
        } else if c == '\\' {
            // Escape sequence: keep `\x` as one token so an escaped `$` in
            // markup never opens an equation.
            let start = i;
            i += c_len;
            if let Some(next) = s[i..].chars().next() {
                i += next.len_utf8();
            }
            tokens.push(&s[start..i]);
        } else if c == '@' {
            // Typst reference: @label (alphanumeric, hyphens, underscores,
            // colons — matching typst_syntax's Ref node; a trailing `.` is a
            // sentence period, verified against typst_syntax).
            let start = i;
            i += 1; // skip '@'
            while i < s.len() {
                let next = s[i..].chars().next().unwrap();
                if next.is_ascii_alphanumeric() || matches!(next, '-' | '_' | ':') {
                    i += next.len_utf8();
                } else {
                    break;
                }
            }
            tokens.push(&s[start..i]);
        } else if c == '<' {
            let start = i;
            if let Some(end) = TypstLabel::end(&s[start..]) {
                i += end;
            } else {
                i += c_len;
            }
            tokens.push(&s[start..i]);
        } else if c.is_alphanumeric() && !is_ideographic(c) {
            let mut end = i + c_len;
            while end < s.len() {
                let next = s[end..].chars().next().unwrap();
                if !next.is_alphanumeric() || is_ideographic(next) {
                    break;
                }
                end += next.len_utf8();
            }
            // Leading whitespace attaches to the word that follows it
            // (git-style word diff): standalone space tokens would anchor the
            // diff between rewritten runs and prevent run coalescing, and
            // trailing attachment would make a sentence-final word unequal to
            // its own continuation ("kapitlet" vs "kapitlet ").
            let mut start = i;
            while let Some(last) = tokens.last() {
                if !last.chars().all(char::is_whitespace) {
                    break;
                }
                start -= last.len();
                tokens.pop();
            }
            tokens.push(&s[start..end]);
            i = end;
        } else {
            tokens.push(&s[i..i + c_len]);
            i += c_len;
        }
    }
}

/// Skip over a balanced delimiter group starting at position `i`.
/// Returns the position after the closing delimiter.
/// If unbalanced, returns the end of the string.
pub(crate) fn skip_balanced(s: &str, start: usize, open: char, close: char) -> usize {
    skip_balanced_checked(s, start, open, close).unwrap_or(s.len())
}

/// Like [`skip_balanced`], but returns `None` when the group is unbalanced
/// (no matching close at depth 0).
pub(crate) fn skip_balanced_checked(
    s: &str,
    start: usize,
    open: char,
    close: char,
) -> Option<usize> {
    let mut i = start;
    let mut depth: i32 = 0;

    while i < s.len() {
        let c = s[i..].chars().next().unwrap();
        let c_len = c.len_utf8();
        if c == '\\' {
            // Skip escaped character
            i += c_len;
            if i < s.len() {
                let next = s[i..].chars().next().unwrap();
                i += next.len_utf8();
            }
            continue;
        }
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some(i + c_len);
            }
        }
        i += c_len;
    }
    None
}

/// Byte length of the inline equation at the start of `s`, if it is closed.
///
/// `s` must start with `$`. Scans forward for the matching `$`, skipping
/// escaped characters (`\$`) and quoted strings (`"a $ b"`), since a `$`
/// inside either does not end the equation. Returns `None` when unclosed.
fn find_closing_dollar(s: &str) -> Option<usize> {
    let mut in_string = false;
    let mut chars = s.char_indices().skip(1);
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '"' => in_string = !in_string,
            '$' if !in_string => return Some(i + c.len_utf8()),
            _ => {}
        }
    }
    None
}

/// Sentence-pair similarity above which a replaced sentence word-diffs
/// instead of rendering whole. Measured from the user's hand-written ideal
/// diff (d.typ): its whole-wrapped sentence pairs score ≤ 0.66 and its
/// word-diffed pairs ≥ 0.76 — 0.7 sits in the gap. (The block level keeps
/// its own, more permissive threshold.)
const SENTENCE_SIMILARITY_THRESHOLD: f32 = 0.7;

/// Abbreviations whose trailing period is not a sentence boundary (checked
/// against the sentence text accumulated so far). Deliberately short — a
/// miss only degrades that region to word-level granularity.
const ABBREVIATIONS: [&str; 7] = ["t.ex.", "bl.a.", "d.v.s.", "m.m.", "o.s.v.", "osv.", "etc."];

/// Group a token stream into units: sentences (`.`/`!`/`?` + whitespace,
/// outside code brackets, not an abbreviation) and structural lines
/// (headings `=…`, list items `-`/`+`/`/`/`N.` at line start — their
/// markers can then stay bare while their content diffs). The last token
/// closes the final unit. Unit texts are contiguous slices that concatenate
/// back to `s` verbatim.
///
/// Only CODE-context brackets count for the sentence-boundary guard (a `[`
/// directly after a call token): a diff span containing an unbalanced code
/// bracket breaks the document (it swallows or escapes the wrapper's
/// closing bracket). Literal markup brackets (`[SYFTE]`) are harmless and
/// do not suppress boundaries — content constructs like `#columns(2)[…]`
/// span the whole interior, so suppressing boundaries inside them would
/// defeat the structural-line splitting.
fn partition_sentences<'a>(s: &'a str, tokens: &[&'a str]) -> Vec<&'a str> {
    let mut sentences = Vec::new();
    let mut offset = 0;
    let mut sent_start = 0;
    let mut code_depth: i32 = 0;
    let mut at_line_start = true;
    for (idx, tok) in tokens.iter().enumerate() {
        let marker_line =
            at_line_start && (*tok == "-" || *tok == "/" || tok.chars().all(|c| c == '='));
        if marker_line && offset > sent_start {
            sentences.push(&s[sent_start..offset]);
            sent_start = offset;
        }
        offset += tok.len();
        // Code brackets: a `[` directly after a call token opens content;
        // any `]` inside an open code bracket closes the innermost one.
        if *tok == "[" {
            if idx > 0 && tokens[idx - 1].starts_with('#') {
                code_depth += 1;
            }
        } else if *tok == "]" && code_depth > 0 {
            code_depth -= 1;
        }
        let ends_sentence = code_depth <= 0
            && matches!(*tok, "." | "!" | "?")
            && tokens
                .get(idx + 1)
                .is_some_and(|next| next.starts_with(char::is_whitespace))
            && !ABBREVIATIONS
                .iter()
                .any(|a| s[sent_start..offset].ends_with(a));
        if ends_sentence || idx + 1 == tokens.len() {
            sentences.push(&s[sent_start..offset]);
            sent_start = offset;
        }
        // Whitespace tokens keep/establish line-start state; a "\n" starts a
        // new line anywhere. Any other token means mid-line.
        at_line_start = if tok.chars().all(char::is_whitespace) {
            at_line_start || tok.contains('\n')
        } else {
            false
        };
    }
    sentences
}

/// Perform mixed-granularity diff and return coalesced spans.
///
/// Sentences are the diff unit: unchanged sentences pass through, similar
/// sentence pairs word-diff (token level), and dissimilar or unpaired
/// sentences render whole — a rewritten sentence must not interleave
/// fragments around the few words it shares with its replacement.
fn word_diff(old_text: &str, new_text: &str) -> Vec<DiffSpan> {
    let old_tokens = tokenize_mixed(old_text);
    let new_tokens = tokenize_mixed(new_text);
    let old_sentences = partition_sentences(old_text, &old_tokens);
    let new_sentences = partition_sentences(new_text, &new_tokens);

    let diff = TextDiff::configure().diff_slices(&old_sentences, &new_sentences);

    let mut raw_spans: Vec<DiffSpan> = Vec::new();
    let ops = diff.ops();
    let mut i = 0;
    while i < ops.len() {
        match ops[i] {
            DiffOp::Equal { old_index, len, .. } => {
                raw_spans.push(eq_span(&old_sentences[old_index..old_index + len].concat()));
                i += 1;
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => {
                // A Replace may surface as adjacent Delete + Insert ops.
                if let Some(DiffOp::Insert {
                    new_index, new_len, ..
                }) = ops.get(i + 1).copied()
                {
                    sentence_replace(
                        &mut raw_spans,
                        &old_sentences[old_index..old_index + old_len],
                        &new_sentences[new_index..new_index + new_len],
                    );
                    i += 2;
                } else {
                    for s in &old_sentences[old_index..old_index + old_len] {
                        raw_spans.push(DiffSpan {
                            tag: SpanTag::Deleted,
                            text: (*s).into(),
                        });
                    }
                    i += 1;
                }
            }
            DiffOp::Insert {
                new_index, new_len, ..
            } => {
                for s in &new_sentences[new_index..new_index + new_len] {
                    raw_spans.push(DiffSpan {
                        tag: SpanTag::Inserted,
                        text: (*s).into(),
                    });
                }
                i += 1;
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                sentence_replace(
                    &mut raw_spans,
                    &old_sentences[old_index..old_index + old_len],
                    &new_sentences[new_index..new_index + new_len],
                );
                i += 1;
            }
        }
    }

    coalesce_spans(rediff_func_call_pairs(raw_spans))
}

/// Spans for a Replace run of sentences: similar pairs word-diff; the
/// dissimilar ones group into runs — all grouped old sentences first, then
/// all grouped new sentences (coalescing renders each run as one wrapper),
/// matching the hand-written ideal's -/-/+/+ shape instead of alternating
/// -/+/-/+ per position.
fn sentence_replace(spans: &mut Vec<DiffSpan>, old: &[&str], new: &[&str]) {
    let paired = old.len().min(new.len());
    let mut pending_del: Vec<&str> = Vec::new();
    let mut pending_ins: Vec<&str> = Vec::new();
    let flush_pending =
        |spans: &mut Vec<DiffSpan>, pending_del: &mut Vec<&str>, pending_ins: &mut Vec<&str>| {
            for s in pending_del.drain(..) {
                spans.push(DiffSpan {
                    tag: SpanTag::Deleted,
                    text: s.into(),
                });
            }
            for s in pending_ins.drain(..) {
                spans.push(DiffSpan {
                    tag: SpanTag::Inserted,
                    text: s.into(),
                });
            }
        };
    for k in 0..paired {
        if text_similarity(old[k], new[k]) >= SENTENCE_SIMILARITY_THRESHOLD {
            flush_pending(spans, &mut pending_del, &mut pending_ins);
            spans.extend(token_diff_spans(old[k], new[k]));
        } else {
            match (nested_item_prefix(old[k]), nested_item_prefix(new[k])) {
                // Two structural lines sharing a marker (a renamed heading, a
                // rewritten list item): the marker is structure and stays
                // bare; the bodies render whole (the pair already failed the
                // similarity gate). Emitted immediately so the marker stays
                // attached to its own body.
                (Some((old_prefix, old_rest)), Some((new_prefix, _)))
                    if old_prefix == new_prefix =>
                {
                    flush_pending(spans, &mut pending_del, &mut pending_ins);
                    spans.push(eq_span(old_prefix));
                    let old_body = old_rest.strip_suffix('\n').unwrap_or(old_rest);
                    let new_rest = &new[k][new_prefix.len()..];
                    let new_body = new_rest.strip_suffix('\n').unwrap_or(new_rest);
                    spans.push(DiffSpan {
                        tag: SpanTag::Deleted,
                        text: old_body.into(),
                    });
                    spans.push(DiffSpan {
                        tag: SpanTag::Inserted,
                        text: new_body.into(),
                    });
                    if old_body.len() != old_rest.len() || new_body.len() != new_rest.len() {
                        spans.push(eq_span("\n"));
                    }
                }
                _ => {
                    pending_del.push(old[k]);
                    pending_ins.push(new[k]);
                }
            }
        }
    }
    flush_pending(spans, &mut pending_del, &mut pending_ins);
    for s in &old[paired..] {
        spans.push(DiffSpan {
            tag: SpanTag::Deleted,
            text: (*s).into(),
        });
    }
    for s in &new[paired..] {
        spans.push(DiffSpan {
            tag: SpanTag::Inserted,
            text: (*s).into(),
        });
    }
}

/// Token-level diff (the former `word_diff` body): tokenize, diff token
/// sequences, re-diff paired atomic func-call tokens, coalesce. Used for
/// sentence pairs above the similarity threshold.
fn token_diff_spans(old_text: &str, new_text: &str) -> Vec<DiffSpan> {
    let old_tokens = tokenize_mixed(old_text);
    let new_tokens = tokenize_mixed(new_text);

    let diff = TextDiff::configure().diff_slices(&old_tokens, &new_tokens);

    let raw_spans: Vec<DiffSpan> = diff
        .iter_all_changes()
        .map(|change| DiffSpan {
            tag: match change.tag() {
                ChangeTag::Equal => SpanTag::Equal,
                ChangeTag::Delete => SpanTag::Deleted,
                ChangeTag::Insert => SpanTag::Inserted,
            },
            text: change.value().to_string(),
        })
        .collect();

    coalesce_spans(rediff_func_call_pairs(raw_spans))
}

/// True for CJK ideographs and related unified-ideograph code points: these
/// become individual tokens (no whitespace boundaries to diff against), while
/// other alphabets — Latin with diacritics included — form word tokens.
fn is_ideographic(c: char) -> bool {
    matches!(c as u32,
        0x2E80..=0x9FFF   // CJK radicals through unified ideographs
        | 0xF900..=0xFAFF // CJK compatibility ideographs
        | 0x20000..=0x3FFFF // extensions B and beyond
    )
}

/// True when the token is an atomic func call as emitted by `tokenize_mixed`:
/// `#` + identifier + at least one `(...)` group, no trailing content block
/// (the tokenizer pushes `[` as a separate token).
fn is_func_call_token(s: &str) -> bool {
    let b = s.as_bytes();
    if b.first() != Some(&b'#') {
        return false;
    }
    let mut i = 1;
    if !b.get(i).is_some_and(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'-' || b[i] == b'_') {
        i += 1;
    }
    i < b.len() && b[i] == b'('
}

/// Re-diff paired atomic func-call tokens inside a token-level diff.
///
/// When a whole `#func(...)` token is deleted and its counterpart inserted
/// (e.g. a `#table(...)` inside a trailing content block whose cells changed),
/// emitting both whole calls as diff spans defeats word-level diffing of the
/// interior. Instead, pair them through the same machinery block-level
/// FuncCall pairs use: identical scaffolds word-diff each content-block
/// argument, otherwise the structural group differ takes over. When neither
/// can handle the pair, the original whole-token spans are kept.
fn rediff_func_call_pairs(spans: Vec<DiffSpan>) -> Vec<DiffSpan> {
    let mut result: Vec<DiffSpan> = Vec::with_capacity(spans.len());
    let mut idx = 0;
    while idx < spans.len() {
        let span = &spans[idx];
        // A Replace op surfaces as a Delete run followed by an Insert run (or
        // the reverse). Only a single-token pair on each side can be a whole
        // func call; longer runs keep the original spans.
        let rediffed = match span.tag {
            SpanTag::Equal => None,
            SpanTag::Deleted | SpanTag::Inserted => {
                let second = spans.get(idx + 1).filter(|s| {
                    s.tag != span.tag
                        && is_func_call_token(&span.text)
                        && is_func_call_token(&s.text)
                });
                second.and_then(|s| {
                    // `build_func_call_spans` takes (old, new); order by tag.
                    let (old, new) = if span.tag == SpanTag::Deleted {
                        (&span.text, &s.text)
                    } else {
                        (&s.text, &span.text)
                    };
                    build_func_call_spans(old, new).or_else(|| diff_code_fragments(old, new))
                })
            }
        };
        if let Some(inner) = rediffed {
            result.extend(inner);
            idx += 2;
        } else {
            result.push(span.clone());
            idx += 1;
        }
    }
    result
}

/// Merge adjacent spans that have the same tag.
/// Re-merge diff spans so that no Deleted/Inserted span ends with an
/// unbalanced `[`: a code-context bracket inside a diff wrapper would swallow
/// the wrapper's closing bracket and break the document (e.g. a deleted
/// dsek `#remove[...]` construct split into `[`-bearing fragments). A span
/// that opens more brackets than it closes absorbs following spans of any
/// tag until the brackets balance; if they never do, its `#` is escaped so
/// the leftover brackets render as literal text.
pub(crate) fn stabilize_spans(spans: &[DiffSpan]) -> Vec<DiffSpan> {
    let mut result: Vec<DiffSpan> = Vec::new();
    let mut idx = 0;
    while idx < spans.len() {
        let span = &spans[idx];
        idx += 1;
        if span.tag == SpanTag::Equal || bracket_balance(&span.text) <= 0 {
            // Equal spans are written raw, and a diff span that closes at
            // least as many brackets as it opens is safe (escape_content
            // escapes a surplus `]`). Only a net-open bracket needs merging.
            result.push(span.clone());
            continue;
        }
        // A diff span opening unbalanced brackets: absorb until balanced.
        let mut merged = span.clone();
        while bracket_balance(&merged.text) > 0 && idx < spans.len() {
            let next = &spans[idx];
            idx += 1;
            merged.text.push_str(&next.text);
            // Label spans absorbed into a wrapper lose their special
            // handling; that is correct here since they are inside the
            // deleted/added construct being re-merged.
        }
        if bracket_balance(&merged.text) > 0 {
            // Never balances: escape the code trigger so the brackets render
            // as literal text instead of breaking the wrapper.
            merged.text = merged.text.replace('#', "\\#");
        }
        result.push(merged);
    }
    result
}

/// Net bracket balance of a text chunk: >= 0 means it closes everything it
/// opens. Escaped characters are skipped.
fn bracket_balance(s: &str) -> i32 {
    let mut balance: i32 = 0;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '[' => balance += 1,
            ']' => balance -= 1,
            _ => {}
        }
    }
    balance
}

fn coalesce_spans(spans: Vec<DiffSpan>) -> Vec<DiffSpan> {
    let mut result: Vec<DiffSpan> = Vec::new();
    for span in spans {
        if let Some(last) = result.last_mut()
            && last.tag == span.tag
        {
            last.text.push_str(&span.text);
            continue;
        }
        result.push(span);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BlockKind;

    #[test]
    fn test_identical_blocks() {
        let blocks = vec![Block::Paragraph {
            source_text: "Hello world".into(),
        }];
        let results = diff(&blocks, &blocks);
        assert_eq!(results.len(), 1);
        assert!(matches!(&results[0], DiffResult::Unchanged(_)));
    }

    #[test]
    fn test_added_block() {
        let old = vec![];
        let new = vec![Block::Paragraph {
            source_text: "New text".into(),
        }];
        let results = diff(&old, &new);
        assert_eq!(results.len(), 1);
        assert!(matches!(&results[0], DiffResult::Added(_)));
    }

    #[test]
    fn test_deleted_block() {
        let old = vec![Block::Paragraph {
            source_text: "Old text".into(),
        }];
        let new = vec![];
        let results = diff(&old, &new);
        assert_eq!(results.len(), 1);
        assert!(matches!(&results[0], DiffResult::Deleted(_)));
    }

    #[test]
    fn test_modified_paragraph() {
        let old = vec![Block::Paragraph {
            source_text: "This is old text".into(),
        }];
        let new = vec![Block::Paragraph {
            source_text: "This is new text".into(),
        }];
        let results = diff(&old, &new);
        assert_eq!(results.len(), 1);
        if let DiffResult::Modified { kind, spans } = &results[0] {
            assert_eq!(*kind, BlockKind::Paragraph);
            assert!(
                spans
                    .iter()
                    .any(|s| s.tag == SpanTag::Deleted && s.text.contains("old"))
            );
            assert!(
                spans
                    .iter()
                    .any(|s| s.tag == SpanTag::Inserted && s.text.contains("new"))
            );
        } else {
            panic!("expected Modified, got {:?}", results[0]);
        }
    }

    #[test]
    fn test_atomic_blocks_not_modified() {
        let old = vec![Block::RawBlock {
            content: "```rust\nold code\n```".into(),
        }];
        let new = vec![Block::RawBlock {
            content: "```rust\nnew code\n```".into(),
        }];
        let results = diff(&old, &new);
        // Atomic blocks should stay as Delete + Insert, not Modified.
        assert!(results.iter().any(|r| matches!(r, DiffResult::Deleted(_))));
        assert!(results.iter().any(|r| matches!(r, DiffResult::Added(_))));
    }

    #[test]
    fn test_similarity_matching_with_insertion() {
        // Old: [A, B]  New: [A', X, B'] where A'/B' are minor edits, X is new.
        // Positional pairing would pair A-A', B-X (wrong). Similarity should pair A-A', B-B'.
        let old = vec![
            Block::Paragraph {
                source_text: "The first paragraph about networks.".into(),
            },
            Block::Paragraph {
                source_text: "The second paragraph about routing.".into(),
            },
        ];
        let new = vec![
            Block::Paragraph {
                source_text: "The first paragraph about network systems.".into(),
            },
            Block::Paragraph {
                source_text: "A completely new paragraph about security.".into(),
            },
            Block::Paragraph {
                source_text: "The second paragraph about routing protocols.".into(),
            },
        ];

        let mut results = Vec::new();
        process_replace(&old, &new, &mut results);

        // Should produce: Modified(A→A'), Added(X), Modified(B→B')
        // Not: Modified(A→A'), Modified(B→X), Added(B')
        let modified_count = results
            .iter()
            .filter(|r| matches!(r, DiffResult::Modified { .. }))
            .count();
        let added_count = results
            .iter()
            .filter(|r| matches!(r, DiffResult::Added(_)))
            .count();
        assert_eq!(
            modified_count, 2,
            "expected 2 Modified, got results: {results:?}"
        );
        assert_eq!(added_count, 1, "expected 1 Added, got results: {results:?}");

        // The Modified blocks should contain word-level changes, not whole-block replacements.
        if let DiffResult::Modified { spans, .. } = &results[0] {
            assert!(
                spans.iter().any(|s| s.tag == SpanTag::Equal),
                "first Modified should have Equal spans (word-level diff)"
            );
        }
    }

    #[test]
    fn test_similarity_matching_with_deletion() {
        // Old: [A, X, B]  New: [A', B'] — X was removed, A and B had minor edits.
        let old = vec![
            Block::Paragraph {
                source_text: "Introduction to the research topic.".into(),
            },
            Block::Paragraph {
                source_text: "This paragraph will be removed entirely.".into(),
            },
            Block::Paragraph {
                source_text: "Conclusion of the research topic.".into(),
            },
        ];
        let new = vec![
            Block::Paragraph {
                source_text: "Introduction to the research subject.".into(),
            },
            Block::Paragraph {
                source_text: "Conclusion of the research subject.".into(),
            },
        ];

        let mut results = Vec::new();
        process_replace(&old, &new, &mut results);

        let modified_count = results
            .iter()
            .filter(|r| matches!(r, DiffResult::Modified { .. }))
            .count();
        let deleted_count = results
            .iter()
            .filter(|r| matches!(r, DiffResult::Deleted(_)))
            .count();
        assert_eq!(
            modified_count, 2,
            "expected 2 Modified, got results: {results:?}"
        );
        assert_eq!(
            deleted_count, 1,
            "expected 1 Deleted, got results: {results:?}"
        );
    }

    #[test]
    fn test_similarity_low_ratio_no_match() {
        // Two completely different paragraphs should not be matched (ratio < 0.5).
        let old = vec![Block::Paragraph {
            source_text: "AAAA BBBB CCCC DDDD".into(),
        }];
        let new = vec![Block::Paragraph {
            source_text: "XXXX YYYY ZZZZ WWWW".into(),
        }];

        let mut results = Vec::new();
        process_replace(&old, &new, &mut results);

        // With no similarity, should fall back to Deleted + Added.
        assert!(
            results.iter().any(|r| matches!(r, DiffResult::Deleted(_))),
            "expected Deleted"
        );
        assert!(
            results.iter().any(|r| matches!(r, DiffResult::Added(_))),
            "expected Added"
        );
        assert!(
            !results
                .iter()
                .any(|r| matches!(r, DiffResult::Modified { .. })),
            "should not produce Modified for dissimilar blocks"
        );
    }

    #[test]
    fn test_similarity_different_kinds_not_paired() {
        // A Paragraph and a ListItem should not be paired even if text is similar.
        let old = vec![Block::Paragraph {
            source_text: "Some shared text here.".into(),
        }];
        let new = vec![Block::ListItem {
            body_text: "Some shared text here.".into(),
        }];

        let mut results = Vec::new();
        process_replace(&old, &new, &mut results);

        assert!(
            !results
                .iter()
                .any(|r| matches!(r, DiffResult::Modified { .. })),
            "different block kinds should not produce Modified"
        );
    }

    #[test]
    fn test_tokenize_typst_funccall_atomic() {
        // The code part `#footnote` stays one token; the trailing content
        // bracket is tokenized recursively so its interior can be diffed.
        let tokens = tokenize_mixed("before #footnote[https://example.com] after");
        assert!(
            tokens.contains(&"#footnote"),
            "expected atomic #footnote token, got: {tokens:?}"
        );
        assert!(tokens.contains(&"["));
    }

    #[test]
    fn test_tokenize_nested_func_calls_recurse() {
        let tokens = tokenize_mixed("here #outer[a #inner[b] c] tail");
        assert_eq!(
            tokens,
            vec![
                "here", " ", "#outer", "[", "a", " ", "#inner", "[", "b", "]", " c", "]", " tail",
            ]
        );
    }

    #[test]
    fn test_tokenize_unclosed_func_bracket_stays_atomic() {
        // An unclosed bracket cannot be recursed into safely; keep the whole
        // remainder as one token.
        let tokens = tokenize_mixed("#outer[unclosed");
        assert_eq!(tokens, vec!["#outer[unclosed"]);
    }

    #[test]
    fn test_tokenize_space_before_bracket_stays_literal() {
        // `#outer [a]` — the space breaks the call attachment, so the bracket
        // is plain markup, not a recursed content argument.
        let tokens = tokenize_mixed("#outer [a]");
        assert_eq!(tokens, vec!["#outer", " ", "[", "a", "]"]);
    }

    #[test]
    fn test_tokenize_typst_ref_atomic() {
        let tokens = tokenize_mixed("see @my_ref_2024 for details");
        assert!(
            tokens.contains(&"@my_ref_2024"),
            "expected atomic @ref token, got: {tokens:?}"
        );
    }

    #[test]
    fn test_tokenize_typst_label_atomic() {
        let tokens = tokenize_mixed("<sample-widget_anchor>");
        assert_eq!(tokens, vec!["<sample-widget_anchor>"]);
    }

    #[test]
    fn test_tokenize_inline_equation_is_atomic() {
        // Words carry their leading whitespace; atomic tokens do not.
        let tokens = tokenize_mixed("is $t = 12.4 \"hour\"$ for");
        assert_eq!(tokens, vec!["is", " ", "$t = 12.4 \"hour\"$", " for"]);
    }

    #[test]
    fn test_tokenize_escaped_dollar_in_markup_is_not_an_equation() {
        let tokens = tokenize_mixed("\\$5 and $x$");
        assert_eq!(tokens, vec!["\\$", "5", " and", " ", "$x$"]);
    }

    #[test]
    fn test_tokenize_escaped_dollar_inside_equation() {
        let tokens = tokenize_mixed("$x \\$ y$");
        assert_eq!(tokens, vec!["$x \\$ y$"]);
    }

    #[test]
    fn test_tokenize_quoted_dollar_inside_equation() {
        let tokens = tokenize_mixed("Text $\"a $ b\"$ end");
        assert_eq!(tokens, vec!["Text", " ", "$\"a $ b\"$", " end"]);
    }

    #[test]
    fn test_tokenize_unclosed_dollar_is_single_token() {
        let tokens = tokenize_mixed("Use `$HOME` now");
        assert_eq!(tokens, vec!["Use", " ", "`", "$", "HOME", "`", " now"]);
    }

    #[test]
    fn test_find_closing_dollar() {
        assert_eq!(find_closing_dollar("$x$ y"), Some(3));
        assert_eq!(find_closing_dollar("$a \\$ b$"), Some(8));
        assert_eq!(find_closing_dollar("$\"a $ b\"$"), Some(9));
        assert_eq!(find_closing_dollar("$\"a \\\" $ b\"$"), Some(12));
        assert_eq!(find_closing_dollar("$x"), None);
        assert_eq!(find_closing_dollar("$\"a $ b"), None);
    }

    #[test]
    fn test_tokenize_cjk_char_level() {
        // CJK characters should be tokenized individually (no whitespace boundaries).
        let tokens = tokenize_mixed("吾輩は猫である");
        assert_eq!(
            tokens,
            vec!["吾", "輩", "は", "猫", "で", "あ", "る"],
            "CJK characters should be individual tokens"
        );
    }

    #[test]
    fn test_tokenize_cjk_mixed_with_ascii() {
        // Mixed CJK and ASCII: ASCII words stay grouped, CJK splits per character.
        let tokens = tokenize_mixed("HTTP通信の実装");
        assert_eq!(tokens, vec!["HTTP", "通", "信", "の", "実", "装"],);
    }

    #[test]
    fn test_tokenizer_unicode_words() {
        // Latin letters with diacritics are word characters, not boundaries.
        assert_eq!(tokenize_mixed("tillgängliggörs"), vec!["tillgängliggörs"]);
        // CJK stays char-level.
        assert_eq!(tokenize_mixed("吾輩は猫").len(), 4);
    }

    #[test]
    fn test_tokenizer_whitespace_attaches_to_words() {
        // Leading whitespace belongs to the word that follows it: no
        // standalone space tokens to anchor the diff between rewritten runs.
        assert_eq!(
            tokenize_mixed("de lagras ska tydliggöras."),
            vec!["de", " lagras", " ska", " tydliggöras", "."]
        );
    }

    #[test]
    fn test_partition_sentences_no_split_inside_string() {
        // A period inside a string literal (an URL, a mailto) is not a
        // sentence boundary — strings are atomic tokens.
        let s = "Kontakta styrelsen via #link(\"mailto:styrelsen@dsek.se\") vid frågor. Slut.";
        let sents = partition_sentences(s, &tokenize_mixed(s));
        assert_eq!(sents.len(), 2);
        assert_eq!(sents.concat(), s);
    }

    #[test]
    fn test_partition_sentences_never_splits_bracket_group() {
        // The sentence boundary inside a #footnote[...] interior must not
        // split the bracket group: the whole construct is one sentence.
        let s = "Memo for editors#footnote[\nEarlier notes. More text here.\n]. Closing text.";
        let sents = partition_sentences(s, &tokenize_mixed(s));
        assert!(sents.len() >= 2);
        // The bracket construct is never cut: every sentence's brackets balance.
        assert!(sents.iter().all(|s| crate::diff::bracket_balance(s) == 0) || sents.len() == 1);
        assert_eq!(sents.concat(), s);
    }

    #[test]
    fn test_partition_sentences_unbalanced_degrades() {
        // Unbalanced brackets: the split degrades (depth <= 0 guard) but
        // reconstruction stays verbatim.
        let s = "Text [unclosed sentence. More";
        let sents = partition_sentences(s, &tokenize_mixed(s));
        assert_eq!(sents.concat(), s);
    }

    #[test]
    fn test_partition_sentences_verbatim() {
        let s = "Första meningen här. Andra meningen; med semikolon. Tredje! Fjärde?";
        let sents = partition_sentences(s, &tokenize_mixed(s));
        assert_eq!(sents.concat(), s);
        assert!(sents.len() >= 3);
    }

    #[test]
    fn test_partition_sentences_abbreviations_do_not_split() {
        let s = "Görs t.ex. vid möten. Slut.";
        let sents = partition_sentences(s, &tokenize_mixed(s));
        assert_eq!(sents.len(), 2, "t.ex. must not split: {sents:?}");
        assert_eq!(sents.concat(), s);
    }

    #[test]
    fn test_inline_footnote_produces_modified() {
        // Paragraph where @ref changed to #footnote[...] should produce Modified, not Delete+Add.
        // The paragraph must be long enough for the similarity ratio to exceed 0.5.
        let old = vec![Block::Paragraph {
            source_text: "This is a fairly long paragraph that discusses various topics in some detail. The key finding was reported by Smith et al. in their landmark study @smith_2024. Further research is needed to confirm these results across different settings and conditions.".into(),
        }];
        let new = vec![Block::Paragraph {
            source_text: "This is a fairly long paragraph that discusses various topics in some detail. The key finding was reported by Smith et al. in their landmark study #footnote[https://example.com/papers/smith2024.pdf accessed: 2025/01/15]. Further research is needed to confirm these results across different settings and conditions.".into(),
        }];

        let results = diff(&old, &new);
        assert!(
            results
                .iter()
                .any(|r| matches!(r, DiffResult::Modified { .. })),
            "expected Modified for inline footnote change, got: {results:?}"
        );
    }

    #[test]
    fn test_cjk_word_diff_char_granularity() {
        // CJK text with a small change should produce character-level Modified, not whole-block Delete+Add.
        let old = vec![Block::Paragraph {
            source_text: "本手法では、入力データを前処理した後、特徴量を抽出する。抽出された特徴量に基づき分類を行う。".into(),
        }];
        let new = vec![Block::Paragraph {
            source_text: "本手法では、入力データを前処理した後、特徴ベクトルを抽出する。抽出された特徴ベクトルに基づき分類を行う。".into(),
        }];
        let results = diff(&old, &new);
        if let DiffResult::Modified { spans, .. } = &results[0] {
            assert!(
                spans.iter().any(|s| s.tag == SpanTag::Equal),
                "CJK diff should have Equal spans (character-level granularity), got: {spans:?}"
            );
            assert!(
                spans
                    .iter()
                    .any(|s| s.tag == SpanTag::Deleted && s.text.contains("量")),
                "should delete old CJK characters"
            );
            assert!(
                spans
                    .iter()
                    .any(|s| s.tag == SpanTag::Inserted && s.text.contains("ベクトル")),
                "should insert new CJK characters"
            );
        } else {
            panic!("expected Modified, got: {:?}", results[0]);
        }
    }

    #[test]
    fn test_coalesce_spans() {
        let spans = vec![
            DiffSpan {
                tag: SpanTag::Equal,
                text: "a".into(),
            },
            DiffSpan {
                tag: SpanTag::Equal,
                text: "b".into(),
            },
            DiffSpan {
                tag: SpanTag::Deleted,
                text: "c".into(),
            },
        ];
        let result = coalesce_spans(spans);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].text, "ab");
        assert_eq!(result[1].text, "c");
    }
}
