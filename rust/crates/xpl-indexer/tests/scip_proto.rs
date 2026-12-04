//! Port of `packages/indexer/test/scip-proto.test.ts`: the protobuf reader, the SCIP decoder and SCIP symbol
//! strings. One test per `it(...)`, with the same literals.

mod common;

use std::time::Instant;

use common::scip::{
    encode_index, DocumentSpec, IndexSpec, OccurrenceSpec, RelationshipSpec, SymbolInfoSpec, Writer,
};
use serde_json::{json, Value};
use xpl_indexer::scip::proto::{
    decode_index, parse_scip_range, PositionEncoding, ProtoError, ProtoReader, ScipRange,
    SymbolRole, Tag, WireType,
};
use xpl_indexer::scip::symbol::{
    is_constructor_symbol, is_local_symbol, is_module_symbol, is_type_symbol, parse_scip_symbol,
    symbol_path, without_version, DescriptorSuffix, ScipSymbol,
};

fn reader(bytes: &[u8]) -> ProtoReader<'_> {
    ProtoReader::new(bytes)
}

/// The message of an error; panics when there is none (`expect(...).toThrow(...)`).
fn error<T: std::fmt::Debug>(result: Result<T, ProtoError>) -> String {
    result.expect_err("an error").message
}

fn as_json<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("JSON")
}

fn tag(field: u64, wire_type: i64) -> Tag {
    Tag { field, wire_type }
}

fn parsed(text: &str) -> ScipSymbol {
    parse_scip_symbol(text).unwrap_or_else(|| panic!("{text} parses"))
}

// ─── ProtoReader: varints ─────────────────────────────────────────────────────────────────────────

#[test]
fn reads_one_byte_multi_byte_and_32_53_bit_varints() {
    assert_eq!(reader(&[0x00]).read_varint().unwrap(), 0.0);
    assert_eq!(reader(&[0x7f]).read_varint().unwrap(), 127.0);
    assert_eq!(reader(&[0x96, 0x01]).read_varint().unwrap(), 150.0);
    assert_eq!(reader(&[0xac, 0x02]).read_varint().unwrap(), 300.0);
    assert_eq!(
        reader(&[0xff, 0xff, 0xff, 0xff, 0x0f])
            .read_varint()
            .unwrap(),
        f64::from(0xffff_ffff_u32)
    );
    let max_safe = (1u64 << 53) - 1;
    assert_eq!(Writer::new().varint(max_safe).finish().len(), 8);
    assert_eq!(
        reader(&Writer::new().varint(max_safe).finish())
            .read_varint()
            .unwrap(),
        max_safe as f64
    );
}

#[test]
fn reads_int32_with_sign_extension_negative_numbers_take_ten_bytes() {
    let minus_one = [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01];
    assert_eq!(reader(&minus_one).read_int32().unwrap(), -1);
    assert_eq!(
        reader(&Writer::new().int32(-2).finish())
            .read_int32()
            .unwrap(),
        -2
    );
    assert_eq!(
        reader(&Writer::new().int32(-2147483648).finish())
            .read_int32()
            .unwrap(),
        -2147483648
    );
    assert_eq!(
        reader(&Writer::new().int32(2147483647).finish())
            .read_int32()
            .unwrap(),
        2147483647
    );
    // an unsigned 32-bit value wraps like a C cast
    assert_eq!(
        reader(&[0xff, 0xff, 0xff, 0xff, 0x0f])
            .read_int32()
            .unwrap(),
        -1
    );
}

#[test]
fn rejects_truncated_and_over_long_varints() {
    assert!(reader(&[0x80]).read_varint().is_err());
    assert!(error(reader(&[0x80]).read_int32()).contains("truncated varint"));
    assert!(error(reader(&[0x80; 11]).read_varint()).contains("longer than 10 bytes"));
}

#[test]
fn splits_tags_into_field_number_and_wire_type_including_fields_above_15() {
    let bytes = Writer::new()
        .tag(1, WireType::Bytes as u64)
        .tag(16, WireType::Varint as u64)
        .tag(1000, 5)
        .finish();
    let mut r = reader(&bytes);
    assert_eq!(r.read_tag().unwrap(), tag(1, 2));
    assert_eq!(r.read_tag().unwrap(), tag(16, 0));
    assert_eq!(r.read_tag().unwrap(), tag(1000, 5));
    assert!(r.done());
    assert!(error(reader(&[0x00]).read_tag()).contains("invalid field number"));
}

// ─── ProtoReader: length-delimited data ───────────────────────────────────────────────────────────

#[test]
fn reads_strings_as_utf_8_and_bytes_as_views() {
    let payload = "héllo 🚀".as_bytes();
    let bytes = Writer::new()
        .varint(payload.len() as u64)
        .raw(payload)
        .finish();
    assert_eq!(reader(&bytes).read_string().unwrap(), "héllo 🚀");
    let mut r = reader(&[3, 1, 2, 3, 9]);
    assert_eq!(r.read_bytes().unwrap(), [1, 2, 3]);
    assert_eq!(r.pos, 4);
}

#[test]
fn reads_nested_messages_without_copying_and_confines_them_to_their_length() {
    let outer = Writer::new()
        .message(1, |m| {
            m.field(2, 42).field(3, 7);
        })
        .field(9, 1)
        .finish();
    let mut r = reader(&outer);
    assert_eq!(r.read_tag().unwrap().field, 1);
    let mut inner = r.read_message().unwrap();
    assert_eq!(inner.read_tag().unwrap(), tag(2, 0));
    assert_eq!(inner.read_varint().unwrap(), 42.0);
    assert_eq!(inner.read_tag().unwrap().field, 3);
    assert_eq!(inner.read_varint().unwrap(), 7.0);
    assert!(inner.done());
    assert_eq!(r.read_tag().unwrap().field, 9); // the parent continues after the nested message
}

#[test]
fn rejects_fields_that_overrun_their_message() {
    assert!(error(reader(&[5, 1, 2]).read_bytes()).contains("overruns"));
    assert!(error(reader(&[5, 1, 2]).read_message().map(|_| ())).contains("overruns"));
    assert!(
        error(ProtoReader::range(&[1, 2, 3], 2, 1).map(|_| ())).contains("invalid reader range")
    );
}

#[test]
fn reads_repeated_int32_in_packed_and_unpacked_form() {
    let mut out: Vec<i64> = Vec::new();
    let packed = Writer::new().packed(1, &[3, -1, 300]).finish();
    let mut r = reader(&packed);
    let tag = r.read_tag().unwrap();
    r.read_repeated_int32(tag.wire_type, &mut out).unwrap();
    assert_eq!(out, [3, -1, 300]);

    let unpacked = Writer::new().field(1, 5).field(1, 6).finish();
    let mut u = reader(&unpacked);
    for _ in 0..2 {
        let wire_type = u.read_tag().unwrap().wire_type;
        u.read_repeated_int32(wire_type, &mut out).unwrap();
    }
    assert_eq!(out, [3, -1, 300, 5, 6]);
    assert!(error(reader(&[]).read_repeated_int32(5, &mut out)).contains("wire type 5"));
}

// ─── ProtoReader.skip ─────────────────────────────────────────────────────────────────────────────

#[test]
fn skips_every_wire_type() {
    let bytes = Writer::new()
        .field(1, 300) // varint
        .tag(2, WireType::Fixed64 as u64)
        .raw(&[1, 2, 3, 4, 5, 6, 7, 8])
        .string(3, "skipped")
        .tag(4, WireType::Fixed32 as u64)
        .raw(&[1, 2, 3, 4])
        .field(5, 99)
        .finish();
    let mut r = reader(&bytes);
    for _ in 0..4 {
        let wire_type = r.read_tag().unwrap().wire_type;
        r.skip(wire_type).unwrap();
    }
    assert_eq!(r.read_tag().unwrap(), tag(5, 0));
    assert_eq!(r.read_varint().unwrap(), 99.0);
}

#[test]
fn skips_nested_groups() {
    let bytes = Writer::new()
        .tag(1, WireType::StartGroup as u64)
        .field(2, 1)
        .tag(3, WireType::StartGroup as u64)
        .string(4, "in")
        .tag(3, WireType::EndGroup as u64)
        .tag(1, WireType::EndGroup as u64)
        .field(7, 1)
        .finish();
    let mut r = reader(&bytes);
    let wire_type = r.read_tag().unwrap().wire_type;
    r.skip(wire_type).unwrap();
    assert_eq!(r.read_tag().unwrap().field, 7);
}

#[test]
fn fails_on_unknown_wire_types_truncated_fields_and_unterminated_groups() {
    assert!(error(reader(&[]).skip(6)).contains("unsupported wire type"));
    assert!(error(reader(&[1, 2, 3]).skip(WireType::Fixed32)).contains("truncated"));
    assert!(error(reader(&[1, 2, 3]).skip(WireType::Fixed64)).contains("truncated"));
    assert!(error(reader(&[9, 1]).skip(WireType::Bytes)).contains("truncated"));
    let open = Writer::new()
        .tag(1, WireType::StartGroup as u64)
        .field(2, 1)
        .finish();
    let mut r = reader(&open);
    r.read_tag().unwrap();
    assert!(error(r.skip(WireType::StartGroup)).contains("unterminated group"));
}

// ─── decodeIndex ──────────────────────────────────────────────────────────────────────────────────

const SYMBOL: &str = "scip-typescript npm pkg 1.0.0 src/`a.ts`/A#run().";

fn occurrence(range: &[i64], symbol: Option<&str>, roles: Option<i64>) -> OccurrenceSpec {
    OccurrenceSpec {
        range: range.to_vec(),
        symbol: symbol.map(str::to_string),
        roles,
        enclosing_range: None,
    }
}

#[test]
fn decodes_metadata_documents_occurrences_symbols_relationships_and_external_symbols() {
    let encoded = encode_index(&IndexSpec {
        tool: Some(("scip-typescript".to_string(), "0.4.0".to_string())),
        project_root: Some("file:///work/repo".to_string()),
        text_encoding: Some(1),
        documents: vec![
            DocumentSpec {
                path: "src/a.ts".to_string(),
                language: Some("TypeScript".to_string()),
                position_encoding: Some(PositionEncoding::Utf8),
                occurrences: vec![
                    OccurrenceSpec {
                        range: vec![3, 4, 7],
                        symbol: Some(SYMBOL.to_string()),
                        roles: Some(SymbolRole::Definition),
                        enclosing_range: Some(vec![3, 0, 9, 1]),
                    },
                    occurrence(
                        &[10, 2, 12, 5],
                        Some(SYMBOL),
                        Some(SymbolRole::ReadAccess | SymbolRole::Import),
                    ),
                    occurrence(&[0, 0, 0], None, None),
                ],
                symbols: vec![SymbolInfoSpec {
                    symbol: SYMBOL.to_string(),
                    kind: Some(26),
                    display_name: Some("run".to_string()),
                    enclosing_symbol: Some(
                        "scip-typescript npm pkg 1.0.0 src/`a.ts`/A#".to_string(),
                    ),
                    relationships: vec![
                        RelationshipSpec {
                            symbol: "other".to_string(),
                            is_reference: true,
                            is_implementation: true,
                            is_type_definition: true,
                            is_definition: true,
                        },
                        RelationshipSpec {
                            symbol: "plain".to_string(),
                            ..RelationshipSpec::default()
                        },
                    ],
                }],
                ..DocumentSpec::default()
            },
            DocumentSpec {
                path: "src/b.ts".to_string(),
                ..DocumentSpec::default()
            },
        ],
        external_symbols: vec![SymbolInfoSpec {
            symbol: "ext npm x 1 y.".to_string(),
            kind: Some(17),
            ..SymbolInfoSpec::default()
        }],
    });
    let index = decode_index(&encoded).unwrap();
    assert_eq!(
        as_json(&index.metadata),
        json!({
            "toolName": "scip-typescript",
            "toolVersion": "0.4.0",
            "projectRoot": "file:///work/repo",
            "textDocumentEncoding": 1,
        })
    );
    assert_eq!(index.documents.len(), 2);
    let doc = &index.documents[0];
    assert_eq!(doc.relative_path, "src/a.ts");
    assert_eq!(doc.language, "TypeScript");
    assert_eq!(doc.position_encoding, PositionEncoding::Utf8);
    assert_eq!(
        as_json(&doc.occurrences),
        json!([
            { "range": [3, 4, 7], "symbol": SYMBOL, "symbolRoles": 1, "enclosingRange": [3, 0, 9, 1] },
            { "range": [10, 2, 12, 5], "symbol": SYMBOL, "symbolRoles": 10, "enclosingRange": [] },
            { "range": [0, 0, 0], "symbol": "", "symbolRoles": 0, "enclosingRange": [] },
        ])
    );
    assert_eq!(
        as_json(&doc.symbols),
        json!([
            {
                "symbol": SYMBOL,
                "kind": 26,
                "displayName": "run",
                "enclosingSymbol": "scip-typescript npm pkg 1.0.0 src/`a.ts`/A#",
                "relationships": [
                    {
                        "symbol": "other",
                        "isReference": true,
                        "isImplementation": true,
                        "isTypeDefinition": true,
                        "isDefinition": true,
                    },
                    {
                        "symbol": "plain",
                        "isReference": false,
                        "isImplementation": false,
                        "isTypeDefinition": false,
                        "isDefinition": false,
                    },
                ],
            },
        ])
    );
    assert_eq!(index.documents[1].relative_path, "src/b.ts");
    assert!(index.documents[1].occurrences.is_empty());
    assert!(index.documents[1].symbols.is_empty());
    assert_eq!(
        as_json(&index.external_symbols),
        json!([
            {
                "symbol": "ext npm x 1 y.",
                "kind": 17,
                "displayName": "",
                "enclosingSymbol": "",
                "relationships": [],
            },
        ])
    );
}

#[test]
fn decodes_hand_written_bytes_a_whole_index_in_a_few_lines() {
    // Index { metadata { tool_info { name: "t" } }, documents [ { relative_path: "a", occurrences [ { range: [1, 2, 3], symbol: "s", symbol_roles: 1 } ] } ] }
    let buf = [
        0x0a, 0x05, 0x12, 0x03, 0x0a, 0x01, 0x74, // metadata { tool_info { name: "t" } }
        0x12, 0x0f, // documents (15 bytes)
        0x0a, 0x01, 0x61, //   relative_path: "a"
        0x12, 0x0a, //   occurrences (10 bytes)
        0x0a, 0x03, 0x01, 0x02, 0x03, //     range: [1, 2, 3] (packed)
        0x12, 0x01, 0x73, //     symbol: "s"
        0x18, 0x01, //     symbol_roles: 1
    ];
    let index = decode_index(&buf).unwrap();
    assert_eq!(index.metadata.tool_name, "t");
    assert_eq!(
        as_json(&index.documents),
        json!([
            {
                "relativePath": "a",
                "language": "",
                "positionEncoding": 0,
                "symbols": [],
                "occurrences": [{ "range": [1, 2, 3], "symbol": "s", "symbolRoles": 1, "enclosingRange": [] }],
            },
        ])
    );
}

#[test]
fn accepts_an_empty_buffer_and_fields_in_any_order() {
    assert_eq!(
        as_json(&decode_index(&[]).unwrap()),
        json!({
            "metadata": { "toolName": "", "toolVersion": "", "projectRoot": "", "textDocumentEncoding": 0 },
            "documents": [],
            "externalSymbols": [],
        })
    );
    // documents before metadata, occurrence fields shuffled
    let bytes = Writer::new()
        .message(2, |d| {
            d.message(2, |o| {
                o.field(3, 8).string(2, "sym").packed(1, &[1, 1, 4]);
            });
            d.string(1, "z.ts");
        })
        .message(1, |m| {
            m.string(3, "root");
        })
        .finish();
    let index = decode_index(&bytes).unwrap();
    assert_eq!(index.metadata.project_root, "root");
    assert_eq!(index.documents[0].relative_path, "z.ts");
    let occurrence = &index.documents[0].occurrences[0];
    assert_eq!(occurrence.range, [1, 1, 4]);
    assert_eq!(occurrence.symbol, "sym");
    assert_eq!(occurrence.symbol_roles, 8);
}

#[test]
fn decodes_unpacked_repeated_ranges() {
    let bytes = Writer::new()
        .message(2, |d| {
            d.message(2, |o| {
                o.field(1, 2).field(1, 3).field(1, 9);
            });
        })
        .finish();
    assert_eq!(
        decode_index(&bytes).unwrap().documents[0].occurrences[0].range,
        [2, 3, 9]
    );
}

#[test]
fn skips_unknown_and_unneeded_fields_at_every_level() {
    let bytes = Writer::new()
        .message(1, |m| {
            m.field(1, 0); // protocol version
            m.message(2, |t| {
                t.string(1, "tool")
                    .string(2, "1.2")
                    .string(3, "--flag")
                    .field(9, 1);
            });
            m.string(3, "root")
                .field(4, 2)
                .tag(15, WireType::Fixed32 as u64)
                .raw(&[0, 0, 0, 0]);
        })
        .message(2, |d| {
            d.string(1, "a.ts")
                .string(5, "document text is skipped")
                .string(4, "Go");
            d.message(2, |o| {
                o.packed(1, &[0, 0, 1]).string(2, "s").field(3, 1);
                o.string(4, "override docs").field(5, 6).message(6, |diag| {
                    diag.field(1, 1);
                });
                o.tag(30, WireType::Fixed64 as u64).raw(&[1; 8]);
            });
            d.message(3, |s| {
                s.string(1, "s").string(3, "docs").message(7, |sig| {
                    sig.string(5, "sig");
                });
                s.message(4, |r| {
                    r.string(1, "t").field(3, 1).string(9, "future");
                });
            });
            d.tag(99, WireType::StartGroup as u64)
                .field(1, 1)
                .tag(99, WireType::EndGroup as u64);
        })
        .string(77, "future top-level field")
        .finish();
    let index = decode_index(&bytes).unwrap();
    assert_eq!(index.metadata.tool_name, "tool");
    assert_eq!(index.metadata.tool_version, "1.2");
    assert_eq!(index.metadata.text_document_encoding, 2);
    let doc = &index.documents[0];
    assert_eq!(doc.language, "Go");
    assert_eq!(
        as_json(&doc.occurrences),
        json!([{ "range": [0, 0, 1], "symbol": "s", "symbolRoles": 1, "enclosingRange": [] }])
    );
    assert_eq!(doc.symbols[0].symbol, "s");
    assert_eq!(doc.symbols[0].relationships.len(), 1);
    assert_eq!(doc.symbols[0].relationships[0].symbol, "t");
    assert!(doc.symbols[0].relationships[0].is_implementation);
}

#[test]
fn prefers_typed_ranges_over_the_deprecated_encoding_and_reads_both_typed_shapes() {
    let bytes = Writer::new()
        .message(2, |d| {
            d.message(2, |o| {
                o.packed(1, &[9, 9, 9]); // deprecated, overridden below
                o.message(8, |r| {
                    r.field(1, 4).field(2, 5).field(3, 8); // single_line_range
                });
                o.message(10, |r| {
                    r.field(1, 4).field(2, 0).field(3, 20); // single_line_enclosing_range
                });
                o.string(2, "a");
            });
            d.message(2, |o| {
                o.message(9, |r| {
                    r.field(1, 1).field(2, 2).field(3, 3).field(4, 4); // multi_line_range
                });
                o.message(11, |r| {
                    r.field(1, 0).field(2, 0).field(3, 9).field(4, 1); // multi_line_enclosing_range
                });
                o.string(2, "b");
            });
        })
        .finish();
    let index = decode_index(&bytes).unwrap();
    let occurrences = &index.documents[0].occurrences;
    assert_eq!(occurrences[0].range, [4, 5, 8]);
    assert_eq!(occurrences[0].enclosing_range, [4, 0, 20]);
    assert_eq!(occurrences[1].range, [1, 2, 3, 4]);
    assert_eq!(occurrences[1].enclosing_range, [0, 0, 9, 1]);
}

#[test]
fn throws_proto_error_for_truncated_or_corrupt_input() {
    let good = encode_index(&IndexSpec {
        documents: vec![DocumentSpec {
            path: "a.ts".to_string(),
            occurrences: vec![occurrence(&[0, 0, 1], Some("s"), None)],
            ..DocumentSpec::default()
        }],
        ..IndexSpec::default()
    });
    assert!(decode_index(&good[..good.len() - 3]).is_err());
    assert!(error(decode_index(&[0x12, 0x7f, 0x01])).contains("overruns"));
    assert!(decode_index(&[0x0f]).is_err()); // wire type 7
}

#[test]
fn decodes_a_large_index_quickly() {
    let occurrences: Vec<OccurrenceSpec> = (0..50_000)
        .map(|i| {
            occurrence(
                &[i, 0, 5],
                Some(&format!("scip-typescript npm p 1 src/`a.ts`/S{}#", i % 100)),
                Some(if i % 7 == 0 { 1 } else { 8 }),
            )
        })
        .collect();
    let encoded = encode_index(&IndexSpec {
        documents: vec![DocumentSpec {
            path: "a.ts".to_string(),
            occurrences,
            ..DocumentSpec::default()
        }],
        ..IndexSpec::default()
    });
    let started = Instant::now();
    let index = decode_index(&encoded).unwrap();
    assert_eq!(index.documents[0].occurrences.len(), 50_000);
    assert!(started.elapsed().as_millis() < 2000);
}

// ─── parseScipRange ───────────────────────────────────────────────────────────────────────────────

fn range(start_line: i64, start_char: i64, end_line: i64, end_char: i64) -> Option<ScipRange> {
    Some(ScipRange {
        start_line,
        start_char,
        end_line,
        end_char,
    })
}

#[test]
fn normalises_three_and_four_element_ranges() {
    assert_eq!(parse_scip_range(&[3, 4, 9]), range(3, 4, 3, 9));
    assert_eq!(parse_scip_range(&[3, 4, 5, 2]), range(3, 4, 5, 2));
    assert_eq!(parse_scip_range(&[0, 0, 0]), range(0, 0, 0, 0));
}

#[test]
fn rejects_malformed_and_inverted_ranges() {
    assert_eq!(parse_scip_range(&[]), None);
    assert_eq!(parse_scip_range(&[1, 2]), None);
    assert_eq!(parse_scip_range(&[1, 2, 3, 4, 5]), None);
    assert_eq!(parse_scip_range(&[-1, 0, 3]), None);
    assert_eq!(parse_scip_range(&[2, 5, 3]), None);
    assert_eq!(parse_scip_range(&[4, 0, 3, 9]), None);
}

// ─── SCIP symbol strings ──────────────────────────────────────────────────────────────────────────

#[test]
fn parses_scip_typescript_symbols() {
    let s = parsed("scip-typescript npm ts-jobrunner 0.1.0 src/`runner.ts`/Runner#dispatch().");
    assert_eq!(s.scheme, "scip-typescript");
    assert_eq!(s.manager, "npm");
    assert_eq!(s.package_name, "ts-jobrunner");
    assert_eq!(s.version, "0.1.0");
    let descriptors: Vec<String> = s
        .descriptors
        .iter()
        .map(|d| format!("{}:{}", d.name, d.suffix.as_str()))
        .collect();
    assert_eq!(
        descriptors,
        [
            "src:namespace",
            "runner.ts:namespace",
            "Runner:type",
            "dispatch:method"
        ]
    );
    assert_eq!(symbol_path(&s).as_deref(), Some("Runner.dispatch"));
    assert!(!is_type_symbol(&s));
    assert!(!is_module_symbol(&s));
}

#[test]
fn classifies_types_modules_constructors_and_accessors() {
    let ty = parsed("scip-typescript npm p 1 src/`q.ts`/Queue#");
    assert!(is_type_symbol(&ty));
    assert_eq!(symbol_path(&ty).as_deref(), Some("Queue"));
    let module = parsed("scip-typescript npm p 1 src/`q.ts`/");
    assert!(is_module_symbol(&module));
    assert_eq!(symbol_path(&module), None);
    let ctor = parsed("scip-typescript npm p 1 src/`q.ts`/Queue#`<constructor>`().");
    assert!(is_constructor_symbol(&ctor));
    assert_eq!(symbol_path(&ctor).as_deref(), Some("Queue.constructor"));
    let getter = parsed("scip-typescript npm p 1 src/`q.ts`/Queue#`<get>size`().");
    assert_eq!(symbol_path(&getter).as_deref(), Some("Queue.size"));
    let py_module = parsed("scip-python python py 0.1.0 `jobrunner.runner`/__init__:");
    assert!(is_module_symbol(&py_module));
}

#[test]
fn parses_python_and_go_symbols() {
    let py = parsed("scip-python python py-jobrunner 0.1.0 `jobrunner.runner`/Runner#dispatch().");
    assert_eq!(symbol_path(&py).as_deref(), Some("Runner.dispatch"));
    let go = parsed(
        "scip-go gomod example.com/jobrunner 9067a8600380 `example.com/jobrunner/internal/runner`/JobQueue#Pop.",
    );
    assert_eq!(go.package_name, "example.com/jobrunner");
    assert_eq!(symbol_path(&go).as_deref(), Some("JobQueue.Pop"));
    let pkg =
        parsed("scip-go gomod example.com/jobrunner . `example.com/jobrunner/internal/queue`/");
    assert!(is_module_symbol(&pkg));
}

#[test]
fn has_no_path_for_parameters_type_parameters_and_synthetic_members() {
    assert_eq!(
        symbol_path(&parsed("scip-typescript npm p 1 src/`a.ts`/f().(arg)")),
        None
    );
    assert_eq!(
        symbol_path(&parsed("scip-typescript npm p 1 src/`a.ts`/Box#[T]")),
        None
    );
    assert_eq!(
        symbol_path(&parsed(
            "scip-typescript npm p 1 src/`c.ts`/Config#metrics.typeLiteral2:prefix."
        )),
        None
    );
}

#[test]
fn handles_escaped_spaces_in_package_fields_and_backticks_in_names() {
    let s = parsed("scheme  x manager my  pkg 1.0 `weird``name`#");
    assert_eq!(s.scheme, "scheme x");
    assert_eq!(s.manager, "manager");
    assert_eq!(s.package_name, "my pkg");
    assert_eq!(s.descriptors[0].name, "weird`name");
    assert_eq!(s.descriptors[0].suffix, DescriptorSuffix::Type);
    assert_eq!(s.descriptors[0].suffix.as_str(), "type");
}

#[test]
fn recognises_local_symbols_and_rejects_malformed_input() {
    assert!(is_local_symbol("local 12"));
    assert!(!is_local_symbol("scip-typescript npm p 1 a#"));
    assert_eq!(parse_scip_symbol("local 12"), None);
    assert_eq!(parse_scip_symbol(""), None);
    assert_eq!(parse_scip_symbol("only three fields"), None);
    assert_eq!(parse_scip_symbol("a b c d Name"), None); // no suffix
    assert_eq!(parse_scip_symbol("a b c d `unterminated"), None);
    assert_eq!(parse_scip_symbol("a b c d f(broken"), None);
}

#[test]
fn blanks_the_package_version_so_the_same_declaration_compares_equal_across_indexes() {
    let a = "scip-go gomod example.com/a 9067a8600380 `example.com/a`/A().";
    let b = "scip-go gomod example.com/a . `example.com/a`/A().";
    assert_eq!(without_version(a), without_version(b));
    assert_ne!(
        without_version(a),
        without_version(&a.replace("example.com/a 9", "example.com/b 9"))
    );
    assert_eq!(
        without_version("scheme  x manager my  pkg 1.0 `n`#"),
        "scheme  x manager my  pkg ~ `n`#"
    );
    assert_eq!(without_version("local 4"), "local 4");
    assert_eq!(without_version("garbage"), "garbage");
}

#[test]
fn parses_overload_disambiguators() {
    let s = parsed("scip-typescript npm p 1 src/`a.ts`/f(+1).");
    let last = &s.descriptors[s.descriptors.len() - 1];
    assert_eq!(last.name, "f");
    assert_eq!(last.suffix.as_str(), "method");
    assert_eq!(last.disambiguator, "+1");
    assert_eq!(symbol_path(&s).as_deref(), Some("f"));
}
