//! Port of `packages/indexer/test/go-classify.test.ts`.

mod common;

use std::collections::HashSet;

use common::go_java::{covered, dotted, locate, src};
use common::with_tree;
use xpl_indexer::languages::types::{
    ClassifiedSite, FileContext, FileFacts, LanguagePack, SiteKind, Span,
};

/// The file `path` with text `source`, its facts, and `classify_site` at a `«…»` marked position.
struct Parsed<'a> {
    source: &'a str,
    ctx: &'a FileContext<'a>,
    pack: &'static dyn LanguagePack,
    facts: FileFacts,
}

impl Parsed<'_> {
    fn at(&self, context: &str) -> Option<ClassifiedSite> {
        let (line, col) = locate(self.source, context);
        self.pack.classify_site(self.ctx, line, col)
    }

    /// `kind «covered text»` of the classification at a marked position.
    fn shown(&self, context: &str) -> Option<String> {
        self.at(context)
            .map(|c| format!("{} «{}»", c.kind, covered(self.source, &c.site)))
    }
}

fn parsed<T>(path: &str, source: &str, f: impl FnOnce(&Parsed<'_>) -> T) -> T {
    with_tree(path, source, None, |ctx, pack| {
        let facts = pack.extract(ctx).expect("extracts");
        f(&Parsed {
            source,
            ctx,
            pack,
            facts,
        })
    })
}

fn source() -> String {
    src(&[
        "package sample",                                                   // 1
        "",                                                                 // 2
        "import (",                                                         // 3
        "\t\"fmt\"",                                                        // 4
        "\tq2 \"example.com/m/queue\"",                                     // 5
        "\t_ \"embed\"",                                                    // 6
        "\t. \"os\"",                                                       // 7
        ")",                                                                // 8
        "",                                                                 // 9
        "type Runner struct {",                                             // 10
        "\tqueue JobQueue",                                                 // 11
        "\tpool  *worker.Pool",                                             // 12
        "\tBase",                                                           // 13
        "\tio.Closer",                                                      // 14
        "}",                                                                // 15
        "",                                                                 // 16
        "type Iface interface {",                                           // 17
        "\tio.Reader",                                                      // 18
        "\tRun()",                                                          // 19
        "}",                                                                // 20
        "",                                                                 // 21
        "var counter int",                                                  // 22
        "",                                                                 // 23
        "func (r *Runner) Dispatch(ctx context.Context, job *Job) error {", // 24
        "\tw, err := r.pool.Lease(ctx)",                                    // 25
        "\tresult := w.Run(job)",                                           // 26
        "\tr.count++",                                                      // 27
        "\tcounter = 1",                                                    // 28
        "\tr.field, counter = 2, 3",                                        // 29
        "\tq2.Do(Job{ID: \"x\"}, &worker.Options{})",                       // 30
        "\tr.queue.Requeue(",                                               // 31
        "\t\tjob,",                                                         // 32
        "\t)",                                                              // 33
        "\tfmt.Println(result, err)",                                       // 34
        "\tx := (*Impl)(nil)",                                              // 35
        "\tvar y Local",                                                    // 36
        "\thandlers[k].Run()",                                              // 37
        "\treturn nil",                                                     // 38
        "}",                                                                // 39
    ])
}

fn read(bare: bool) -> impl Fn(Option<ClassifiedSite>) -> bool {
    move |c| c.is_some_and(|c| c.kind == SiteKind::Read && c.bare == bare)
}

fn kind_of(c: Option<ClassifiedSite>) -> Option<SiteKind> {
    c.map(|c| c.kind)
}

// ─── Go classifySite agrees with the sites `extract` emits ──────────────────────────────────────

#[test]
fn every_emitted_call_extends_type_ref_write_site_is_found_by_classify_site() {
    let source = source();
    parsed("a.go", &source, |ex| {
        let key = |kind: SiteKind, s: &Span| {
            format!(
                "{} {}:{}-{}:{}",
                kind, s.start_line, s.start_col, s.end_line, s.end_col
            )
        };
        let mut classified: HashSet<String> = HashSet::new();
        let identifiers = ex.ctx.tree.root_node().descendants_of_type(&[
            "identifier",
            "field_identifier",
            "type_identifier",
            "package_identifier",
        ]);
        for node in identifiers {
            let start = node.start_position();
            if let Some(r) =
                ex.pack
                    .classify_site(ex.ctx, start.row as i64 + 1, start.column as i64 + 1)
            {
                classified.insert(key(r.kind, &r.site));
            }
        }
        let missing: Vec<String> = ex
            .facts
            .sites
            .iter()
            .filter(|s| !classified.contains(&key(s.kind, &s.site)))
            .map(|s| format!("{} {}", s.kind, dotted(&s.qualifier, &s.name)))
            .collect();
        assert_eq!(missing, Vec::<String>::new());
        assert!(ex.facts.sites.len() > 15);
    });
}

#[test]
fn classifies_import_specs_alias_blank_dot_path_with_the_bindings_span() {
    let source = source();
    parsed("a.go", &source, |ex| {
        let bindings = &ex.facts.imports;
        assert_eq!(
            bindings
                .iter()
                .map(|b| b.local_name.as_str())
                .collect::<Vec<_>>(),
            ["fmt", "q2", "_", "."]
        );
        let contexts = [
            "\t\"«f»mt\"",                    // inside the path of an un-aliased import
            "\t«q»2 \"example.com/m/queue\"", // the alias
            "\t«_» \"embed\"",                // blank identifier
            "\t«.» \"os\"",                   // dot
        ];
        let import = |site: Span| {
            Some(ClassifiedSite {
                kind: SiteKind::Import,
                site,
                bare: false,
            })
        };
        for (i, context) in contexts.iter().enumerate() {
            assert_eq!(ex.at(context), import(bindings[i].site), "{context}");
        }
        assert_eq!(
            ex.at("q2 \"«e»xample.com/m/queue\""),
            import(bindings[1].site)
        );
    });
}

// ─── Go classifySite: the specific kinds ────────────────────────────────────────────────────────

#[test]
fn calls_functions_methods_chains_package_functions_multi_line_calls_get_the_whole_call_as_the_site(
) {
    let source = source();
    parsed("a.go", &source, |ex| {
        let shown = |context: &str| ex.shown(context);
        assert_eq!(
            shown("r.pool.«L»ease(ctx)").as_deref(),
            Some("call «r.pool.Lease(ctx)»")
        );
        assert_eq!(shown("w.«R»un(job)").as_deref(), Some("call «w.Run(job)»"));
        assert!(shown("q2.«D»o(Job").unwrap().starts_with("call «q2.Do(Job"));
        assert_eq!(
            shown("fmt.«P»rintln(result").as_deref(),
            Some("call «fmt.Println(result, err)»")
        );
        // a multi-line call is classified with the same site as `extract` (the whole call, 3 lines)
        assert_eq!(
            shown("r.queue.«R»equeue(").as_deref(),
            Some("call «r.queue.Requeue(⏎\t\tjob,⏎\t)»")
        );
        let site = ex.at("r.queue.«R»equeue(").unwrap().site;
        assert_eq!((site.start_line, site.end_line), (31, 33));
    });
}

#[test]
fn composite_literals_are_calls_of_the_type_with_the_literal_as_the_site() {
    let source = source();
    parsed("a.go", &source, |ex| {
        assert_eq!(
            ex.shown("q2.Do(«J»ob{ID: \"x\"}").as_deref(),
            Some("call «Job{ID: \"x\"}»")
        );
        assert_eq!(
            ex.shown("&worker.«O»ptions{}").as_deref(),
            Some("call «worker.Options{}»")
        );
    });
}

#[test]
fn type_names_fields_parameters_qualified_names_conversions_var_types() {
    let source = source();
    parsed("a.go", &source, |ex| {
        let shown = |context: &str| ex.shown(context);
        assert_eq!(
            shown("queue «J»obQueue").as_deref(),
            Some("type-ref «JobQueue»")
        );
        // a qualified type name: the site is the whole `worker.Pool`, from either part
        assert_eq!(
            shown("*worker.«P»ool").as_deref(),
            Some("type-ref «worker.Pool»")
        );
        assert_eq!(shown("job *«J»ob)").as_deref(), Some("type-ref «Job»"));
        assert_eq!(shown("(*«I»mpl)(nil)").as_deref(), Some("type-ref «Impl»"));
        assert_eq!(shown("var y «L»ocal").as_deref(), Some("type-ref «Local»"));
        // the receiver type
        assert_eq!(shown("(r *«R»unner)").as_deref(), Some("type-ref «Runner»"));
    });
}

#[test]
fn embedded_fields_and_interface_elements_are_extends() {
    let source = source();
    parsed("a.go", &source, |ex| {
        let shown = |context: &str| ex.shown(context);
        assert_eq!(shown("\t«B»ase").as_deref(), Some("extends «Base»"));
        assert_eq!(shown("io.«C»loser").as_deref(), Some("extends «io.Closer»"));
        assert_eq!(shown("io.«R»eader").as_deref(), Some("extends «io.Reader»"));
    });
}

#[test]
fn writes_increments_assignments_to_package_variables_and_fields_multiple_targets() {
    let source = source();
    parsed("a.go", &source, |ex| {
        let shown = |context: &str| ex.shown(context);
        assert_eq!(shown("r.«c»ount++").as_deref(), Some("write «r.count++»"));
        assert_eq!(
            shown("«c»ounter = 1").as_deref(),
            Some("write «counter = 1»")
        );
        assert_eq!(
            shown("r.«f»ield, counter").as_deref(),
            Some("write «r.field, counter = 2, 3»")
        );
        assert_eq!(
            shown("r.field, «c»ounter = 2").as_deref(),
            Some("write «r.field, counter = 2, 3»")
        );
    });
}

#[test]
fn classifies_by_syntax_alone_receivers_extract_cannot_spell_are_still_calls() {
    let source = source();
    parsed("a.go", &source, |ex| {
        assert_eq!(
            ex.shown("handlers[k].«R»un()").as_deref(),
            Some("call «handlers[k].Run()»")
        );
        assert!(!ex
            .facts
            .sites
            .iter()
            .any(|s| s.name == "Run" && s.qualifier.iter().any(|q| q == "handlers")));
    });
}

// ─── Go classifySite: reads, and everything else is undefined ───────────────────────────────────

#[test]
fn names_and_selector_fields_in_value_positions_are_reads_bare_names_flagged_scip_says_whether_they_are_variables(
) {
    let source = source();
    parsed("a.go", &source, |ex| {
        assert!(read(true)(ex.at("«r».pool.Lease"))); // a receiver in a chain
        assert!(read(false)(ex.at("r.«p»ool.Lease"))); // a field read in a chain, without `bare`
        assert!(read(true)(ex.at("Lease(«c»tx)"))); // an argument
        assert!(read(true)(ex.at("Println(«r»esult")));
    });
}

#[test]
fn declarations_receivers_keys_punctuation_and_positions_outside_the_file_are_nothing() {
    let source = source();
    parsed("a.go", &source, |ex| {
        assert_eq!(ex.at("type «R»unner struct"), None); // a declaration name
        assert_eq!(ex.at("func (r *Runner) «D»ispatch("), None); // a method name
        assert_eq!(ex.at("func («r» *Runner)"), None); // the receiver variable
        assert_eq!(ex.at("«w», err :="), None); // a declared local
        assert_eq!(ex.at("Job{«I»D:"), None); // a composite literal key
        assert_eq!(ex.at("var «c»ounter int"), None);
        assert_eq!(ex.at("«p»ackage sample"), None);
        assert_eq!(ex.at("«i»mport ("), None);
        assert_eq!(ex.at("Lease«(»ctx)"), None); // punctuation
        assert_eq!(ex.pack.classify_site(ex.ctx, 999, 1), None);
    });
}

#[test]
fn a_name_that_is_an_argument_or_operand_is_a_read_not_a_call_or_write_even_when_it_also_appears_as_one_elsewhere(
) {
    let source2 = src(&[
        "package p",
        "func f(cb func()) {", // 2
        "\tcb()",              // 3
        "\tg(cb)",             // 4
        "\tcb.x = 1",          // 5
        "}",
    ]);
    parsed("b.go", &source2, |ex| {
        assert_eq!(kind_of(ex.at("\t«c»b()")), Some(SiteKind::Call));
        assert!(read(true)(ex.at("g(«c»b)"))); // an argument is a read
        assert!(read(true)(ex.at("«c»b.x = 1"))); // the receiver of a write is read
        assert_eq!(kind_of(ex.at("cb.«x» = 1")), Some(SiteKind::Write));
    });
}
