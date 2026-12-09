use typdiff::diff::diff;
use typdiff::parse::parse;
use typdiff::render::render;

/// True when the rendered output is syntactically valid Typst.
fn parses(rendered: &str) -> bool {
    !typst_syntax::parse(rendered).erroneous()
}

fn run_diff(old: &str, new: &str) -> String {
    // Parbreak blocks are kept, mirroring main.rs: they carry the source's
    // inter-block spacing through the diff.
    let results = diff(&parse(old), &parse(new));
    render(&results)
}

#[test]
fn test_identical_documents() {
    let src = "= Title\n\nHello world.\n";
    let output = run_diff(src, src);
    assert!(output.contains("= Title"));
    assert!(output.contains("Hello world."));
    // The preamble defines diff-added/diff-deleted, but the body should not use them.
    assert!(!output.contains("#diff-added["));
    assert!(!output.contains("#diff-deleted["));
}

#[test]
fn test_heading_change() {
    let old = "= Introduction\n\nSome text.\n";
    let new = "= Background\n\nSome text.\n";
    let output = run_diff(old, new);
    assert!(output.contains("diff-deleted"));
    assert!(output.contains("diff-added"));
    assert!(output.contains("Some text."));
}

#[test]
fn test_paragraph_word_change() {
    let old = "= Title\n\nThis is the old text.\n";
    let new = "= Title\n\nThis is the new text.\n";
    let output = run_diff(old, new);
    // Title should be unchanged.
    assert!(output.contains("= Title"));
    // "old" should be deleted, "new" should be added (leading whitespace
    // attaches to the following word).
    assert!(output.contains("#diff-deleted[old]#diff-added[new]"));
}

#[test]
fn test_paragraph_starting_with_funccall_stays_one_paragraph() {
    // A func call at the START of a paragraph followed by same-line text is
    // inline content, not a block-level call: the paragraph must not split
    // (a self-diff used to insert a newline after #triv.name).
    let src = "== Rubrik\n\n#triv.name är en stödresurs. #triv.name finns till för alla.\n";
    let output = run_diff(src, src);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("#triv.name är en stödresurs."),
        "expected the call inline with its paragraph:\n{output}"
    );
    assert!(!output.contains("#triv.name\när en stödresurs"));
}

#[test]
fn test_self_diff_preserves_source_adjacency() {
    // Diffing a document against itself must not insert paragraph breaks
    // where the source had none: the heading and the paragraph below it are
    // adjacent lines, the parbreak before "Nästa" is real.
    let src = "== Våld och hot\nHotfulla eller våldsamma situationer.\n\nNästa stycke.\n";
    let output = run_diff(src, src);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("== Våld och hot\nHotfulla"),
        "source-adjacent blocks must stay tight:\n{output}"
    );
    assert!(
        output.contains("situationer.\n\nNästa stycke."),
        "a real parbreak must stay a blank line:\n{output}"
    );
}

#[test]
fn test_renamed_heading_inside_content_block_keeps_marker() {
    // A renamed heading inside a content block: the == marker is structure
    // and stays bare; only the title is diffed (comp-self2.typ).
    let old = "#appendix(\"X\")[\n  == Sexmästeriet\n  - Hovmästare\n]\n";
    let new = "#appendix(\"X\")[\n  == Något helt annat\n  - Hovmästare\n]\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("== #diff-deleted[Sexmästeriet]#diff-added[Något helt annat]"),
        "expected the heading marker bare with diffed title:\n{output}"
    );
    assert!(!output.contains("#diff-deleted[== "));
    // The untouched list item below stays bare.
    assert!(output.contains("- Hovmästare"));
}

#[test]
fn test_deleted_section_inside_content_block_keeps_structure() {
    // A deleted section (heading + list items) inside a content block:
    // coalesces into ONE wrapper containing the section's markup (user's
    // comp-self.typ), the next section's heading marker stays untouched.
    let old = "#appendix(\"X\")[\n  == Källarmästeriet\n  - Trädgårdsmästare\n  - Bilansvarig\n\n  == Aktivitetsutskottet\n  - Idrottsförman\n]\n";
    let new = "#appendix(\"X\")[\n  == Aktivitetsutskottet\n  - Idrottsförman\n]\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("#diff-deleted[== Källarmästeriet\n  - Trädgårdsmästare\n  - Bilansvarig]"),
        "expected the removed section as one wrapper:\n{output}"
    );
    assert!(
        output.contains("== Aktivitetsutskottet\n  - Idrottsförman"),
        "expected the next section untouched:\n{output}"
    );
    assert!(!output.contains("==]"), "no swallowed marker:\n{output}");
}

#[test]
fn test_dissimilar_sentence_runs_group_delete_insert() {
    // When consecutive sentence pairs in a replace run are all dissimilar
    // (below the threshold), they group: both old sentences struck in one
    // wrapper, both new underlined in one (d.typ's -/-/+/+ shape, not -/+/-/+).
    let old = "Vid dataintrång eller annat missbruk skall personen vars uppgifter utnyttjats underrättas om situationen direkt. Styrelsen är ansvarig för att berörda parter underrättas vid dataintrång eller missbruk.\n";
    let new = "Vid dataintrång eller annan personuppgiftsincident ska styrelsen underrättas omedelbart. Styrelsen ska anmäla incidenten till myndigheten inom 72 timmar om den kan innebära en risk för de berörda.\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("#diff-deleted[Vid dataintrång eller annat missbruk skall personen vars uppgifter utnyttjats underrättas om situationen direkt. Styrelsen är ansvarig för att berörda parter underrättas vid dataintrång eller missbruk.]"),
        "expected the old sentences grouped in one delete wrapper:\n{output}"
    );
    assert!(
        output.contains("#diff-added[Vid dataintrång eller annan personuppgiftsincident ska styrelsen underrättas omedelbart. Styrelsen ska anmäla incidenten till myndigheten inom 72 timmar om den kan innebära en risk för de berörda.]"),
        "expected the new sentences grouped in one insert wrapper:\n{output}"
    );
}

#[test]
fn test_rewritten_sentences_render_whole() {
    let old = "I samband med att personuppgifterna hämtas skall godkännande från personen i fråga också hämtas. Samtycke måste lämnas aktivt.\n";
    let new = "När samtycke är den rättsliga grunden ska samtycket hämtas i samband med att personuppgifterna samlas in. Samtycke måste lämnas aktivt.\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("#diff-deleted[I samband med att personuppgifterna hämtas skall godkännande från personen i fråga också hämtas.]#diff-added[När samtycke är den rättsliga grunden ska samtycket hämtas i samband med att personuppgifterna samlas in.]"),
        "expected whole-sentence wrappers:\n{output}"
    );
    assert!(output.contains("Samtycke måste lämnas aktivt."));
}

#[test]
fn test_similar_sentence_still_word_diffs() {
    let old = "Uppgifterna raderas efter evenemanget. Vid dataintrång skall personen underrättas om situationen direkt.\n";
    let new = "Uppgifterna raderas efter evenemanget. Vid dataintrång skall personen underrättas om situationen snarast.\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("#diff-deleted[direkt]#diff-added[snarast]"),
        "expected word-level diff inside the similar sentence:\n{output}"
    );
}

#[test]
fn test_added_paragraph() {
    let old = "= Title\n";
    let new = "= Title\n\nNew paragraph here.\n";
    let output = run_diff(old, new);
    assert!(output.contains("diff-added"));
}

#[test]
fn test_deleted_paragraph() {
    let old = "= Title\n\nOld paragraph here.\n";
    let new = "= Title\n";
    let output = run_diff(old, new);
    assert!(output.contains("diff-deleted"));
}

#[test]
fn test_list_items() {
    let old = "- Apple\n- Banana\n";
    let new = "- Apple\n- Cherry\n";
    let output = run_diff(old, new);
    assert!(output.contains("Apple"));
    // Banana should be marked as deleted or modified, Cherry as added.
    assert!(output.contains("diff-deleted") || output.contains("diff-added"));
}

#[test]
fn test_empty_to_content() {
    let old = "";
    let new = "= New Document\n\nContent here.\n";
    let output = run_diff(old, new);
    assert!(output.contains("diff-added"));
}

#[test]
fn test_content_to_empty() {
    let old = "= Old Document\n\nContent here.\n";
    let new = "";
    let output = run_diff(old, new);
    assert!(output.contains("diff-deleted"));
}

#[test]
fn test_output_contains_preamble() {
    let output = run_diff("Hello\n", "World\n");
    assert!(output.contains("#let diff-added(body)"));
    assert!(output.contains("#let diff-deleted(body)"));
    assert!(output.contains("underline"));
    assert!(output.contains("strike"));
}

#[test]
fn test_multiline_paragraph_change() {
    let old = "First line and second part.\n";
    let new = "First line and third part.\n";
    let output = run_diff(old, new);
    assert!(output.contains("#diff-deleted[second]#diff-added[third]"));
}

#[test]
fn test_inline_footnote_ref_to_funccall() {
    // When @ref changes to #footnote[...] in a long paragraph, it should produce
    // Modified with word-level diff. The paragraph must be long enough for
    // the similarity ratio to exceed 0.5.
    let old = "This is a fairly long paragraph that discusses various topics in some detail. The key finding was reported by Smith et al. in their landmark study @smith_2024. Further research is needed to confirm these results across different settings and conditions.\n\nAnother paragraph.\n";
    let new = "This is a fairly long paragraph that discusses various topics in some detail. The key finding was reported by Smith et al. in their landmark study #footnote[https://example.com/papers/smith2024.pdf accessed: 2025/01/15]. Further research is needed to confirm these results across different settings and conditions.\n\nAnother paragraph.\n";
    let output = run_diff(old, new);
    // The surrounding text should be inline with diff spans (Modified), not
    // whole-block Delete+Add; the rewritten sentence pair renders whole.
    assert!(
        output.contains("et al. #diff-deleted["),
        "surrounding text should be inline with diff spans: {output}"
    );
    assert!(output.contains("Further research is needed to confirm these results"));
}

#[test]
fn test_inline_equation_is_deleted_whole() {
    // Issue #25: the spaces inside the equation used to align with spaces in
    // the new sentence, leaving `$t` and `"hour"$` in separate deletion blocks.
    let old = "The half-life is $t = 12.4 \"hour\"$ for this isotope, which is short.\n";
    let new = "The half-life for this isotope is quite short, as we discuss below.\n";
    let output = run_diff(old, new);
    assert!(
        output.contains(
            "#diff-deleted[The half-life is $t = 12.4 \"hour\"$ for this isotope, which is short.]"
        ),
        "equation should be deleted as one unit: {output}"
    );
    assert!(parses(&output), "output must compile: {output}");
}

#[test]
fn test_markup_reference_paragraph() {
    let old = std::fs::read_to_string("tests/fixtures/markup-ref-start-old.typ").unwrap();
    let new = std::fs::read_to_string("tests/fixtures/markup-ref-start-new.typ").unwrap();
    let output = run_diff(&old, &new);

    // the diff should remain a single paragraph with no blank line inserted.
    assert!(
        !output.contains("#[@foo]\n\n"),
        "unexpected blank line: {output}"
    );
    assert!(output.contains("#[@foo]のような"));
}

#[test]
fn test_renamed_label_is_not_diffed_inside_label_syntax() {
    let old = "= Sample\n\n<sample-widget-anchor>\n\nBody.\n";
    let new = "= Sample\n\n<sample-widget_anchor>\n\nBody.\n";
    let output = run_diff(old, new);

    assert!(output.contains("<sample-widget_anchor>"));
    assert!(!output.contains("<#diff-added"));
    assert!(!output.contains("#diff-added[_]"));
    assert!(!output.contains("#diff-deleted[-]"));
}

#[test]
fn test_unchanged_label_stays_outside_added_paragraph() {
    let old = r#"#set heading(numbering: "1.")

See #ref(<sample-anchor>, supplement: [Section]).

= Sample

<sample-anchor>
Alpha beta gamma delta epsilon zeta eta theta.
"#;
    let new = r#"#set heading(numbering: "1.")

See #ref(<sample-anchor>, supplement: [Section]).

= Sample

<sample-anchor>
Inserted paragraph before old text.

Alpha beta gamma delta changed epsilon zeta eta theta.
"#;
    let output = run_diff(old, new);

    assert!(output.contains("<sample-anchor>"));
    assert!(output.contains("#diff-added[Inserted paragraph before old text.]"));
    assert!(output.contains("Alpha beta gamma delta #diff-added[changed] epsilon"));
    assert!(!output.contains("#diff-added[<sample-anchor>"));
    assert!(!output.contains("#diff-deleted[\\<sample-anchor>"));
}

#[test]
fn test_replaced_footnote_ref_label_is_not_escaped_on_deleted_side() {
    let old = r#"The bridge inspection memo kept its summary sentence for editors#footnote[
Earlier notes pointed reviewers to #ref(<sec-bridge-ledger>, supplement: [])
while the field log was being reconciled.
]. The closing sentence stays fixed so the paragraph can align.
"#;
    let new = r#"The bridge inspection memo kept its summary sentence for editors#footnote[
Current notes point reviewers to #ref(<sec-bridge-ledger>, supplement: [])
after the field log was reconciled.
]. The closing sentence stays fixed so the paragraph can align.
"#;
    let output = run_diff(old, new);

    // Recursive tokenization diffs the footnote interior at word level while
    // the equal #ref(...) call stays bare — its label must not be escaped on
    // the deleted side.
    assert!(output.contains("editors#footnote["));
    assert!(output.contains("#diff-deleted[Earlier]#diff-added[Current]"));
    assert!(output.contains("#ref(<sec-bridge-ledger>, supplement: [])"));
    assert!(!output.contains("#ref(\\<sec-bridge-ledger>"));
}

#[test]
fn test_nested_func_call_content_diffs_recursively() {
    let old = "#outer[here is some content #inner[and here is some more content]]\n";
    let new = "#outer[here is some content #inner[and here is some less content]]\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    // The innermost changed words get wrapped; the inner and outer calls stay
    // intact as scaffold.
    assert!(
        output.contains("#inner[and here is some #diff-deleted[more]#diff-added[less] content]"),
        "expected word-level diff inside the nested call:\n{output}"
    );
    assert!(!output.contains("#diff-deleted[#inner[") && !output.contains("#diff-added[#inner["));
}

#[test]
fn test_func_call_inside_trailing_content_diffs_recursively() {
    // The final table in dsek-lth/styrdokument's policy-for-ekonomi: a
    // trailing content block containing a #table(...) call whose own
    // arguments are content blocks. A cell edit must diff inside the cell,
    // not emit the whole #table(...) call as delete + add.
    let old = concat!(
        "#appendix(\"Resultatenheter och kostnadsställen\")[\n",
        "  #table(\n",
        "    columns: 3,\n",
        "    [Aktivitetsutskottet], [AKTU], [Aktivitetsansvarig],\n",
        "    [Cafémästeriet], [CAFE], [Cafémästaren],\n",
        "  )\n",
        "]\n",
    );
    let new = old.replace("[Cafémästeriet], [CAFE],", "[Cafémästeriet], [KAFE],");
    let output = run_diff(old, &new);

    assert!(parses(&output), "output did not parse:\n{output}");
    // Only the changed cell is diffed; the table call itself stays Equal.
    assert!(
        output.contains("[#diff-deleted[CAFE]#diff-added[KAFE]]"),
        "expected word-level diff inside the nested table cell:\n{output}"
    );
    assert!(
        !output.contains("#diff-deleted[#table(") && !output.contains("#diff-added[#table("),
        "the whole table call must not be wrapped:\n{output}"
    );
}

#[test]
fn test_indented_line_comment_does_not_split_paragraph() {
    let old = "First sentence.\n  // indented comment\nSecond sentence.\n";
    let new = "First sentence.\n  // indented comment\nSecond sentence changed.\n";
    let output = run_diff(old, new);

    assert!(output.contains("First sentence.\nSecond sentence"));
    // A whitespace-only line would be treated as a paragraph break by Typst.
    assert!(!output.contains("\n  \n"));
}

// The `:` separating term from description is term-list syntax and must stay
// outside the #diff-added[...] / #diff-deleted[...] wrappers; otherwise the
// term-list parser sees no colon and reports "expected colon".

#[test]
fn test_term_item_added_parses() {
    let old = "";
    let new = "/ term: desc\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(output.contains("/ #diff-added[term]: #diff-added[desc]"));
}

#[test]
fn test_nested_att_items_added_diff_individually() {
    // A term item whose description contains nested list items (typst_syntax
    // nests them inside the description markup): each added item must be
    // wrapped on its own, with the `- att` resolution clause outside the
    // wrapper — not both items inside one big wrapper.
    let old = concat!(
        "/ Åligganden:\n",
        "  Det åligger TappaD\n",
        "  - att ansvara för underhåll och kunskapsbevaring av sektionens tappsystem.\n",
    );
    let new = concat!(
        "/ Åligganden:\n",
        "  Det åligger TappaD\n",
        "  - att ansvara för underhåll och kunskapsbevaring av sektionens tappsystem.\n",
        "  - att hjälpa Pubmästaren i dennes arbete, samt\n",
        "  - att överta pubmästarens funktion i dennes frånvaro\n",
    );
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("  - att #diff-added[hjälpa Pubmästaren i dennes arbete, samt]")
            && output
                .contains("  - att #diff-added[överta pubmästarens funktion i dennes frånvaro]"),
        "expected individually wrapped att items:\n{output}"
    );
    assert!(
        !output.contains("#diff-added[\n"),
        "nested items must not be lumped into one wrapper:\n{output}"
    );
    // The unchanged nested item stays bare.
    assert!(output.contains("  - att ansvara för underhåll"));
}

#[test]
fn test_term_item_with_nested_items_added_wraps_bodies() {
    // A fully added term item whose description nests list items: each item's
    // marker and `att` clause stay bare; only the bodies are wrapped.
    let old = "";
    let new = "/ Åligganden:\n  Det åligger TappaD\n  - att ansvara för tappsystemet.\n  - att städa puben.\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(output.contains("/ #diff-added[Åligganden]:"));
    assert!(output.contains("- att #diff-added[ansvara för tappsystemet.]"));
    assert!(output.contains("- att #diff-added[städa puben.]"));
}

#[test]
fn test_nested_att_item_edited_diffs_body() {
    // Editing one nested item word-diffs the item body; the marker and the
    // `att` clause stay outside the wrapper.
    let old = "/ Åligganden:\n  Det åligger TappaD\n  - att ansvara för tappsystemet.\n  - att städa puben.\n";
    let new = "/ Åligganden:\n  Det åligger TappaD\n  - att ansvara för tappsystemet och kassaskåpet.\n  - att städa puben.\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("- att ansvara för tappsystemet #diff-added[och kassaskåpet]."),
        "expected word-level diff inside the edited nested item:\n{output}"
    );
    // The unchanged sibling stays bare.
    assert!(output.contains("- att städa puben."));
    assert!(!output.contains("#diff-deleted[- att") && !output.contains("#diff-added[- att"));
}

#[test]
fn test_nested_att_item_removed_wraps_body() {
    // A removed nested item renders as a struck item, with the marker and the
    // `att` clause bare.
    let old = "/ Åligganden:\n  Det åligger TappaD\n  - att ansvara för tappsystemet.\n  - att städa puben.\n";
    let new = "/ Åligganden:\n  Det åligger TappaD\n  - att ansvara för tappsystemet.\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("- att #diff-deleted[städa puben.]"),
        "expected the removed nested item to render struck:\n{output}"
    );
    assert!(output.contains("- att ansvara för tappsystemet."));
}

#[test]
fn test_term_item_deleted_parses() {
    let old = "/ term: desc\n";
    let new = "";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(output.contains("/ #diff-deleted[term]: #diff-deleted[desc]"));
}

#[test]
fn test_term_item_replaced_keeps_colon_outside_diff_wrapper() {
    // Fully different term and description: the similarity ratio drops below 0.5,
    // so the item becomes Delete + Add. Before the fix this rendered
    // "/ #diff-deleted[alpha: foo bar]" — the colon inside the wrapper, which the
    // term-list parser rejects ("expected colon"). It must stay bare.
    let old = "/ alpha: foo bar\n";
    let new = "/ beta: baz qux\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output
            .lines()
            .any(|l| l == "/ #diff-deleted[alpha]: #diff-deleted[foo bar]")
            && output
                .lines()
                .any(|l| l == "/ #diff-added[beta]: #diff-added[baz qux]"),
        "expected exact diffed term lines in output:\n{output}"
    );
}

#[test]
fn test_added_term_item_nested_items_newline_outside_wrapper() {
    // A whole added term item with nested list items: the description's
    // trailing newline must render OUTSIDE the wrapper — inside, the closing
    // ] lands next to the "- att" line and Typst no longer parses the
    // following lines as a list.
    let old = "";
    let new = "/ Åligganden:\n  Det åligger Coach\n  - att hålla i fotbollslagets träningar och verksamhet.\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("#diff-added[Det åligger Coach]\n  - att #diff-added["),
        "expected the newline outside the description wrapper:\n{output}"
    );
    assert!(!output.contains("#diff-added[Det åligger Coach\n"));
}

#[test]
fn test_deleted_term_item_empty_description_no_empty_wrapper() {
    // Without indentation the term description is empty (the text after it
    // is a separate paragraph): no empty #diff-deleted[] wrapper.
    let old = "/ Åligganden:\nDet åligger Coach\n- att hålla i fotbollslagets träningar och verksamhet.\n";
    let new = "";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(output.contains("/ #diff-deleted[Åligganden]:"));
    assert!(!output.contains("#diff-deleted[]"));
}

#[test]
fn test_added_content_literal_brackets_wrap_with_text() {
    // Bare [square brackets] in markup content are literal text (they only
    // mean content in code mode): a [PLACEHOLDER] wraps together with its
    // sentence instead of getting its own wrapper.
    let old = "";
    let new = "#appendix(\"X\")[\n  Text med [SYFTE] och [DATUM] plats.\n]\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("#diff-added[Text med [SYFTE] och [DATUM] plats.]"),
        "expected the placeholders inside the sentence wrapper:\n{output}"
    );
    assert!(!output.contains("[#diff-added[SYFTE]]"));
}

#[test]
fn test_added_content_func_call_wraps_bracket_interiors() {
    let old = "";
    let new =
        "#appendix(\"Standardtext\")[\n  Introtext.\n\n  #quote[\n    Samtyckestext.\n  ]\n]\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(output.contains("#appendix(\"Standardtext\")["));
    assert!(output.contains("#diff-added[Introtext.]"));
    assert!(output.contains("#quote[\n    #diff-added[Samtyckestext.]\n  ]"));
}

#[test]
fn test_consecutive_list_items_render_tight() {
    let old = "";
    let new = "- Namn\n- E-postadress\n- År då studierna påbörjades\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains(
            "- #diff-added[Namn]\n- #diff-added[E-postadress]\n- #diff-added[År då studierna påbörjades]"
        ),
        "expected tight list rendering:\n{output}"
    );
}

#[test]
fn test_replaced_heading_diffs_in_place() {
    let old = "= Policy för insamling av persondata för andra hemsidor\n\nBrödtext.\n";
    let new = "= Externa webbplatser\n\nBrödtext.\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("= #diff-deleted[Policy för insamling av persondata för andra hemsidor]#diff-added[Externa webbplatser]"),
        "expected the heading replaced in place:\n{output}"
    );
    assert!(!output.contains("\n= #diff-added["));
}

#[test]
fn test_func_call_content_arg_diffs() {
    let old = "#foo(arg: [hello])\n";
    let new = "#foo(arg: [goodbye])\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(output.contains("#foo(arg: [#diff-deleted[hello]#diff-added[goodbye]])"));
}

#[test]
fn test_func_call_multiple_content_args() {
    let old = "#foo(a: [one], b: [two])\n";
    let new = "#foo(a: [ONE], b: [two])\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(output.contains("#diff-deleted[one]#diff-added[ONE]"));
    // The unchanged second argument stays bare (Equal), inside its scaffold.
    assert!(output.contains("b: [two])"));
}

#[test]
fn test_func_call_scaffold_rename_does_not_pair() {
    let old = "#foo(a: [x])\n";
    let new = "#bar(a: [x])\n";
    let output = run_diff(old, new);

    // A renamed scaffold must not pair: the diff spans render only one
    // scaffold, so pairing would silently drop the rename. The two calls
    // render as separate deleted/added blocks on their own lines.
    assert!(
        !output
            .lines()
            .any(|l| l.contains("#foo") && l.contains("#bar")),
        "scaffold paired into a modified block:\n{output}"
    );
    // Deleted content-arg code keeps its shape with interiors struck (not
    // commented); added content-arg code passes through with interiors added.
    assert!(output.contains("#foo(a: [#diff-deleted[x]])"));
    assert!(output.contains("#bar(a: [#diff-added[x]])"));
}

#[test]
fn test_func_call_without_content_args_stays_atomic() {
    let old = "#set text(size: 1em)\n";
    let new = "#set text(size: 2em)\n";
    let output = run_diff(old, new);

    // Whole-block delete + add, not a modified block: deleted code is
    // commented out, added code passes through bare.
    assert!(!output.contains("#set text(size: #diff"));
    assert!(output.contains("// #set text(size: 1em)"));
    assert!(output.contains("#set text(size: 2em)"));
}

#[test]
fn test_trailing_content_func_call_diffs() {
    let old = "#footnote[hello]\n";
    let new = "#footnote[goodbye]\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(output.contains("#footnote[#diff-deleted[hello]#diff-added[goodbye]]"));
}

#[test]
fn test_trailing_content_after_args_diffs() {
    let old = "#text(size: 10pt)[red]\n";
    let new = "#text(size: 10pt)[blue]\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(output.contains("#text(size: 10pt)[#diff-deleted[red]#diff-added[blue]]"));
}

#[test]
fn test_show_rule_body_stays_atomic() {
    // A `[...]` after `=>` is not a trailing content argument: the whole
    // block still falls back to delete + add.
    let old = "#show heading: it => [#log]\n";
    let new = "#show heading: it => [#log2]\n";
    let output = run_diff(old, new);

    assert!(!output.contains("#show heading: it => [#diff"));
    assert!(output.contains("// #show heading: it => [#log]"));
    assert!(output.contains("#show heading: it => [#log2]"));
}

// dsek resolutions: the `att` in `- att ...` clauses is fixed boilerplate and
// must stay outside the diff wrappers, like the `/` and `:` of term lists.

#[test]
fn test_resolution_clause_modified_keeps_att_bare() {
    let old = "- att raises the fee\n";
    let new = "- att lowers the fee\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("- att #diff-deleted[raises]#diff-added[lowers] the fee"),
        "expected att kept bare outside the diff:\n{output}"
    );
}

#[test]
fn test_resolution_clause_added_keeps_att_bare() {
    let old = "";
    let new = "- att blablabla\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("- att #diff-added[blablabla]"),
        "output:\n{output}"
    );
}

#[test]
fn test_resolution_clause_deleted_keeps_att_bare() {
    let old = "- att blablabla\n";
    let new = "";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("- att #diff-deleted[blablabla]"),
        "output:\n{output}"
    );
}

#[test]
fn test_resolution_clause_dropped_on_one_side_is_diffed() {
    // If the clause stops being an `att`-clause while barely changing, the
    // pair still forms and the disappearing `att` must show up as a diff.
    let old = "- att keep this item\n";
    let new = "- keep this item\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("#diff-deleted[att"),
        "expected att to be diffed when it disappears:\n{output}"
    );
}

// dsek policy/guideline history entries: real documents apply the
// constructor as `#show: policy.with(...)`, and history entries mix strings
// (`meeting`, `who`) with content brackets (`change`). A grouped argument
// like `history: ((...), (...))` diffs at the entry level: added/removed
// entries keep their code shape with only bracket interiors wrapped (the
// entry still renders, struck/underlined), and edited entries word-diff
// inside their brackets.

#[test]
fn test_history_entry_added_wraps_bracket_interiors() {
    let old = r#"#show: policy.with(
  subject: "ekonomi",
  history: (
    (meeting: "VTM-extra 2022", change: [Tog bort kapitlet], who: "Styrelsen"),
  ),
)
"#;
    let new = r#"#show: policy.with(
  subject: "ekonomi",
  history: (
    (meeting: "VTM-extra 2022", change: [Tog bort kapitlet], who: "Styrelsen"),
    (meeting: "VTM 2023", change: [made some changes], who: [you]),
  ),
)
"#;
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains(
            "(meeting: \"VTM-extra 2022\", change: [Tog bort kapitlet], who: \"Styrelsen\"),"
        ),
        "old entry should stay verbatim:\n{output}"
    );
    assert!(
        output.contains("(meeting: \"VTM 2023\", change: [#diff-added[made some changes]], who: [#diff-added[you]])"),
        "new entry should wrap only the content-bracket interiors:\n{output}"
    );
    assert!(!output.contains("// #show: policy.with("));
}

#[test]
fn test_history_entry_removed_keeps_code_shape_struck() {
    let old = r#"#show: policy.with(
  subject: "ekonomi",
  history: (
    (meeting: "VTM-extra 2022", change: [Tog bort kapitlet], who: "Styrelsen"),
    (meeting: "VTM 2023", change: [made some changes], who: [you]),
  ),
)
"#;
    let new = r#"#show: policy.with(
  subject: "ekonomi",
  history: (
    (meeting: "VTM-extra 2022", change: [Tog bort kapitlet], who: "Styrelsen"),
  ),
)
"#;
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("change: [#diff-deleted[made some changes]], who: [#diff-deleted[you]]"),
        "removed entry should wrap bracket interiors with diff-deleted:\n{output}"
    );
    assert!(!output.contains("// (meeting: \"VTM 2023\""));
}

#[test]
fn test_history_entry_edited_word_diffs_inside_brackets() {
    let old = r#"#show: policy.with(
  subject: "ekonomi",
  history: (
    (meeting: "VTM-extra 2022", change: [Tog bort kapitlet], who: "Styrelsen"),
  ),
)
"#;
    let new = r#"#show: policy.with(
  subject: "ekonomi",
  history: (
    (meeting: "VTM-extra 2022", change: [Tog bort kapitlet om typdiff], who: "Styrelsen"),
  ),
)
"#;
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("change: [Tog bort kapitlet #diff-added[om typdiff]]"),
        "expected word-level diff inside the edited entry:\n{output}"
    );
}

#[test]
fn test_history_entry_string_field_edit_comments_old_side() {
    // A string value cannot carry a highlight inside code mode; duplicating
    // it would produce duplicate dict keys. The old line is commented out
    // and the new one passes through.
    let old = r#"#show: policy.with(
  history: (
    (meeting: "VTM-extra 2022", change: [Tog bort kapitlet], who: "Styrelsen"),
  ),
)
"#;
    let new = r#"#show: policy.with(
  history: (
    (meeting: "VTM 2023", change: [Tog bort kapitlet], who: "Styrelsen"),
  ),
)
"#;
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("// meeting: \"VTM-extra 2022\""),
        "old string field should be commented out:\n{output}"
    );
    assert!(
        output.contains("meeting: \"VTM 2023\""),
        "new string field should pass through bare:\n{output}"
    );
}

#[test]
fn test_history_entry_edited_and_added_in_same_call() {
    let old = r#"#show: policy.with(
  subject: "ekonomi",
  history: (
    (meeting: "VTM-extra 2022", change: [Tog bort kapitlet], who: "Styrelsen"),
  ),
)
"#;
    let new = r#"#show: policy.with(
  subject: "ekonomi",
  history: (
    (meeting: "VTM-extra 2022", change: [Tog bort kapitlet om typdiff], who: "Styrelsen"),
    (meeting: "VTM 2023", change: [made some changes], who: [you]),
  ),
)
"#;
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("change: [Tog bort kapitlet #diff-added[om typdiff]]"),
        "edited entry should word-diff:\n{output}"
    );
    assert!(
        output.contains("(meeting: \"VTM 2023\", change: [#diff-added[made some changes]]"),
        "added entry should wrap bracket interiors:\n{output}"
    );
    assert!(!output.contains("// #show: policy.with("));
}

#[test]
fn test_history_added_plain_argument_gets_wrapped() {
    // The generic case: a simple argument added to a call's paren group.
    let old = "#foo(a: [x])\n";
    let new = "#foo(a: [x], b: [y])\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("#foo(a: [x], b: [#diff-added[y]])"),
        "added argument should keep code shape with wrapped bracket:\n{output}"
    );
}

#[test]
fn test_dsek_highlight_constructs_deleted_whole() {
    // dsek documents use their own #remove[..]/#add[..] highlight functions.
    // A diff span must never end with an unbalanced code-context bracket —
    // it would swallow the wrapper's closing bracket — so the construct is
    // deleted whole.
    let old = "Bilen är #remove[dyr].\n";
    let new = "Bilen är dyr.\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("#diff-deleted[#remove[dyr]]"),
        "expected the construct deleted whole:\n{output}"
    );
}

#[test]
fn test_dsek_highlight_constructs_added_whole() {
    let old = "Bilen är dyr.\n";
    let new = "Bilen är #add[dyr]bil.\n";
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    // The construct stays whole inside the wrapper; the trailing inserted
    // word after it is also part of the added span.
    assert!(
        output.contains("#diff-added[#add[dyr]bil]"),
        "expected the construct added whole:\n{output}"
    );
}

#[test]
fn test_history_trailing_comma_preserved_for_one_entry_group() {
    // A trailing comma is load-bearing in Typst: `history: ((entry),)` is a
    // one-element array, while `history: ((entry))` is a grouped dict (whose
    // values then feed `for entry in history`). The diff output must keep it.
    // Real-world trigger: a string field edited inside the single entry, so
    // the entry itself is a paired Replace item.
    let old = r#"#show: policy.with(
  subject: "ekonomi",
  history: (
    (
      meeting: "HTM1 2026",
      change: [Ursprungligt utkast],
      who: "Ludwig och Tristan",
    ),
  ),
)
"#;
    let new = r#"#show: policy.with(
  subject: "ekonomi",
  history: (
    (
      meeting: [HTM1 2026],
      change: [Ursprungligt utkast färdigställt],
      who: [Ludwig och Tristan],
    ),
  ),
)
"#;
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        output.contains("],\n    ),\n  ),\n)"),
        "trailing commas of both one-item groups must survive:\n{output}"
    );
}

#[test]
fn test_history_no_trailing_comma_not_introduced() {
    // The inverse: when the source has no trailing comma, the diff must not
    // add one — `(entry)` staying a grouped expression is the source's
    // semantics, and inventing `(entry,)` would change it.
    let old = r#"#show: policy.with(
  history: (
    (meeting: "A", change: [Old], who: "X")
  )
)
"#;
    let new = r#"#show: policy.with(
  history: (
    (meeting: "A", change: [New], who: "X")
  )
)
"#;
    let output = run_diff(old, new);

    assert!(parses(&output), "output did not parse:\n{output}");
    assert!(
        !output.contains("]\n  ),\n)"),
        "no trailing comma should be invented:\n{output}"
    );
}
