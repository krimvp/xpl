//! Port of `packages/core/test/properties.test.ts`.
//!
//! Seeded randomised tests of the anchor invariants: text that did not change is never reported
//! drifted, and whatever range is reported holds exactly the anchored text.

mod common;

use common::*;
use serde_json::json;
use xpl_core::{
    hash_text, make_anchor, resolve_anchor, slice_lines, AnchorStatus, Span, SymbolKind,
};

/// Small deterministic PRNG: the same numbers as the TypeScript test draws, in the same order.
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(self.0) / 4294967296.0
    }

    fn pick(&mut self, n: i64) -> i64 {
        (self.next() * n as f64).floor() as i64
    }
}

struct RandomFile {
    lines: Vec<String>,
    start: i64,
    end: i64,
}

/// A file of distinct lines (some blank), with a symbol around the middle.
fn random_file(r: &mut Rng) -> RandomFile {
    let n = 30 + r.pick(40);
    let mut lines: Vec<String> = Vec::new();
    for i in 1..=n {
        lines.push(if r.next() < 0.12 {
            String::new()
        } else {
            let indent = "  ".repeat(r.pick(4) as usize);
            format!("{indent}const value{i} = call{i}({});", r.pick(1000))
        });
    }
    // the symbol covers a middle stretch that starts and ends on non-blank lines
    let mut start = 8 + r.pick(5);
    let mut end = n - 8 - r.pick(5);
    while lines[start as usize - 1].is_empty() {
        start += 1;
    }
    while lines[end as usize - 1].is_empty() {
        end -= 1;
    }
    RandomFile { lines, start, end }
}

/// `f.ts` with these lines, and the function `S` on lines `start` to `end`.
fn world_of(lines: &[String], start: i64, end: i64) -> World {
    make_world(WorldDecl {
        files: vec![file("f.ts").text(&lines.join("\n"))],
        symbols: vec![sym("f.ts#S", start, end).kind(SymbolKind::Function)],
        ..Default::default()
    })
}

// ─── anchor invariants (randomised) ─────────────────────────────────────────────────────────────

#[test]
fn unchanged_text_is_never_drifted_and_the_resolved_range_holds_exactly_the_anchored_text() {
    let mut r = Rng(20240607);
    let mut moved = 0;
    for round in 0..250 {
        let RandomFile { lines, start, end } = random_file(&mut r);
        let before = world_of(&lines, start, end);
        // an anchored span of 1-6 non-blank lines inside the symbol
        let size = end - start + 1;
        let from = r.pick(size - 1);
        let to = (size - 1).min(from + r.pick(6));
        let made = make_anchor(
            &json!({ "file": "f.ts", "symbol": "S", "span": { "from": from, "to": to }, "role": "usage" }),
            &before.model,
            &world_texts(&before),
            &Default::default(),
        );
        let Ok(anchor) = made else { continue }; // blank-only span: nothing to anchor
        let anchored_lines = &lines[(start - 1 + from) as usize..(start + to) as usize];

        // edit: insert 1-4 blank lines / new distinct lines above, inside (outside the span) or below
        let mut edited = lines.clone();
        let (mut sym_start, mut sym_end) = (start, end);
        let inserts = 1 + r.pick(4);
        // 1-based first and last anchored line, in current coordinates
        let (mut cur_span_start, mut cur_span_end) = (start + from, start + to);
        for k in 0..inserts {
            let mut at = r.pick(edited.len() as i64 + 1); // insert before edited[at] (0-based)
                                                          // inside the span: move it to just above
            if (cur_span_start..cur_span_end).contains(&at) {
                at = cur_span_start - 1;
            }
            let line1 = at + 1; // the new line's 1-based number
            let text = if r.next() < 0.4 {
                String::new()
            } else {
                format!("// inserted {round}-{k}")
            };
            edited.insert(at as usize, text);
            if line1 <= cur_span_start {
                cur_span_start += 1;
                cur_span_end += 1;
            } else if line1 <= cur_span_end {
                cur_span_end += 1;
            }
            if line1 <= sym_start {
                sym_start += 1;
            }
            if line1 <= sym_end {
                sym_end += 1;
            }
        }
        // keep the symbol range on non-blank lines like a real indexer would
        while edited[sym_start as usize - 1].is_empty() {
            sym_start += 1;
        }
        while edited[sym_end as usize - 1].is_empty() {
            sym_end -= 1;
        }
        if sym_start > cur_span_start || sym_end < cur_span_end {
            continue; // an edit ate into the span's frame
        }

        let after = world_of(&edited, sym_start, sym_end);
        let result = resolve_anchor(&json!(anchor), &after.model, &world_texts(&after), None)
            .expect("no TypeError");
        assert_ne!(result.status, AnchorStatus::Drifted, "round {round}");
        assert_ne!(result.status, AnchorStatus::Missing, "round {round}");
        if result.status == AnchorStatus::Moved {
            moved += 1;
        }
        let text = slice_lines(&edited.join("\n"), &result.range);
        assert_eq!(hash_text(&text), anchor.hash, "round {round}");
        assert_eq!(hash_text(&anchored_lines.join("\n")), anchor.hash);
        // and the reported span is consistent with the reported range
        if let Some(span) = result.span {
            assert_eq!(result.range.start_line, sym_start + span.from);
            assert_eq!(result.range.end_line, sym_start + span.to);
        }
    }
    assert!(moved > 100, "{moved}"); // the edits really do move things
}

#[test]
fn changing_the_anchored_text_makes_it_drifted_or_missing_never_ok() {
    let mut r = Rng(7);
    let mut drifted = 0;
    for round in 0..150 {
        let RandomFile { lines, start, end } = random_file(&mut r);
        let before = world_of(&lines, start, end);
        let size = end - start + 1;
        let from = 1 + r.pick(size - 2);
        let made = make_anchor(
            &json!({ "file": "f.ts", "symbol": "S", "span": { "from": from, "to": from }, "role": "usage" }),
            &before.model,
            &world_texts(&before),
            &Default::default(),
        );
        let Ok(anchor) = made else { continue };
        let mut edited = lines.clone();
        edited[(start - 1 + from) as usize].push_str(" // changed");
        let after = world_of(&edited, start, end);
        let result = resolve_anchor(&json!(anchor), &after.model, &world_texts(&after), None)
            .expect("no TypeError");
        assert_eq!(result.status, AnchorStatus::Drifted, "round {round}");
        drifted += 1;
    }
    assert!(drifted > 100, "{drifted}");
}

#[test]
fn find_a_needle_re_indented_and_re_spaced_still_finds_its_lines() {
    let mut r = Rng(99);
    let mut checked = 0;
    for round in 0..200 {
        let RandomFile { lines, start, end } = random_file(&mut r);
        let world = world_of(&lines, start, end);
        let size = end - start + 1;
        let from = r.pick(size - 3);
        let to = from + r.pick(3);
        let chosen = &lines[(start - 1 + from) as usize..(start + to) as usize];
        let non_blank: Vec<&str> = chosen
            .iter()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect();
        if non_blank.is_empty() || chosen[0].is_empty() || chosen[chosen.len() - 1].is_empty() {
            continue;
        }
        let find = |needle: String| {
            make_anchor(
                &json!({ "file": "f.ts", "symbol": "S", "find": needle, "role": "usage" }),
                &world.model,
                &world_texts(&world),
                &Default::default(),
            )
            .ok()
            .and_then(|anchor| anchor.span)
        };
        // exact needle: the lines as they are
        assert_eq!(
            find(chosen.join("\n")),
            Some(Span { from, to }),
            "exact {round}"
        );
        // tolerant needle: other indentation, blank lines dropped, spaces doubled
        let loose: Vec<String> = non_blank
            .iter()
            .map(|l| format!("{}{}", " ".repeat(r.pick(6) as usize), l.replace(' ', "  ")))
            .collect();
        let found = find(loose.join("\n"));
        // dropping blank lines from a multi-line needle only matches text without blank lines inside
        if !chosen.iter().any(String::is_empty) {
            assert_eq!(found, Some(Span { from, to }), "loose {round}");
        }
        checked += 1;
    }
    assert!(checked > 80, "{checked}");
}
