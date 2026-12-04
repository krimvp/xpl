//! Port of `packages/indexer/src/ast.ts`.
//!
//! Language-agnostic helpers over tree-sitter nodes and spans, shared by the framework and the packs.
//!
//! Convention (schema.rs, ARCHITECTURE.md §2.1): lines and columns are 1-based and inclusive, columns are
//! UTF-16 code units. A `syntax::Node` reports 0-based rows/columns (in UTF-16 code units) with an exclusive
//! end; the helpers here convert.

use std::cmp::Ordering;

use xpl_core::util::utf16_len;

pub use crate::languages::types::Span;
use crate::syntax::Node;

/// Convert tree-sitter points (0-based row/column, exclusive end) to a `Span`. A node that ends at column 0
/// of a later row (it swallowed the newline, e.g. a YAML document) ends at the end of the previous line.
pub fn points_to_span<S: AsRef<str>>(
    start_row: usize,
    start_column: usize,
    end_row: usize,
    end_column: usize,
    lines: &[S],
) -> Span {
    let mut last_row = end_row;
    let mut last_col = end_column;
    if end_column == 0 && end_row > start_row {
        last_row = end_row - 1;
        last_col = lines
            .get(last_row)
            .map_or(0, |line| utf16_len(line.as_ref()));
    }
    let start_line = start_row as i64 + 1;
    let start_col = start_column as i64 + 1;
    let end_line = last_row as i64 + 1;
    // Exclusive 0-based end column == inclusive 1-based end column. Zero-width nodes are widened to 1.
    let end_col = (last_col as i64).max(if end_line == start_line { start_col } else { 1 });
    Span {
        start_line,
        start_col,
        end_line,
        end_col,
    }
}

/// The span of `node`.
pub fn node_span<S: AsRef<str>>(node: Node<'_>, lines: &[S]) -> Span {
    let s = node.start_position();
    let e = node.end_position();
    points_to_span(s.row, s.column, e.row, e.column, lines)
}

/// From the start of `first` to the end of `last`.
pub fn span_between<S: AsRef<str>>(first: Node<'_>, last: Node<'_>, lines: &[S]) -> Span {
    let s = first.start_position();
    let e = last.end_position();
    points_to_span(s.row, s.column, e.row, e.column, lines)
}

/// Number of lines a span covers.
pub fn span_line_count(span: &Span) -> i64 {
    span.end_line - span.start_line + 1
}

/// Is the 1-based position inside the span (inclusive)?
pub fn span_contains(span: &Span, line: i64, col: i64) -> bool {
    if line < span.start_line || line > span.end_line {
        return false;
    }
    if line == span.start_line && col < span.start_col {
        return false;
    }
    if line == span.end_line && col > span.end_col {
        return false;
    }
    true
}

/// Order two positions: `Less` if a is before b.
pub fn compare_pos(a_line: i64, a_col: i64, b_line: i64, b_col: i64) -> Ordering {
    a_line.cmp(&b_line).then(a_col.cmp(&b_col))
}

/// Innermost-span lookup over a set of (possibly nested) spans of one file: "which item most tightly
/// contains this position?". Items must be properly nested or disjoint; partially overlapping items are
/// tolerated (the answer is still an item that contains the position).
#[derive(Clone, Debug)]
pub struct SpanIndex<T> {
    starts: Vec<Span>,
    values: Vec<T>,
    parents: Vec<Option<usize>>,
}

impl<T> SpanIndex<T> {
    pub fn new(items: impl IntoIterator<Item = (Span, T)>) -> SpanIndex<T> {
        let mut order: Vec<(Span, T)> = items.into_iter().collect();
        // Stable: items that start and end alike keep the order they were given in.
        order.sort_by(|a, b| {
            compare_pos(a.0.start_line, a.0.start_col, b.0.start_line, b.0.start_col)
                .then_with(|| compare_pos(b.0.end_line, b.0.end_col, a.0.end_line, a.0.end_col))
        });
        let (starts, values): (Vec<Span>, Vec<T>) = order.into_iter().unzip();
        let mut parents = vec![None; starts.len()];
        // parent[i] = nearest earlier item that contains item i's start (a stack sweep).
        let mut stack: Vec<usize> = Vec::new();
        for (i, s) in starts.iter().enumerate() {
            while let Some(top) = stack.last() {
                if span_contains(&starts[*top], s.start_line, s.start_col) {
                    break;
                }
                stack.pop();
            }
            parents[i] = stack.last().copied();
            stack.push(i);
        }
        SpanIndex {
            starts,
            values,
            parents,
        }
    }

    pub fn size(&self) -> usize {
        self.values.len()
    }

    /// Index of the last item whose start is at or before the position (`None` if none).
    fn last_starting_at_or_before(&self, line: i64, col: i64) -> Option<usize> {
        self.starts
            .partition_point(|s| compare_pos(s.start_line, s.start_col, line, col).is_le())
            .checked_sub(1)
    }

    /// The innermost item containing the position.
    pub fn innermost(&self, line: i64, col: i64) -> Option<&T> {
        let mut at = self.last_starting_at_or_before(line, col);
        while let Some(i) = at {
            if span_contains(&self.starts[i], line, col) {
                return Some(&self.values[i]);
            }
            at = self.parents[i];
        }
        None
    }

    /// Every item containing the position, innermost first.
    pub fn containing(&self, line: i64, col: i64) -> Vec<&T> {
        let mut out = Vec::new();
        let mut at = self.last_starting_at_or_before(line, col);
        while let Some(i) = at {
            if span_contains(&self.starts[i], line, col) {
                out.push(&self.values[i]);
            }
            at = self.parents[i];
        }
        out
    }
}
