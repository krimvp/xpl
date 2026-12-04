//! Port of `packages/indexer/test/resolver-bindings.test.ts`.
//!
//! The resolver's handling of import bindings across files (src/resolve/heuristic.rs), with the facts the real
//! language packs of TypeScript gave:
//!
//! - cycles of bindings and star imports must end (the lookups used to restart with a fresh `visited` set at
//!   every binding: RangeError, and the whole build aborted);
//! - only packs that declare `submoduleSpec` retry a missing imported name as a submodule;
//! - a module-level variable used as a receiver in another file has the type its own file's facts give it.
//!
//! `seam_case` stands in for `indexFiles`: it runs the port on what TypeScript's resolver, HTTP pass and
//! resource pass were given for the files of the test, fails where an answer differs from TypeScript's, and
//! returns the references of TypeScript's index for the assertions below (`tests/common/mod.rs`). When
//! `build_index` is ported, `seam_case` gives way to it.

mod common;

use common::{seam_case, src, SeamCase};

const GO_MOD: &str = "module example.com/app\n\ngo 1.22\n";

/// The start lines of the call references `from -> to`, in site order.
fn call_lines(index: &SeamCase, from: &str, to: &str) -> Vec<i64> {
    index
        .refs
        .iter()
        .filter(|r| r.from == from && r.to == to && r.kind.as_str() == "call")
        .map(|r| r.site.start_line)
        .collect()
}

// ─── import cycles end (regression: RangeError in Resolver.exported / bindingEntity) ───
#[test]
fn typescript_barrel_export_of_a_module_that_imports_from_the_barrel_again() {
    let index = seam_case(&[
        (
            "src/index.ts",
            src(&["export * from './b';", "export * from './c';"]),
        ),
        (
            "src/b.ts",
            src(&[
                "import { thing } from './index';",
                "export function f() { thing(); }",
            ]),
        ),
        ("src/c.ts", "export function thing() {}\n".to_string()),
    ]);
    // the cycle index -> b -> index is cut and the lookup goes on to `export * from './c'`
    assert!(index.has_ref("src/b.ts#f", "src/c.ts#thing", Some("call")));
    assert!(index.has_ref("src/b.ts#", "src/c.ts#thing", Some("import")));
}

#[test]
fn typescript_a_barrel_whose_only_source_is_the_module_that_imports_from_it() {
    let index = seam_case(&[
        ("src/index.ts", "export * from './b';\n".to_string()),
        (
            "src/b.ts",
            src(&[
                "import { thing } from './index';",
                "export function f() { thing(); }",
            ]),
        ),
    ]);
    assert_eq!(
        index.ref_triples(None),
        [
            "src/b.ts# -> src/index.ts# (import)",
            "src/index.ts# -> src/b.ts# (import)",
        ]
    );
}

#[test]
fn typescript_two_modules_that_re_export_each_other_s_name() {
    let index = seam_case(&[
        (
            "src/a.ts",
            src(&["import { X } from './b';", "export { X };"]),
        ),
        (
            "src/b.ts",
            src(&["import { X } from './a';", "export { X };"]),
        ),
        (
            "src/c.ts",
            src(&["import { X } from './a';", "export function g() { X(); }"]),
        ),
    ]);
    // X is defined nowhere: the imports end at the modules and nothing loops
    assert_eq!(
        index.ref_triples(None),
        [
            "src/a.ts# -> src/b.ts# (import)",
            "src/b.ts# -> src/a.ts# (import)",
            "src/c.ts# -> src/a.ts# (import)",
        ]
    );
}

#[test]
fn typescript_the_same_cycle_with_the_definition_reachable_through_a_star_export() {
    let index = seam_case(&[
        (
            "src/a.ts",
            src(&["import { X } from './b';", "export { X };"]),
        ),
        (
            "src/b.ts",
            src(&["import { X } from './a';", "export { X };"]),
        ),
        ("src/d.ts", "export function X() {}\n".to_string()),
        (
            "src/e.ts",
            src(&["export * from './a';", "export * from './d';"]),
        ),
        (
            "src/c.ts",
            src(&["import { X } from './e';", "export function g() { X(); }"]),
        ),
    ]);
    assert!(index.has_ref("src/c.ts#g", "src/d.ts#X", Some("call")));
    assert!(index.has_ref("src/c.ts#", "src/d.ts#X", Some("import")));
}

#[test]
fn typescript_star_exports_of_each_other() {
    let index = seam_case(&[
        (
            "src/a.ts",
            src(&["export * from './b';", "export function fa() {}"]),
        ),
        (
            "src/b.ts",
            src(&["export * from './a';", "export function fb() {}"]),
        ),
        (
            "src/c.ts",
            src(&[
                "import { fa, fb } from './a';",
                "export function g() { fa(); fb(); }",
            ]),
        ),
    ]);
    assert!(index.has_ref("src/c.ts#g", "src/a.ts#fa", Some("call")));
    assert!(index.has_ref("src/c.ts#g", "src/b.ts#fb", Some("call")));
}

// ─── `submoduleSpec`: a missing imported name is a submodule only where the pack says so ───
#[test]
fn python_from_pkg_import_sub_is_the_module_pkg_sub() {
    let index = seam_case(&[
        ("pkg/__init__.py", "".to_string()),
        ("pkg/sub.py", "def go(): ...\n".to_string()),
        (
            "app.py",
            src(&["from pkg import sub", "def f():", "    sub.go()"]),
        ),
    ]);
    assert!(index.has_ref("app.py#", "pkg/sub.py#", Some("import")));
    assert!(index.has_ref("app.py#f", "pkg/sub.py#go", Some("call")));
}

#[test]
fn typescript_does_not_import_model_from_user_is_not_user_model() {
    let index = seam_case(&[
        ("src/user.ts", "export const other = 1;\n".to_string()),
        (
            "src/user.model.ts",
            "export function make() {}\n".to_string(),
        ),
        (
            "src/use.ts",
            src(&[
                "import { model } from './user';",
                "export function f() { model.make(); }",
            ]),
        ),
    ]);
    assert!(!index
        .refs
        .iter()
        .any(|r| r.to.starts_with("src/user.model.ts")));
    // the import ends at the module the specifier names
    assert!(index.has_ref("src/use.ts#", "src/user.ts#", Some("import")));
}

#[test]
fn go_does_not_import_x_names_the_package_whatever_files_a_directory_holds() {
    let index = seam_case(&[
        ("go.mod", GO_MOD.to_string()),
        ("internal/q/q.go", src(&["package q", "func Push() {}"])),
        (
            "cmd/main.go",
            src(&[
                "package main",
                r#"import "example.com/app/internal/q""#,
                "func main() { q.Push(); q.Pop() }",
            ]),
        ),
    ]);
    assert!(index.has_ref("cmd/main.go#main", "internal/q/q.go#Push", Some("call")));
    assert_eq!(
        index
            .refs
            .iter()
            .filter(|r| r.kind.as_str() == "call")
            .count(),
        1
    );
}

// ─── a module-level variable used in another file has the type its own file's facts give it ───
#[test]
fn typescript_export_const_bus_new_eventbus_then_bus_emit() {
    let index = seam_case(&[
        (
            "src/bus.ts",
            src(&[
                "export class EventBus {",
                "  emit(topic: string): void {}",
                "  on(topic: string): void {}",
                "}",
                "export const bus = new EventBus();",
                "export const made = makeBus();",
                "function makeBus(): EventBus { return new EventBus(); }",
            ]),
        ),
        (
            "src/use.ts",
            src(&[
                "import { bus, made } from './bus';",
                "import * as ns from './bus';",
                "export function f() {", // 3
                "  bus.emit('a');",      // 4
                "  made.on('b');",       // 5
                "  ns.bus.emit('c');",   // 6
                "}",
            ]),
        ),
    ]);
    assert_eq!(
        call_lines(&index, "src/use.ts#f", "src/bus.ts#EventBus.emit"),
        [4, 6]
    );
    assert_eq!(
        call_lines(&index, "src/use.ts#f", "src/bus.ts#EventBus.on"),
        [5]
    );
}

#[test]
fn python_a_module_level_shared_registry_then_shared_add() {
    let index = seam_case(&[
        ("pkg/__init__.py", "".to_string()),
        (
            "pkg/reg.py",
            src(&[
                "class Registry:",
                "    def add(self, x): ...",
                "    def get(self, x): ...",
                "shared = Registry()",
                "default = make()",
                "def make() -> Registry: ...",
            ]),
        ),
        (
            "app.py",
            src(&[
                "from pkg.reg import shared, default", // 1
                "from pkg import reg",                 // 2
                "def f():",                            // 3
                "    shared.add(1)",                   // 4
                "    default.get(2)",                  // 5
                "    reg.shared.add(3)",               // 6
            ]),
        ),
    ]);
    assert_eq!(
        call_lines(&index, "app.py#f", "pkg/reg.py#Registry.add"),
        [4, 6]
    );
    assert_eq!(
        call_lines(&index, "app.py#f", "pkg/reg.py#Registry.get"),
        [5]
    );
}

#[test]
fn go_a_package_level_var_commandline_newflagset_used_by_its_package_s_other_files_and_by_importers(
) {
    let index = seam_case(&[
        ("go.mod", GO_MOD.to_string()),
        (
            "flags/flags.go",
            src(&[
                "package flags",
                "type FlagSet struct{ name string }",
                "func NewFlagSet(name string) *FlagSet { return &FlagSet{name: name} }",
                "func (f *FlagSet) VarP(name string) {}",
                r#"var CommandLine = NewFlagSet("cli")"#,
                "var Typed *FlagSet",
            ]),
        ),
        (
            "flags/extra.go",
            src(&[
                "package flags",
                r#"func Helper() { CommandLine.VarP("h") }"#,
            ]),
        ),
        (
            "cmd/main.go",
            src(&[
                "package main",
                r#"import "example.com/app/flags""#,
                "func main() {",                   // 3
                "\tflags.CommandLine.VarP(\"x\")", // 4
                "\tflags.Typed.VarP(\"y\")",       // 5
                "}",
            ]),
        ),
    ]);
    assert_eq!(
        call_lines(&index, "cmd/main.go#main", "flags/flags.go#FlagSet.VarP"),
        [4, 5]
    );
    assert_eq!(
        call_lines(
            &index,
            "flags/extra.go#Helper",
            "flags/flags.go#FlagSet.VarP"
        ),
        [2]
    );
}

#[test]
fn a_variable_typed_by_an_external_class_is_opaque_not_guessed_from_its_name() {
    let index = seam_case(&[
        (
            "src/bus.ts",
            src(&[
                "import { Emitter } from 'events';",
                "export const bus = new Emitter();",
            ]),
        ),
        (
            "src/decoy.ts",
            "export class Bus { emit(x: string): void {} }\n".to_string(),
        ),
        (
            "src/use.ts",
            src(&[
                "import { bus } from './bus';",
                "export function f() { bus.emit('a'); }",
            ]),
        ),
    ]);
    assert!(!index.refs.iter().any(|r| r.to == "src/decoy.ts#Bus.emit"));
}
