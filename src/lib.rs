pub mod diff;
pub mod parse;
pub mod render;

pub(crate) struct TypstLabel;

/// The decomposition of a func-call block into fixed code scaffold parts and
/// the text inside its content-block arguments. `scaffold.len()` is always
/// `contents.len() + 1`; scaffold[i] precedes contents[i].
pub(crate) struct FuncSegments {
    pub(crate) scaffold: Vec<String>,
    pub(crate) contents: Vec<String>,
}

/// Split a func-call block's source into scaffold and content-block segments.
///
/// A content-block argument is a `[...]` group appearing inside parentheses
/// (paren depth >= 1), or a trailing content block: a `[...]` group at paren
/// depth 0 immediately following an identifier or `)` (Typst's
/// `#func[content]` / `#func(args)[content]` form; whitespace before the `[`
/// breaks the attachment, so `#show x: it => [#log]` does not qualify).
/// Strings, line comments, and block comments are skipped so brackets inside
/// them do not start a segment. Nested brackets inside a content block stay
/// part of that segment. Returns `None` when the source has no content-block
/// argument (the block stays atomic).
pub(crate) fn decompose_func_call(content: &str) -> Option<FuncSegments> {
    let mut scaffold: Vec<String> = Vec::new();
    let mut contents: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut paren_depth: usize = 0;
    let mut prev: Option<char> = None;
    let mut i = 0;

    while i < content.len() {
        let c = content[i..].chars().next().unwrap();
        match c {
            '"' => {
                // String literal: consume with escapes so brackets inside stay put.
                current.push(c);
                i += 1;
                while i < content.len() {
                    let sc = content[i..].chars().next().unwrap();
                    current.push(sc);
                    i += sc.len_utf8();
                    if sc == '\\' {
                        if let Some(ec) = content[i..].chars().next() {
                            current.push(ec);
                            i += ec.len_utf8();
                        }
                    } else if sc == '"' {
                        break;
                    }
                }
                prev = Some('"');
            }
            '/' if content[i + 1..].starts_with("//") || content[i + 1..].starts_with("/*") => {
                let rest = &content[i + 1..];
                let end = if rest.starts_with("//") {
                    // Line comment runs to end of line (inclusive).
                    i + 1 + rest.find('\n').map_or(rest.len(), |p| p + 1)
                } else {
                    // Block comment runs to the closing `*/` (inclusive).
                    i + 1 + rest.find("*/").map_or(rest.len(), |p| p + 2)
                };
                current.push_str(&content[i..end]);
                i = end;
                prev = content[..i].chars().next_back();
            }
            '(' => {
                paren_depth += 1;
                current.push(c);
                i += 1;
                prev = Some(c);
            }
            ')' => {
                paren_depth = paren_depth.saturating_sub(1);
                current.push(c);
                i += 1;
                prev = Some(c);
            }
            '[' if paren_depth >= 1 || is_trailing_content_position(prev) => {
                match crate::diff::skip_balanced_checked(content, i, '[', ']') {
                    Some(end) => {
                        contents.push(content[i + 1..end - 1].to_string());
                        // The brackets are scaffold, not content.
                        current.push(c);
                        scaffold.push(std::mem::take(&mut current));
                        current.push(']');
                        i = end;
                        prev = Some(']');
                    }
                    None => {
                        // Unclosed bracket: not a usable content segment.
                        current.push(c);
                        i += 1;
                        prev = Some(c);
                    }
                }
            }
            _ => {
                current.push(c);
                i += c.len_utf8();
                prev = Some(c);
            }
        }
    }
    scaffold.push(current);

    if contents.is_empty() {
        None
    } else {
        Some(FuncSegments { scaffold, contents })
    }
}

/// True when the character immediately before a `[` can make it a trailing
/// content argument at paren depth 0: the end of a callee identifier or the
/// closing paren of an argument list.
fn is_trailing_content_position(prev: Option<char>) -> bool {
    matches!(prev, Some(pc) if pc == ')' || pc.is_alphanumeric() || pc == '_' || pc == '-')
}

/// The fixed dsek-resolution clause prefix of a list-item body: the standalone
/// word `att` plus the whitespace following it. Resolution clauses
/// (`- att blablabla`) are boilerplate in `@preview/dsek` documents, so the
/// prefix is kept outside the diff wrappers, like the `/` and `:` of term
/// lists. Returns `None` when the body does not start with the word `att`
/// (so `attitude ...` is not matched).
pub(crate) fn resolution_clause_prefix(body: &str) -> Option<&str> {
    let rest = body.strip_prefix("att")?;
    if rest.is_empty() {
        return Some(body);
    }
    let ws_len: usize = rest
        .chars()
        .take_while(|c| c.is_whitespace())
        .map(|c| c.len_utf8())
        .sum();
    if ws_len > 0 {
        Some(&body[..3 + ws_len])
    } else {
        None
    }
}

impl TypstLabel {
    pub(crate) fn end(text: &str) -> Option<usize> {
        if !text.starts_with('<') {
            return None;
        }

        let end = text[1..].find('>')?;
        let id = &text[1..(1 + end)];
        typst_syntax::is_valid_label_literal_id(id).then_some(end + 2)
    }

    pub(crate) fn is_only(text: &str) -> bool {
        let trimmed = text.trim();
        Self::end(trimmed).is_some_and(|end| end == trimmed.len())
    }
}

/// A block-level element extracted from a Typst document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Paragraph {
        source_text: String,
    },
    Heading {
        depth: usize,
        body_text: String,
    },
    ListItem {
        body_text: String,
    },
    EnumItem {
        number: Option<usize>,
        body_text: String,
    },
    TermItem {
        term: String,
        description: String,
    },
    /// Atomic: not diffed internally.
    RawBlock {
        content: String,
    },
    /// Atomic: not diffed internally.
    Equation {
        block: bool,
        content: String,
    },
    /// Diffed inside content-block arguments when they are present: a func
    /// call like `#foo(arg: [x])` or `#foo[x]` yields a
    /// `Modified { kind: BlockKind::Atomic }` whose spans carry the code
    /// scaffold as `Equal` text. Without content-block arguments it is atomic
    /// (deleted code is commented out, added code passes through bare).
    FuncCall {
        content: String,
    },
    Parbreak,
}

impl Block {
    /// Returns a signature string used for block-level alignment.
    pub fn signature(&self) -> String {
        match self {
            Block::Paragraph { source_text } => format!("P:{source_text}"),
            Block::Heading { depth, body_text } => format!("H{depth}:{body_text}"),
            Block::ListItem { body_text } => format!("LI:{body_text}"),
            Block::EnumItem { number, body_text } => {
                format!(
                    "EI{}:{body_text}",
                    number.map_or("?".into(), |n| n.to_string())
                )
            }
            Block::TermItem { term, description } => format!("TI:{term}:{description}"),
            Block::RawBlock { content } => format!("RAW:{content}"),
            Block::Equation { block, content } => format!("EQ{block}:{content}"),
            Block::FuncCall { content } => format!("FC:{content}"),
            Block::Parbreak => "PB".into(),
        }
    }

    /// Returns the `BlockKind` of this block.
    pub fn kind(&self) -> BlockKind {
        match self {
            Block::Paragraph { .. } => BlockKind::Paragraph,
            Block::Heading { depth, .. } => BlockKind::Heading { depth: *depth },
            Block::ListItem { .. } => BlockKind::ListItem,
            Block::EnumItem { number, .. } => BlockKind::EnumItem { number: *number },
            Block::TermItem { .. } => BlockKind::TermItem,
            Block::RawBlock { .. } | Block::Equation { .. } | Block::FuncCall { .. } => {
                BlockKind::Atomic
            }
            Block::Parbreak => BlockKind::Parbreak,
        }
    }

    /// Returns the text content used for word-level diffing.
    pub fn diff_text(&self) -> Option<String> {
        match self {
            Block::Paragraph { source_text } => Some(source_text.clone()),
            Block::Heading { body_text, .. } => Some(body_text.clone()),
            Block::ListItem { body_text } => Some(body_text.clone()),
            Block::EnumItem { body_text, .. } => Some(body_text.clone()),
            Block::TermItem { term, description } => Some(format!("{term}: {description}")),
            // A func call with content-block arguments diffs the argument
            // contents (joined for similarity scoring); the scaffold is
            // compared separately and must match for pairing.
            Block::FuncCall { content } => {
                decompose_func_call(content).map(|s| s.contents.join(" "))
            }
            _ => None,
        }
    }

    /// Returns true if this block should be treated as atomic (no word-level diff).
    pub fn is_atomic(&self) -> bool {
        matches!(
            self,
            Block::Paragraph { source_text } if TypstLabel::is_only(source_text)
        ) || matches!(
            self,
            Block::RawBlock { .. } | Block::Equation { .. } | Block::Parbreak
        )
        // A func call with content-block arguments is diffable inside those
        // arguments; without them it stays atomic.
        || matches!(
            self,
            Block::FuncCall { content } if decompose_func_call(content).is_none()
        )
    }
}

/// The kind of block, used to determine if two blocks can be merged into a Modified result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    Paragraph,
    Heading {
        depth: usize,
    },
    ListItem,
    EnumItem {
        number: Option<usize>,
    },
    TermItem,
    /// Atomic blocks are normally never Modified, with one exception: func
    /// calls with content-block arguments produce `Modified { kind: Atomic }`
    /// whose spans include the scaffold as `Equal` text.
    Atomic,
    Parbreak,
}

/// Result of diffing two documents at the block level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffResult {
    Unchanged(Block),
    Added(Block),
    Deleted(Block),
    Modified {
        kind: BlockKind,
        spans: Vec<DiffSpan>,
    },
}

/// A span within a modified block, representing equal, deleted, or inserted text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffSpan {
    pub tag: SpanTag,
    pub text: String,
}

/// Tag for a diff span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanTag {
    Equal,
    Deleted,
    Inserted,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decompose_single_content_arg() {
        let segs = decompose_func_call("#foo(arg: [hello])").unwrap();
        assert_eq!(segs.scaffold, vec!["#foo(arg: [", "])"]);
        assert_eq!(segs.contents, vec!["hello"]);
    }

    #[test]
    fn test_decompose_multiple_content_args() {
        let segs = decompose_func_call("#foo(a: [one], b: [two])").unwrap();
        assert_eq!(segs.scaffold, vec!["#foo(a: [", "], b: [", "])"]);
        assert_eq!(segs.contents, vec!["one", "two"]);
    }

    #[test]
    fn test_decompose_bracket_inside_string_skipped() {
        let segs = decompose_func_call("#foo(\"a[\", b: [x])").unwrap();
        assert_eq!(segs.scaffold, vec!["#foo(\"a[\", b: [", "])"]);
        assert_eq!(segs.contents, vec!["x"]);
    }

    #[test]
    fn test_decompose_nested_brackets_stay_one_segment() {
        let segs = decompose_func_call("#foo([outer [inner]])").unwrap();
        assert_eq!(segs.scaffold, vec!["#foo([", "])"]);
        assert_eq!(segs.contents, vec!["outer [inner]"]);
    }

    #[test]
    fn test_decompose_trailing_text_lands_in_final_scaffold() {
        let segs = decompose_func_call("#foo([x]) // done").unwrap();
        assert_eq!(segs.scaffold, vec!["#foo([", "]) // done"]);
        assert_eq!(segs.contents, vec!["x"]);
    }

    #[test]
    fn test_decompose_show_rule_without_parens_is_none() {
        assert!(decompose_func_call("#show x: it => [#log]").is_none());
    }

    #[test]
    fn test_decompose_no_content_args_is_none() {
        assert!(decompose_func_call("#foo(42)").is_none());
    }

    #[test]
    fn test_decompose_bracket_in_line_comment_skipped() {
        let segs = decompose_func_call("#foo(// [not content\nx: [y])").unwrap();
        assert_eq!(segs.scaffold, vec!["#foo(// [not content\nx: [", "])"]);
        assert_eq!(segs.contents, vec!["y"]);
    }

    #[test]
    fn test_decompose_trailing_content_after_callee() {
        let segs = decompose_func_call("#footnote[hello]").unwrap();
        assert_eq!(segs.scaffold, vec!["#footnote[", "]"]);
        assert_eq!(segs.contents, vec!["hello"]);
    }

    #[test]
    fn test_decompose_trailing_content_after_paren_args() {
        let segs = decompose_func_call("#text(size: 10pt)[red]").unwrap();
        assert_eq!(segs.scaffold, vec!["#text(size: 10pt)[", "]"]);
        assert_eq!(segs.contents, vec!["red"]);
    }

    #[test]
    fn test_decompose_paren_arg_and_trailing_content() {
        let segs = decompose_func_call("#foo(a: [x])[y]").unwrap();
        assert_eq!(segs.scaffold, vec!["#foo(a: [", "])[", "]"]);
        assert_eq!(segs.contents, vec!["x", "y"]);
    }

    #[test]
    fn test_decompose_space_before_bracket_is_not_trailing_content() {
        // `foo [x]` is not a call with a trailing content argument in Typst.
        assert!(decompose_func_call("#foo [hello]").is_none());
        assert!(decompose_func_call("#if x [#y]").is_none());
    }

    #[test]
    fn test_decompose_bracket_after_bracket_is_not_trailing_content() {
        // Only identifier/`)` immediately before `[` qualifies; the second
        // group stays in the scaffold.
        let segs = decompose_func_call("#foo[a][b]").unwrap();
        assert_eq!(segs.scaffold, vec!["#foo[", "][b]"]);
        assert_eq!(segs.contents, vec!["a"]);
    }

    #[test]
    fn test_decompose_bracket_after_string_is_not_trailing_content() {
        assert!(decompose_func_call("#foo \"s\"[x]").is_none());
    }

    #[test]
    fn test_decompose_unbalanced_bracket_is_not_a_segment() {
        // `[a [b]` never closes: the first bracket must not become a segment
        // just because the source happens to end with `]`. The inner balanced
        // `[b]` still is one.
        let segs = decompose_func_call("#foo([a [b]").unwrap();
        assert_eq!(segs.scaffold, vec!["#foo([a [", "]"]);
        assert_eq!(segs.contents, vec!["b"]);
    }

    #[test]
    fn test_decompose_balanced_group_at_end_of_source_is_a_segment() {
        // A group that closes exactly at the end of the source is properly
        // balanced, not confused with the unbalanced case.
        let segs = decompose_func_call("#foo([a])").unwrap();
        assert_eq!(segs.scaffold, vec!["#foo([", "])"]);
        assert_eq!(segs.contents, vec!["a"]);
    }
}

#[cfg(test)]
mod resolution_prefix_tests {
    use super::resolution_clause_prefix;

    #[test]
    fn test_prefix_with_space() {
        assert_eq!(resolution_clause_prefix("att raises the fee"), Some("att "));
    }

    #[test]
    fn test_prefix_bare_word() {
        assert_eq!(resolution_clause_prefix("att"), Some("att"));
    }

    #[test]
    fn test_prefix_preserves_extra_whitespace() {
        assert_eq!(resolution_clause_prefix("att   foo"), Some("att   "));
    }

    #[test]
    fn test_no_prefix_on_word_starting_with_att() {
        assert_eq!(resolution_clause_prefix("attitude is great"), None);
        assert_eq!(resolution_clause_prefix("attack the fee"), None);
    }

    #[test]
    fn test_no_prefix_on_other_words() {
        assert_eq!(resolution_clause_prefix("the fee is raised"), None);
        assert_eq!(resolution_clause_prefix(""), None);
    }
}
