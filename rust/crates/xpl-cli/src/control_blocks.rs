//! Port of `packages/cli/src/control-blocks.ts`.
//!
//! The loops and branches inside a function, from its syntax tree: what `xpl draft path` needs to put `loop`, `alt`
//! and `opt` frames around the calls it draws. One walk over tree-sitter node types that the grammars share (TS/JS,
//! Python, Go, Java, Rust); a grammar with other names simply yields no blocks.

use serde::Serialize;
use xpl_core::util::{is_js_whitespace, js_trim, utf16_len, utf16_slice};
use xpl_core::{Error, FileLanguage};
use xpl_indexer::parse::{with_parsed_file, ParserPool};
use xpl_indexer::syntax::Node;

/// Lines are 1-based and inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineRange {
    pub start: i64,
    pub end: i64,
}

/// `ControlBlock.kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BlockKind {
    Loop,
    Branch,
}

/// A loop, or a branch (`if` with its `else if` and `else` arms, a `switch`/`match` with its cases).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ControlBlock {
    pub kind: BlockKind,
    pub start: i64,
    pub end: i64,
    /// The code that decides: the loop or `if` header, or the switch value (one line, cut when long).
    pub condition: String,
    /// A branch's arms, in source order; an `if` without `else` has one.
    pub arms: Vec<Arm>,
}

/// One arm of a branch: its lines, and the code that picks it (`if (x)`, `elif y:`, `else`, `case "a":`). The arm
/// starts at its body (`start_col`, 1-based, on line `start`), so a call that computes the condition on the same line
/// (Go's `if err := q.Ack(job); err != nil {`) runs before the arm, not inside it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Arm {
    pub start: i64,
    pub end: i64,
    pub start_col: i64,
    pub condition: String,
    /// The code after an `if` that exits early: the `else` the code does not write (`if (ok) { …; continue }`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub implicit: bool,
    /// With `implicit`: the keyword the `if` leaves with (`continue`, `return`, `break`, `raise`, `throw`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub leaves_with: Option<String>,
}

/// `LOOP.test(type)`.
fn is_loop(kind: &str) -> bool {
    matches!(
        kind,
        "for_statement"
            | "while_statement"
            | "do_statement"
            | "for_in_statement"
            | "enhanced_for_statement"
            | "for_range_statement"
            | "loop_expression"
            | "while_expression"
            | "for_expression"
    )
}

/// `IF.test(type)`.
fn is_if(kind: &str) -> bool {
    matches!(kind, "if_statement" | "if_expression")
}

/// `SWITCH.test(type)`.
fn is_switch(kind: &str) -> bool {
    matches!(
        kind,
        "switch_statement"
            | "expression_switch_statement"
            | "type_switch_statement"
            | "select_statement"
            | "switch_expression"
            | "match_statement"
            | "match_expression"
    )
}

/// `CASE.test(type)`.
fn is_case(kind: &str) -> bool {
    matches!(
        kind,
        "switch_case"
            | "switch_default"
            | "expression_case"
            | "type_case"
            | "default_case"
            | "communication_case"
            | "case_clause"
            | "match_arm"
            | "switch_rule"
            | "switch_block_statement_group"
    )
}

fn range(node: Node<'_>) -> LineRange {
    LineRange {
        start: node.start_position().row as i64 + 1,
        end: node.end_position().row as i64 + 1,
    }
}

/// The lines of an arm's body, from the column where the body starts.
fn body(node: Node<'_>, condition: String) -> Arm {
    let at = range(node);
    Arm {
        start: at.start,
        end: at.end,
        start_col: node.start_position().column as i64 + 1,
        condition,
        implicit: false,
        leaves_with: None,
    }
}

/// `text.replace(/\s+/g, " ")`.
fn fold_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for ch in text.chars() {
        if is_js_whitespace(ch) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out
}

/// The first line of a node, whitespace folded, at most 60 characters.
fn header(node: Node<'_>) -> String {
    let first = node.text().split('\n').next().unwrap_or("");
    let folded = fold_whitespace(first);
    // `.replace(/\s*\{$/, "")`: after the fold, the white space before a final `{` is one space at most
    let cut = match folded.strip_suffix('{') {
        Some(rest) => rest.strip_suffix(' ').unwrap_or(rest),
        None => &folded,
    };
    let text = js_trim(cut);
    if utf16_len(text) > 60 {
        format!("{}…", utf16_slice(text, 0, 59))
    } else {
        text.to_string()
    }
}

/// The arms of an `if`: its consequence, then each `elif`, `else if` and `else`, flattened.
fn if_arms(node: Node<'_>) -> Vec<Arm> {
    let mut arms = Vec::new();
    if let Some(consequence) = node.child_for_field_name("consequence") {
        arms.push(body(consequence, header(node)));
    }
    for alt in node.children_for_field_name("alternative") {
        if is_if(alt.kind()) {
            arms.extend(if_arms(alt)); // Go: `else if` is the alternative itself
            continue;
        }
        let nested = alt.named_children();
        if alt.kind() == "elif_clause" {
            let at = alt.child_for_field_name("consequence").unwrap_or(alt);
            arms.push(body(at, header(alt)));
        } else if nested.len() == 1 && is_if(nested[0].kind()) {
            arms.extend(if_arms(nested[0])); // `else if`: one more arm of the same branch
        } else {
            arms.push(body(alt, "else".to_string()));
        }
    }
    arms
}

/// Statements that leave the block they are in: the code after them in that block does not run. `EXIT`.
fn exit_keyword(kind: &str) -> Option<&str> {
    let keyword = kind
        .strip_suffix("_statement")
        .or_else(|| kind.strip_suffix("_expression"))?;
    matches!(keyword, "continue" | "return" | "break" | "raise" | "throw").then_some(keyword)
}

fn is_comment(node: Node<'_>) -> bool {
    node.kind().contains("comment")
}

/// The named, non-comment children of a block (through Go's `statement_list`).
fn statements_of(block: Node<'_>) -> Vec<Node<'_>> {
    let kids: Vec<Node<'_>> = block
        .named_children()
        .into_iter()
        .filter(|c| !is_comment(*c))
        .collect();
    if kids.len() == 1 && kids[0].kind() == "statement_list" {
        statements_of(kids[0])
    } else {
        kids
    }
}

/// An `if` with no `else` whose body ends by leaving (`continue`, `return`, `break`, `raise`, `throw`) makes the
/// statements after it in its block an `else`: the arm from the next statement to the block's last one.
fn implicit_else(node: Node<'_>, arms: &[Arm]) -> Option<Arm> {
    if arms.len() != 1 {
        return None;
    }
    let consequence = node.child_for_field_name("consequence");
    let last = consequence.and_then(|c| statements_of(c).last().copied());
    let exit = match last {
        Some(last) if last.kind() == "expression_statement" => {
            last.named_children().first().copied()
        }
        other => other,
    };
    let exit = exit?;
    let leaves_with = exit_keyword(exit.kind())?;
    let parent = node.parent()?;
    let siblings = statements_of(parent);
    // `findIndex` gives -1 when the `if` is no statement of its parent: then every statement comes after it
    let from = siblings
        .iter()
        .position(|s| *s == node)
        .map_or(0, |at| at + 1);
    let after = &siblings[from..];
    let (first, last) = (after.first()?, after.last()?);
    Some(Arm {
        start: first.start_position().row as i64 + 1,
        start_col: first.start_position().column as i64 + 1,
        end: last.end_position().row as i64 + 1,
        condition: "else".to_string(),
        implicit: true,
        leaves_with: Some(leaves_with.to_string()),
    })
}

/// The case nodes of a switch, not those of a switch nested in one of them.
fn case_arms(node: Node<'_>) -> Vec<Arm> {
    fn walk(n: Node<'_>, arms: &mut Vec<Arm>) {
        for child in n.named_children() {
            if is_case(child.kind()) {
                arms.push(body(child, header(child)));
            } else if !is_switch(child.kind()) {
                walk(child, arms);
            }
        }
    }
    let mut arms = Vec::new();
    walk(node, &mut arms);
    arms
}

/// Every loop and branch in `lines` of the tree, outermost first (in source order).
fn control_blocks(root: Node<'_>, lines: LineRange) -> Vec<ControlBlock> {
    fn walk(node: Node<'_>, else_if: bool, lines: LineRange, out: &mut Vec<ControlBlock>) {
        let at = range(node);
        if at.end < lines.start || at.start > lines.end {
            return;
        }
        let inside = at.start >= lines.start && at.end <= lines.end;
        if inside && is_loop(node.kind()) {
            out.push(ControlBlock {
                kind: BlockKind::Loop,
                start: at.start,
                end: at.end,
                condition: header(node),
                arms: Vec::new(),
            });
        } else if inside && is_if(node.kind()) && !else_if {
            let mut arms = if_arms(node);
            let rest = implicit_else(node, &arms);
            let rest_end = rest.as_ref().map_or(at.end, |r| r.end);
            if let Some(rest) = rest {
                arms.push(rest);
            }
            let end = lines.end.min(at.end.max(rest_end));
            out.push(ControlBlock {
                kind: BlockKind::Branch,
                start: at.start,
                end,
                condition: header(node),
                arms,
            });
        } else if inside && is_switch(node.kind()) {
            out.push(ControlBlock {
                kind: BlockKind::Branch,
                start: at.start,
                end: at.end,
                condition: header(node),
                arms: case_arms(node),
            });
        }
        let named = node.named_children();
        for child in named.iter().copied() {
            // the `if` of an `else if` is an arm of its parent, not a branch of its own
            // (`child.equals(alternative ?? child)`: with no alternative, every `if` child of an `if` counts)
            let chained = is_if(child.kind())
                && ((is_if(node.kind())
                    && node
                        .child_for_field_name("alternative")
                        .is_none_or(|alt| alt == child))
                    || (node.kind() == "else_clause" && named.len() == 1));
            walk(child, chained, lines, out);
        }
    }
    let mut out = Vec::new();
    walk(root, false, lines, &mut out);
    out
}

/// Parse `source` and return the loops and branches between `lines`; `[]` for a language without a grammar. `Err`
/// is what TypeScript throws (the caller treats it as "no blocks").
pub fn control_blocks_of(
    pool: &ParserPool,
    file: &str,
    language: FileLanguage,
    source: &str,
    lines: LineRange,
) -> Result<Vec<ControlBlock>, Error> {
    Ok(
        with_parsed_file(pool, file, language, source, |ctx, _pack| {
            control_blocks(ctx.tree.root_node(), lines)
        })?
        .unwrap_or_default(),
    )
}
