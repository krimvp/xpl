//! Port of `packages/indexer/test/python-types.test.ts`.

mod common;
mod python_support;

use common::{extract, index_files};
use python_support::src;
use serde_json::json;
use xpl_indexer::languages::types::{TypeFact, TypeFactKind};

use TypeFactKind::{Field, Local, Param, Return};

fn all_facts_of(source: &str) -> Vec<TypeFact> {
    extract("a.py", source).type_facts
}

fn facts_of(source: &str, kind: TypeFactKind) -> Vec<TypeFact> {
    all_facts_of(source)
        .into_iter()
        .filter(|f| f.kind == kind)
        .collect()
}

/// `scopePath.name: <type>` in one line: the type name, `= callee()` for an initCall, `= a.b` for an initChain.
fn show(f: &TypeFact) -> String {
    let what = match (&f.type_name, &f.init_call) {
        (Some(type_name), _) if !type_name.is_empty() => type_name.clone(),
        (_, Some(call)) => {
            let mut parts = call.qualifier.clone();
            parts.push(call.name.clone());
            format!("= {}()", parts.join("."))
        }
        _ => format!("= {}", f.init_chain.as_ref().unwrap().join(".")),
    };
    format!("{} {}.{}: {}", f.kind, f.scope_path, f.name, what)
}

fn shown(source: &str, kind: TypeFactKind) -> Vec<String> {
    facts_of(source, kind).iter().map(show).collect()
}

const NONE: [&str; 0] = [];

// ─── Python type facts: parameters ──────────────────────────────────────────────────────────────

#[test]
fn annotated_parameters_the_receiver_args_and_kwargs_are_not_typed() {
    let source = src(&[
        "class R:",
        "    def m(self, queue: Queue, n: int = 3, *args: int, **kw: str) -> None: ...",
        "    @classmethod",
        "    def c(cls, x: Job): ...",
        "def f(a: Job, b, /, c: 'Worker', *, d: mod.Type = None): ...",
    ]);
    assert_eq!(
        shown(&source, Param),
        [
            "param R.m.queue: Queue",
            "param R.m.n: int",
            "param R.c.x: Job",
            "param f.a: Job",
            "param f.c: Worker",
            "param f.d: mod.Type",
        ]
    );
}

#[test]
fn unwraps_optional_union_with_none_annotated_and_classvar_keeps_the_base_of_generics() {
    let source = src(&[
        "def f(",
        "    a: Optional[Job], b: Job | None, c: None | Job, d: Union[Job, None], e: Annotated[Job, 'x'],",
        "    g: list[Job], h: dict[str, Job], i: typing.Optional[mod.Job], j: Callable[[A], B],",
        "): ...",
    ]);
    assert_eq!(
        shown(&source, Param),
        [
            "param f.a: Job",
            "param f.b: Job",
            "param f.c: Job",
            "param f.d: Job",
            "param f.e: Job",
            "param f.g: list",
            "param f.h: dict",
            "param f.i: mod.Job",
            "param f.j: Callable",
        ]
    );
}

#[test]
fn says_nothing_for_unions_of_several_types_any_and_bare_special_forms() {
    let source =
        src(&["def f(a: A | B, b: Any, c: Union[A, B], d: Final, e: 'A | B', g: typing.Any): ..."]);
    assert_eq!(shown(&source, Param), NONE);
}

#[test]
fn without_an_annotation_an_evident_default_gives_the_type() {
    let source = src(&["def f(a=0, b='x', c=Queue(), d=None, e=[], g=self_like): ..."]);
    assert_eq!(
        shown(&source, Param),
        [
            "param f.a: int",
            "param f.b: str",
            "param f.c: Queue",
            "param f.e: list",
            "param f.g: = self_like",
        ]
    );
}

#[test]
fn parameters_of_nested_functions_belong_to_the_nested_function() {
    let source = src(&["def outer(a: A):", "    def inner(b: B): ..."]);
    assert_eq!(
        shown(&source, Param),
        ["param outer.a: A", "param outer.inner.b: B"]
    );
}

// ─── Python type facts: return types ────────────────────────────────────────────────────────────

#[test]
fn unwraps_optional_awaitable_coroutine_iterator_and_asynciterator_async_def_returns_its_annotation(
) {
    let source = src(&[
        "class P:",
        "    async def lease(self) -> Worker: ...",
        "    def a(self) -> Optional[Worker]: ...",
        "    def b(self) -> Worker | None: ...",
        "    def c(self) -> Awaitable[Worker]: ...",
        "    def d(self) -> Coroutine[Any, Any, Worker]: ...",
        "    def e(self) -> Iterator[Worker]: ...",
        "    def f(self) -> AsyncIterator[Worker]: ...",
        "    def g(self) -> Generator[Worker, None, None]: ...",
        "    def h(self) -> typing.Optional[Awaitable[mod.Worker]]: ...",
        "    async def i(self) -> Optional[Worker]: ...",
        "    def j(self) -> 'Worker': ...",
        "    def k(self) -> list[Worker]: ...",
    ]);
    assert_eq!(
        shown(&source, Return),
        [
            "return P.lease.lease: Worker",
            "return P.a.a: Worker",
            "return P.b.b: Worker",
            "return P.c.c: Worker",
            "return P.d.d: Worker",
            "return P.e.e: Worker",
            "return P.f.f: Worker",
            "return P.g.g: Worker",
            "return P.h.h: mod.Worker",
            "return P.i.i: Worker",
            "return P.j.j: Worker",
            "return P.k.k: list",
        ]
    );
}

#[test]
fn none_any_unions_of_several_types_and_init_have_no_return_fact() {
    let source = src(&[
        "class P:",
        "    def __init__(self) -> P: ...",
        "    def a(self) -> None: ...",
        "    def b(self) -> Any: ...",
        "    def c(self) -> A | B: ...",
        "    def d(self): ...",
    ]);
    assert_eq!(shown(&source, Return), NONE);
}

#[test]
fn self_and_classmethods_returning_cls_mean_the_receivers_own_type() {
    let source = src(&[
        "class P:",
        "    def a(self) -> Self: ...",
        "    def b(self):",
        "        return self",
        "    @classmethod",
        "    def make(cls):",
        "        return cls(1)",
    ]);
    assert_eq!(
        shown(&source, Return),
        [
            "return P.a.a: this",
            "return P.b.b: this",
            "return P.make.make: this"
        ]
    );
}

#[test]
fn without_an_annotation_the_first_evident_return_gives_the_type_not_of_nested_functions() {
    let source = src(&[
        "class P:",
        "    def a(self):",
        "        return Widget()",
        "    def b(self):",
        "        return self.queue",
        "    def c(self):",
        "        def inner():",
        "            return Other()",
        "        return None",
        "    def d(self):",
        "        if x:",
        "            return",
        "        return mod.make(1)",
        "    def e(self):",
        "        return 1 + 2",
    ]);
    assert_eq!(
        shown(&source, Return),
        [
            "return P.a.a: Widget",
            "return P.b.b: = this.queue",
            "return P.c.inner.inner: Other",
            "return P.d.d: = mod.make()",
        ]
    );
}

#[test]
fn module_functions() {
    let source = src(&[
        "def make() -> Queue: ...",
        "async def amake() -> Optional[Queue]: ...",
    ]);
    assert_eq!(
        shown(&source, Return),
        ["return make.make: Queue", "return amake.amake: Queue"]
    );
}

// ─── Python type facts: fields ──────────────────────────────────────────────────────────────────

#[test]
fn class_level_fields_annotated_dataclass_and_initialised() {
    let source = src(&[
        "@dataclass",
        "class Job:",
        "    id: str",
        "    queue: 'Queue'",
        "    tags: list[str] = field(default_factory=list)",
        "    pool = WorkerPool()",
        "    limit = 3",
        "    unknown = compute",
    ]);
    assert_eq!(
        shown(&source, Field),
        [
            "field Job.id: str",
            "field Job.queue: Queue",
            "field Job.tags: list",
            "field Job.pool: WorkerPool",
            "field Job.limit: int",
            "field Job.unknown: = compute",
        ]
    );
}

#[test]
fn annotated_self_fields_constructed_ones_and_typed_parameters_in_methods() {
    let source = src(&[
        "class Runner:",
        "    def __init__(self, queue: Queue, pool: Optional[WorkerPool], cfg, n=3) -> None:",
        "        self.stats: RunnerStats = RunnerStats()",
        "        self.queue = queue",
        "        self.pool = pool",
        "        self.cfg = cfg",
        "        self.n = n",
        "        self.buf = Buffer()",
        "        self.helper = self.make()",
        "        self.me = self",
        "        self.items = []",
        "        self.cache = cache_factory(cfg)",
        "        self.other = pool.lease()",
        "        self.nothing = None",
        "        self.q, self.r = 1, 2",
    ]);
    assert_eq!(
        shown(&source, Field),
        [
            "field Runner.stats: RunnerStats",
            "field Runner.queue: Queue",
            "field Runner.pool: WorkerPool",
            "field Runner.n: int",
            "field Runner.buf: Buffer",
            "field Runner.helper: = this.make()",
            "field Runner.me: this",
            "field Runner.items: list",
            "field Runner.cache: = cache_factory()",
        ]
    );
}

#[test]
fn fields_are_also_learned_from_other_methods_and_from_nested_functions_of_a_method() {
    let source = src(&[
        "class Test:",
        "    def setUp(self):",
        "        self.queue = Queue()",
        "    def start(self):",
        "        def cb():",
        "            self.task = make_task()",
    ]);
    assert_eq!(
        shown(&source, Field),
        ["field Test.queue: Queue", "field Test.task: = make_task()"]
    );
}

#[test]
fn a_declared_field_type_wins_over_what_assignments_show() {
    let source = src(&[
        "class A:",
        "    def setUp(self):",
        "        self.queue = OtherQueue()",
        "        self.pool = Pool()",
        "    queue: Queue",
        "    def __init__(self):",
        "        self.pool: Pool2 = make()",
    ]);
    assert_eq!(
        shown(&source, Field),
        ["field A.queue: Queue", "field A.pool: Pool2"]
    );
}

#[test]
fn an_initialiser_that_starts_from_a_parameter_says_nothing_about_the_field() {
    let source = src(&[
        "class A:",
        "    def __init__(self, factory, cfg: Config):",
        "        self.a = factory()",
        "        self.b = cfg.sub",
        "        self.c = cfg",
    ]);
    assert_eq!(shown(&source, Field), ["field A.c: Config"]);
}

#[test]
fn or_and_conditional_initialisers_offer_their_evident_alternative() {
    let source = src(&[
        "class A:",
        "    def __init__(self, queue: Optional[Queue] = None, pool=None, plain=None, flag=False):",
        "        self.queue = queue or Queue()",
        "        self.pool = pool or make_pool()",
        "        self.plain = plain or other",
        "        self.pick = Fast() if flag else Slow()",
        "        self.cfg = queue.cfg or Config()",
    ]);
    assert_eq!(
        shown(&source, Field),
        [
            "field A.queue: Queue", // the typed parameter comes first
            "field A.pool: = make_pool()",
            "field A.pick: Fast",
            "field A.cfg: Config", // the first alternative starts from a parameter: only Config() is left
        ]
    );
}

#[test]
fn static_methods_have_no_receiver_an_assignment_to_self_there_is_not_a_field() {
    let source = src(&[
        "class A:",
        "    @staticmethod",
        "    def f(self):",
        "        self.x = Queue()",
    ]);
    assert_eq!(shown(&source, Field), NONE);
}

// ─── Python type facts: locals and module variables ─────────────────────────────────────────────

#[test]
fn constructed_awaited_aliased_and_literal_locals() {
    let source = src(&[
        "class Runner:",
        "    async def dispatch(self, other):",
        "        worker = await self.pool.lease()",
        "        queue = self.queue",
        "        job = Job(1)",
        "        made = mod.Job.create()",
        "        again = other",
        "        text = 'x'",
        "        items = [1, 2]",
        "        pairs = {}",
        "        flag = True",
        "        me = self",
        "        chained = self.pool.lease().run()",
        "        x = a or b",
        "        y, z = 1, 2",
        "        for i in range(3):",
        "            pass",
        "        with open(p) as f:",
        "            pass",
    ]);
    assert_eq!(
        shown(&source, Local),
        [
            "local Runner.dispatch.worker: = this.pool.lease()",
            "local Runner.dispatch.queue: = this.queue",
            "local Runner.dispatch.job: Job",
            "local Runner.dispatch.made: = mod.Job.create()",
            "local Runner.dispatch.again: = other",
            "local Runner.dispatch.text: str",
            "local Runner.dispatch.items: list",
            "local Runner.dispatch.pairs: dict",
            "local Runner.dispatch.flag: bool",
            "local Runner.dispatch.me: this",
            "local Runner.dispatch.chained: = this.pool.lease().run()",
        ]
    );
}

#[test]
fn a_capitalised_callee_is_an_instantiation_other_calls_are_init_calls_for_the_resolver_to_follow()
{
    let source = src(&[
        "import pkg.sub",
        "class A:",
        "    def m(self):",
        "        a = Queue()",
        "        b = mod.Queue()",
        "        c = Outer.Inner()",
        "        d = ValueError('x')",
        "        e = make_queue()",
        "        f = mod.make()",
        "        g = Queue.create()",
        "        h = self.Inner()",
        "        i = Foo().build()",
        "        j = pkg.sub.Thing()",
        "        k = super().Base()",
    ]);
    assert_eq!(
        shown(&source, Local),
        [
            "local A.m.a: Queue",
            "local A.m.b: mod.Queue",
            "local A.m.c: Outer.Inner",
            "local A.m.d: ValueError",
            "local A.m.e: = make_queue()",
            "local A.m.f: = mod.make()",
            "local A.m.g: = Queue.create()",
            "local A.m.h: = this.Inner()", // `this` and call results are not module or class names
            "local A.m.i: = Foo().build()",
            "local A.m.j: = pkg.sub.Thing()", // the root of `import pkg.sub` is one segment "pkg.sub"
            "local A.m.k: = super.Base()",
        ]
    );
}

#[test]
fn annotated_locals_use_the_annotation_even_without_a_value() {
    let source = src(&[
        "def f():",
        "    a: Job = make()",
        "    b: Optional[Job] = None",
        "    c: Job",
        "    d: A | B = A()",
    ]);
    assert_eq!(
        shown(&source, Local),
        [
            "local f.a: Job",
            "local f.b: Job",
            "local f.c: Job",
            "local f.d: A"
        ]
    );
}

#[test]
fn module_variables_have_the_empty_scope_path_locals_of_nested_functions_their_own() {
    let source = src(&[
        "queue = Queue()",
        "conf: Config = load()",
        "def outer():",
        "    a = A()",
        "    def inner():",
        "        b = B()",
    ]);
    let facts = facts_of(&source, Local);
    let rows: Vec<_> = facts
        .iter()
        .map(|f| json!([f.scope_path, f.name]))
        .collect();
    assert_eq!(
        json!(rows),
        json!([
            ["", "queue"],
            ["", "conf"],
            ["outer", "a"],
            ["outer.inner", "b"],
        ])
    );
}

#[test]
fn builtins_called_without_an_import_give_builtin_types_so_a_class_named_alike_is_not_guessed() {
    let source = src(&[
        "def f(xs, p):",
        "    items = list()",
        "    pairs = dict(a=1)",
        "    seen = set()",
        "    ordered = sorted(xs)",
        "    handle = open(p)",
        "    text = str(3)",
        "    mine = mod.list()",
        "    other = custom()",
    ]);
    assert_eq!(
        shown(&source, Local),
        [
            "local f.items: list",
            "local f.pairs: dict",
            "local f.seen: set",
            "local f.ordered: list",
            "local f.handle: TextIOWrapper",
            "local f.text: str",
            "local f.mine: = mod.list()",
            "local f.other: = custom()",
        ]
    );
}

#[test]
fn or_and_conditional_values_take_the_first_evident_alternative_two_aliases_say_nothing() {
    let source = src(&[
        "def f(a, c):",
        "    x = a or B()",
        "    y = A() if c else B()",
        "    z = a or c",
        "    w = (await a.get()) or Q()",
    ]);
    assert_eq!(
        shown(&source, Local),
        ["local f.x: B", "local f.y: A", "local f.w: = a.get()"]
    );
}

#[test]
fn identical_facts_are_emitted_once() {
    let source = src(&["def f():", "    x = A()", "    x = A()", "    x = B()"]);
    assert_eq!(shown(&source, Local), ["local f.x: A", "local f.x: B"]);
}

#[test]
fn class_level_statements_are_fields_never_locals() {
    let source = src(&[
        "class A:",
        "    x = B()",
        "    def m(self):",
        "        y = C()",
    ]);
    let all: Vec<String> = all_facts_of(&source).iter().map(show).collect();
    assert_eq!(all, ["local A.m.y: C", "field A.x: B"]);
}

// ─── Python type facts drive the heuristic resolver ───

fn driving_files() -> Vec<(&'static str, String)> {
    vec![
        (
            "pool.py",
            src(&[
                "class Worker:",
                "    async def run(self, job) -> None: ...",
                "class WorkerPool:",
                "    async def lease(self) -> Worker: ...",
                "    def maybe(self) -> Optional[Worker]: ...",
                "    def later(self) -> Awaitable[Worker]: ...",
                "    def workers(self) -> Iterator[Worker]: ...",
                "class Queue:",
                "    async def pop(self) -> 'Job | None': ...",
                "    def push(self, job) -> Self: ...",
                "    @classmethod",
                "    def make(cls):",
                "        return cls()",
                "class Cache: ...",
                "class Registry:",
                "    def get_cache(self):",
                "        return Cache()",
            ]),
        ),
        (
            "run.py",
            src(&[
                "from pool import Queue, WorkerPool, Worker, Registry", // 1
                "",                                                     // 2
                "class Runner:",                                        // 3
                "    queue: Queue",                                     // 4
                "    def __init__(self, pool: WorkerPool, reg: Registry) -> None:", // 5
                "        self.pool = pool",                             // 6
                "        self.fresh = Queue()",                         // 7
                "        self.reg = reg",                               // 8
                "",                                                     // 9
                "    async def go(self, other: Worker):",               // 10
                "        w = await self.pool.lease()",                  // 11
                "        await w.run(1)",                               // 12
                "        self.pool.maybe().run(2)",                     // 13
                "        self.pool.later().run(3)",                     // 14
                "        self.fresh.push(1).push(2)",                   // 15
                "        self.queue.push(3)",                           // 16
                "        other.run(4)",                                 // 17
                "        q = Queue.make()",                             // 18
                "        q.push(5)",                                    // 19
                "        c = self.reg.get_cache()",                     // 20
                "        c.missing()",                                  // 21
            ]),
        ),
    ]
}

#[test]
fn resolves_calls_through_parameter_field_local_and_return_types() {
    let index = index_files(&driving_files());
    let calls = |to: &str| -> Vec<i64> {
        index
            .refs
            .iter()
            .filter(|r| r.from == "run.py#Runner.go" && r.to == to && r.kind.as_str() == "call")
            .map(|r| r.site.start_line)
            .collect()
    };
    assert_eq!(calls("pool.py#WorkerPool.lease"), [11]);
    assert_eq!(calls("pool.py#Worker.run"), [12, 13, 14, 17]);
    assert_eq!(calls("pool.py#WorkerPool.maybe"), [13]);
    assert_eq!(calls("pool.py#WorkerPool.later"), [14]);
    assert_eq!(calls("pool.py#Queue.push"), [15, 15, 16, 19]); // push(1).push(2) is Self-typed
    assert_eq!(calls("pool.py#Queue.make"), [18]);
    assert_eq!(calls("pool.py#Registry.get_cache"), [20]);
}

#[test]
fn self_queue_queue_or_queue_types_the_field_and_a_builtin_typed_local_is_not_guessed_from_its_name(
) {
    let index = index_files(&[
        (
            "q.py",
            src(&[
                "class Queue:",
                "    def pop(self): ...",
                "class Stack:",
                "    def append(self, x): ...",
            ]),
        ),
        (
            "use.py",
            src(&[
                "from q import Queue, Stack",
                "class Runner:",
                "    def __init__(self, queue: Queue | None = None):",
                "        self.queue = queue or Queue()",
                "    def go(self):",
                "        self.queue.pop()",
                "        stack = list()",
                "        stack.append(1)",
            ]),
        ),
    ]);
    assert!(index.has_ref("use.py#Runner.go", "q.py#Queue.pop", Some("call")));
    // without the builtin type, `stack.append` would be guessed to be `Stack.append`
    assert!(!index.has_ref("use.py#Runner.go", "q.py#Stack.append", Some("call")));
}

#[test]
fn a_dataclass_style_field_and_an_unannotated_self_x_param_both_give_the_receivers_type() {
    let index = index_files(&driving_files());
    assert!(index.has_ref("run.py#Runner.go", "pool.py#Queue.push", Some("call")));
}
