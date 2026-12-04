/**
 * The parity cases. A case is a sequence of steps run in a fresh copy of one corpus (corpora.mjs).
 *
 * A step is one of:
 *   ok(...argv)    a command that the oracle must end with exit code 0
 *   no(...argv)    ... with exit code 1 (rejected or failed)
 *   bad(...argv)   ... with exit code 2 (usage error)
 *   either(...argv) a command whose exit code the case does not name (a repository that moves on)
 *   { ...ok(...), stdin, env, cwd, capture }   the same with input, extra environment, another working
 *                  folder (relative to the sandbox), or a value kept for a later step as ${name}
 *   { ...ok(...), timing: /regex/ }   the part of stdout that matches is decided by timing in the oracle
 *                  itself and is not compared. Say next to it what you saw. The run reports the count.
 *   a function     an action of the harness (edit a file, commit): the same on both sides, not compared
 *   serve(argv, during, stop)   a server command: start it, run the steps in `during`, stop it
 *   get(path) / send(method, path, body)   an HTTP request to the running server
 *
 * A case may also name `toolFiles: /regex/`: files that a third-party tool the case runs writes below the
 * sandbox (a compile cache, a build cache). They are left out of the comparison and counted on the case line.
 *
 * The working folder of a step is the repository. Patches are at ../patches, and a command writes its
 * output files to ../out, outside the repository, as the CLI asks.
 *
 * The sections follow skill/code-explainer/reference/cli.md.
 */
import { existsSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { commitAll, edit, git, write } from "./corpora.mjs";

const ok = (...argv) => ({ argv, exit: 0 });
const no = (...argv) => ({ argv, exit: 1 });
const bad = (...argv) => ({ argv, exit: 2 });
const either = (...argv) => ({ argv }); // for a repository that moves: no exit code is named
const json = (step) => ({ ...step, argv: [...step.argv, "--json"] });

const serve = (argv, during, stop) => ({ serve: argv, during, stop });
const get = (path, headers) => ({ http: { path, headers } });
const send = (method, path, body, headers = { "content-type": "application/json" }) => ({
  http: { method, path, headers, body: typeof body === "string" ? body : JSON.stringify(body) },
});

const INDEX = ok("index", "--precise", "off");
const cases = [];
const add = (name, corpus, steps, extra = {}) => cases.push({ name, corpus, steps, ...extra });

// Actions between steps. Each gets { root, repo, vars, last, records }.
const writeRepo = (path, text) =>
  Object.assign(({ repo }) => write(repo, path, text), { label: `write ${path}` });
const writeOut = (path, text) =>
  Object.assign(
    ({ root }) =>
      write(root, `out/${path}`, typeof text === "string" ? text : JSON.stringify(text, null, 2)),
    {
      label: `write ../out/${path}`,
    },
  );
const editRepo =
  (path, from, to) =>
  ({ repo }) =>
    edit(repo, path, from, to);
const removeRepo =
  (path) =>
  ({ repo }) =>
    rmSync(join(repo, path), { recursive: true });
const commit =
  (message, day) =>
  ({ repo }) =>
    commitAll(repo, message, day);

/** Requests of readers, bound to the guide and the code that `xpl ready --json` just reported. */
const feedbackFile =
  (path, requests) =>
  ({ root, last }) => {
    const context = JSON.parse(last.stdout).identity;
    write(
      root,
      `out/${path}`,
      JSON.stringify({
        schema: "code-explainer/feedback@1",
        requests: requests.map((request, i) => {
          const at = `2026-10-04T12:0${i}:00.000Z`;
          return {
            at,
            context,
            outcome: {
              revision: 0,
              status: "pending",
              reason: "Awaiting an explicit revision pass.",
              at,
            },
            ...request,
          };
        }),
      }),
    );
  };
const outcomesFile =
  (path, outcomes) =>
  ({ root, records }) => {
    const ready = records.findLast(
      (record) => record.step.startsWith("ready ") && record.step.endsWith("--json"),
    );
    const context = JSON.parse(ready.stdout).identity;
    write(
      root,
      `out/${path}`,
      JSON.stringify(outcomes.map((outcome) => ({ context, ...outcome }))),
    );
  };

const TS_GUIDE = [
  INDEX,
  ok("new", "demo", "--title", "Job runner"),
  ok("apply", "demo", "../patches/ts-example.patch.json"),
];
const TS_READY = [...TS_GUIDE, ok("apply", "demo", "../patches/ts-complete.patch.json")];
const DISPATCH = "src/runner.ts#Runner.dispatch";

// ---------------------------------------------------------------------------------------------------
// The command line itself: help, version, usage errors, the global options
// ---------------------------------------------------------------------------------------------------
const COMMANDS = [
  "index", "outline", "show", "refs", "search", "guides", "start", "update", "live", "new", "apply",
  "validate", "anchors", "resolve", "status", "feedback", "revise", "lint", "ready", "health", "change",
  "pr", "draft", "view", "service", "bundle", "stage", "doctor", "skill", "completion",
]; // prettier-ignore

add("cli/help", "rb", [
  ok("--help"),
  ok("-h"),
  ok("help"),
  bad(), // no command: the usage text, on stderr
  ok("--version"),
  ok("-v"),
  json(ok("--version")),
  json(ok("--help")),
  ...COMMANDS.map((command) => ok(command, "--help")),
  ok("index", "-h"),
  ok("help", "index"),
  json(ok("outline", "--help")),
]);

add("cli/usage-errors", "ts", [
  bad("nosuch"),
  bad("indx"),
  json(bad("nosuch")),
  bad("--bogus"),
  bad("index", "--bogus"),
  bad("outline", "--depth"),
  bad("outline", "--depth", "many"),
  bad("outline", "--depth", "-1"),
  bad("outline", "--limit", "1.5"),
  bad("outline", "unexpected"),
  bad("--root"),
  bad("--index"),
  bad("show"),
  bad("refs"),
  bad("search"),
  bad("new"),
  bad("apply"),
  bad("apply", "demo"),
  bad("feedback"),
  bad("revise"),
  bad("stage"),
  bad("stage", "demo"),
  bad("bundle", "jobrunner"),
  bad("start"),
  bad("start", "first"),
  bad("update"),
  bad("completion"),
  bad("skill"),
  bad("draft"),
  bad("pr"),
  bad("service"),
  bad("index", "--precise", "sometimes"),
  json(bad("index", "--precise", "sometimes")),
  bad("show", "a", "b"),
  bad("guides", "extra"),
  bad("health", "extra"),
  bad("index", "--json", "--json", "--no-such"),
]);

add("cli/no-index", "ts", [
  no("outline"),
  json(no("outline")),
  no("show", DISPATCH),
  no("refs", DISPATCH),
  no("search", "retry"),
  no("health"),
  json(no("health")),
  no("new", "demo"),
  no("validate", "jobrunner"),
  no("status", "jobrunner"),
  no("status", "--all"),
  no("anchors", "jobrunner"),
  no("resolve", "jobrunner"),
  no("lint", "jobrunner"),
  no("ready", "jobrunner"),
  no("draft", "repo", "jobrunner"),
  no("change", "jobrunner", "HEAD..HEAD"),
  no("bundle", "jobrunner", "-o", "../out/x.html"),
  no("stage", "jobrunner", "--dir", "../out/staged"),
  no("feedback", "jobrunner"),
  ok("guides"),
  no("apply", "jobrunner", "../patches/ts-complete.patch.json"),
  no("outline", "--index", "../out/missing-index.json"),
  no("outline", "--index", "../patches/cut-off.patch"),
  no("outline", "--index", "../patches/not-object.json"),
]);

add("cli/root-and-index-options", "ts", [
  { ...ok("index", "--precise", "off", "--root", "../repo"), cwd: "out" },
  { ...ok("outline", "--depth", "1", "--root", "../repo"), cwd: "out" },
  { ...ok("--root", "../repo", "outline", "--depth", "1"), cwd: "out" },
  { ...ok("new", "elsewhere", "--root", "../repo"), cwd: "out" },
  { ...ok("guides", "--root", "../repo"), cwd: "out" },
  { ...ok("draft", "map", "elsewhere", "-o", "map.json", "--root", "../repo"), cwd: "out" },
  { ...ok("apply", "elsewhere", "map.json", "--root", "../repo"), cwd: "out" },
  {
    ...ok("bundle", "elsewhere", "-o", "elsewhere.html", "--draft", "--root", "../repo"),
    cwd: "out",
  },
  { ...bad("outline", "--root", "../nowhere"), cwd: "out" },
  { ...no("outline"), cwd: "out" },
  { ...no("outline", "--depth", "1"), cwd: "repo/src" }, // the root is the working folder, not the git top
  { ...ok("outline", "--depth", "1", "--root", ".."), cwd: "repo/src" },
  { ...ok("show", "src/runner.ts#Runner.stop", "--root", ".."), cwd: "repo/src" },
  { ...no("show", "runner.ts#Runner.stop", "--root", ".."), cwd: "repo/src" }, // ids are relative to the root
  ({ repo }) => {
    const name = git(repo, ["rev-parse", "--short", "HEAD"]);
    writeFileSync(
      join(repo, "../out/copy-of-index.json"),
      readFileSync(join(repo, `.explainer/index-${name}.json`)),
    );
  },
  ok("outline", "--depth", "1", "--index", "../out/copy-of-index.json"),
  ok("validate", "jobrunner", "--index", "../out/copy-of-index.json", "--lenient"),
]);

// ---------------------------------------------------------------------------------------------------
// xpl index
// ---------------------------------------------------------------------------------------------------
for (const corpus of ["ts", "py", "go", "java", "rs", "rb", "php", "edge"])
  add(`index/${corpus}`, corpus, [
    INDEX, // cold: writes the index and the extraction cache
    INDEX, // again: every fact comes from the cache
    json(INDEX),
    ok("index", "--precise", "off", "--verbose"),
    ok("index", "--precise", "off", "--no-cache"),
    ok("index", "--precise", "off", "--no-cache", "--verbose", "--json"),
    ok("outline", "--limit", "0", "--depth", "9", "--keys"),
    json(ok("outline", "--depth", "9", "--keys")),
    ok("health"),
  ]);

add("index/options-and-errors", "ts", [
  ok("index", "--precise", "off", "--commit", "pinned-1"),
  json(ok("index", "--precise", "off", "--commit", "pinned-2")),
  ok("outline", "--depth", "1"),
  ok("outline", "--depth", "1", "--index", ".explainer/index-pinned-1.json"),
  no("index", "--precise", "require"),
  json(no("index", "--precise", "require")),
  ok("index", "--precise", "auto"),
  json(ok("index")),
  no("index", "--precise", "off", "--scip", "../out/index.scip"),
  no("index", "--scip", "../out/missing.scip"),
  no("index", "--scip", "../patches/cut-off.patch"),
  no("index", "--scip", "../patches/not-object.json", "--precise", "require"),
  bad("index", "--commit"),
  bad("index", "extra"),
]);

add("index/working-tree-states", "ts", [
  INDEX, // a clean tree: the commit id is the short HEAD
  editRepo("src/queue.ts", "this.acked += 1;", "this.acked += 1; // counted"),
  ok("outline", "--depth", "1"), // warns: the index does not match the working tree
  { ...ok("outline", "--depth", "1"), env: { XPL_SKIP_STALE_CHECK: "1" } },
  json(ok("outline", "--depth", "1")),
  ok("show", "src/queue.ts#Queue.ack"),
  ok("search", "counted"),
  INDEX, // a dirty tree: the commit id is wt-<hash>
  ok("outline", "--depth", "1"),
  writeRepo("src/added.ts", "export function added(): number {\n  return 1;\n}\n"),
  removeRepo("src/metrics.ts"),
  ok("outline", "--depth", "1"), // 1 added, 1 removed
  INDEX,
  commit("second", 2),
  INDEX, // clean again, at the new HEAD
  ok("guides"),
  ok("status", "--all"),
]);

add("index/outside-git", "ts", [
  removeRepo(".git"),
  writeRepo("node_modules/dep/index.js", "module.exports = 1;\n"),
  writeRepo("dist/built.js", "export const built = 1;\n"),
  writeRepo(".hidden/secret.ts", "export const hidden = 1;\n"),
  INDEX,
  json(INDEX),
  ok("outline", "--depth", "1"),
  ok("new", "nogit"),
  no("change", "nogit", "HEAD~1..HEAD"),
  ok("live", "--once", "--precise", "off"),
]);

add("index/ignored-and-generated-files", "edge", [
  INDEX,
  ok("search", "hiddenFromGit"),
  no("show", "ignored/hidden.ts"),
  no("show", "link-to-file.ts"),
  no("show", "assets/blob.bin"),
  no("show", "package-lock.json"),
  writeRepo("notes.secret", "ignored by the corpus .gitignore\n"),
  writeRepo("untracked.ts", "export const untracked = 1;\n"),
  writeRepo("big.min.js", `var a=${"1+".repeat(40000)}1;\n`),
  writeRepo(
    "export.html",
    '<!doctype html><script id="xpl-data" type="application/json">{}</script>\n',
  ),
  INDEX,
  json(INDEX),
  ok("outline", "--depth", "1"),
]);

// ---------------------------------------------------------------------------------------------------
// xpl outline, show, refs, search
// ---------------------------------------------------------------------------------------------------
add("outline/ts", "ts", [
  INDEX,
  ok("outline"),
  ok("outline", "--depth", "1"),
  ok("outline", "--depth", "0"),
  ok("outline", "--depth", "3"),
  ok("outline", "--under", "dir:src"),
  ok("outline", "--under", "src"),
  ok("outline", "--under", "file:src/runner.ts", "--kind", "method"),
  ok("outline", "--under", "src/runner.ts#Runner"),
  ok("outline", "--under", "file:test/retry.test.ts", "--kind", "function"),
  ok("outline", "--under", "file:config/default.yaml", "--keys"),
  ok("outline", "--under", "file:config/default.yaml"),
  ok("outline", "--kind", "class,interface"),
  ok("outline", "--kind", "class", "--kind", "type"),
  ok("outline", "--kind", "field"),
  ok("outline", "--kind", "key", "--keys"),
  bad("outline", "--kind", "gadget"),
  ok("outline", "--limit", "5"),
  ok("outline", "--limit", "0", "--depth", "4"),
  json(ok("outline")),
  json(ok("outline", "--under", "file:src/runner.ts", "--depth", "3")),
  no("outline", "--under", "src/nope.ts"),
  no("outline", "--under", "sym:src/runner.ts#Runner.dispach"),
  json(no("outline", "--under", "dir:srcc")),
]);

add("show/ts", "ts", [
  INDEX,
  ok("show", DISPATCH),
  ok("show", DISPATCH, "--refs"),
  ok("show", `sym:${DISPATCH}`, "--context", "3"),
  ok("show", DISPATCH, "--lines", "60-70"),
  ok("show", DISPATCH, "--max-lines", "5"),
  ok("show", DISPATCH, "--max-lines", "0"),
  json(ok("show", DISPATCH, "--refs")),
  ok("show", "sym:src/queue.ts#Queue"),
  ok("show", "src/queue.ts#Queue", "--refs"),
  ok("show", "file:src/worker.ts"),
  ok("show", "src/worker.ts", "--refs"),
  ok("show", "dir:src"),
  ok("show", "repo"),
  ok("show", "config/default.yaml#retry"),
  ok("show", "config/default.yaml#retry.maxRetries", "--refs"),
  ok("show", "package.json"),
  ok("show", "README.md", "--lines", "1-5"),
  ok("show", "src/runner.ts#backoffDelay", "--context", "50"),
  ok("show", "test/retry.test.ts#runOne", "--refs"),
  no("show", "src/runner.ts#Runner.dispach"),
  json(no("show", "src/runner.ts#Runner.dispach")),
  no("show", "src/nope.ts"),
  no("show", "sym:nope"),
  bad("show", DISPATCH, "--lines", "9-2"),
  bad("show", DISPATCH, "--lines", "abc"),
  no("show", DISPATCH, "--lines", "1-5"),
  bad("show", DISPATCH, "--context", "x"),
  no("show", "--at", "base", "src/runner.ts"),
  bad("show", "--at", "head", "src/runner.ts"),
  bad("show", "--at", "base"),
]);

add("refs/ts", "ts", [
  INDEX,
  ok("refs", DISPATCH),
  ok("refs", DISPATCH, "--out", "--depth", "2", "--kind", "call", "--max-children", "4"),
  ok("refs", DISPATCH, "--out", "--depth", "3", "--kind", "call", "--max-children", "0"),
  ok("refs", "src/queue.ts#Queue.requeue", "--in"),
  ok("refs", "src/queue.ts#Queue.requeue", "--in", "--tests"),
  ok("refs", "src/config.ts#RunnerConfig.retry", "--in", "--kind", "read"),
  ok("refs", "file:src/runner.ts", "--in", "--depth", "3", "--kind", "call"),
  ok("refs", "file:src/runner.ts", "--out"),
  ok("refs", "dir:src", "--in"),
  ok("refs", "dir:test", "--out", "--kind", "import,type-ref"),
  ok("refs", "src/queue.ts#Job", "--in", "--limit", "5"),
  ok("refs", "src/queue.ts#Job", "--in", "--limit", "0", "--kind", "type-ref"),
  ok("refs", "src/queue.ts#Queue", "--in", "--kind", "extends"),
  ok("refs", "test/retry.test.ts#RecordingQueue.requeue", "--in"),
  ok("refs", "src/main.ts#main", "--depth", "4", "--kind", "call"),
  json(ok("refs", DISPATCH, "--depth", "2", "--kind", "call")),
  json(ok("refs", "src/queue.ts#Queue.requeue", "--in")),
  bad("refs", DISPATCH, "--kind", "telepathy"),
  ok("refs", DISPATCH, "--in", "--out"),
  bad("refs", DISPATCH, "--depth", "zero"),
  no("refs", "src/runner.ts#Runner.dispach"),
  no("refs", "nope"),
]);

add("search/ts", "ts", [
  INDEX,
  ok("search", "job.completed"),
  ok("search", "retry", "-i", "--code", "--under", "src/", "--limit", "3"),
  ok("search", "retry", "--ignore-case"),
  ok("search", "Retry"),
  ok("search", "requeue\\(|ack\\(", "--regex"),
  ok("search", "^import .* from", "--regex", "--limit", "0"),
  ok("search", "maxRetries", "--under", "test/**"),
  ok("search", "maxRetries", "--under", "sym:src/runner.ts#Runner"),
  ok("search", "maxRetries", "--under", "dir:config,dir:test"),
  ok("search", "maxRetries", "--under", "config", "--under", "src/*.ts"),
  ok("search", "e", "--limit", "1"),
  ok("search", "zzz-not-there"),
  json(ok("search", "job.completed")),
  json(ok("search", "zzz-not-there")),
  bad("search", "(", "--regex"), // the message quotes the regex engine
  no("search", "retry", "--under", "nowhere/"),
  bad("search", "retry", "--limit", "few"),
  ok("search", "--", "-i"),
]);

const LANGUAGES = {
  py: {
    symbol: "jobrunner/runner.py#Runner.dispatch",
    callee: "jobrunner/queue.py#Queue.requeue",
    file: "jobrunner/worker.py",
    word: "dead_letter",
  },
  go: {
    symbol: "internal/runner/runner.go#Runner.Dispatch",
    callee: "internal/queue/queue.go#Queue.Requeue",
    file: "internal/worker/pool.go",
    word: "DeadLetter",
  },
  java: {
    symbol: "src/main/java/jobrunner/Runner.java#Runner",
    callee: "src/main/java/jobrunner/Config.java#Config.number",
    file: "src/main/java/jobrunner/Worker.java",
    word: "Handler",
  },
  rs: {
    symbol: "src/queue.rs#JobQueue",
    callee: "src/queue.rs#JobQueue.requeue",
    file: "src/runner.rs",
    word: "dead_letter",
    declarationsOnly: true,
  },
  rb: {
    symbol: "lib/jobrunner/runner.rb#Jobrunner.Runner.drain",
    callee: "lib/jobrunner/queue.rb#Jobrunner.Queue.pop",
    file: "lib/jobrunner.rb",
    word: "drain",
    declarationsOnly: true,
  },
  php: {
    symbol: "src/Jobrunner/Runner.php#Jobrunner.Runner.drain",
    callee: "src/Jobrunner/Queue.php#Jobrunner.Queue.pop",
    file: "src/Jobrunner/Job.php",
    word: "drain",
    declarationsOnly: true,
  },
};
for (const [corpus, names] of Object.entries(LANGUAGES))
  add(`read/${corpus}`, corpus, [
    INDEX,
    ok("show", names.symbol, "--refs"),
    json(ok("show", names.symbol, "--refs")),
    ok("show", names.callee, "--context", "2"),
    ok("show", names.file),
    ok("refs", names.symbol, "--depth", "2"),
    ok("refs", names.symbol, "--depth", "2", "--kind", "call", "--tests"),
    ok("refs", names.callee, "--in"),
    json(ok("refs", names.callee, "--in", "--depth", "2")),
    ok("refs", `file:${names.file}`, "--in"),
    ok("search", names.word),
    ok("search", names.word, "--code", "-i", "--limit", "2"),
    json(ok("search", names.word)),
    json(ok("health")),
    ok("new", "guide"),
    json(ok("new", "second", "--title", "Second guide")),
  ]);

add("read/go-interfaces", "go", [
  INDEX,
  ok("refs", "internal/runner/runner.go#Runner.Dispatch", "--kind", "call", "--depth", "2"),
  ok(
    "refs",
    "internal/runner/runner.go#Runner.Dispatch",
    "--kind",
    "call",
    "--depth",
    "2",
    "--tests",
  ),
  ok("refs", "internal/queue/queue.go#Queue.Requeue", "--in"),
  ok("refs", "internal/runner/runner.go#JobQueue", "--in"),
  ok("refs", "internal/runner/runner.go#JobQueue.Pop", "--in", "--depth", "2"),
  ok("outline", "--kind", "struct,field", "--under", "dir:internal/queue"),
  ok("outline", "--kind", "interface"),
]);

add("read/edge-text", "edge", [
  INDEX,
  ok("outline", "--under", "file:src/unicode.ts"),
  json(ok("outline", "--under", "file:src/unicode.ts")),
  ok("outline", "--under", "file:src/duplicates.ts", "--depth", "3"),
  ok("outline", "--under", "file:src/deep.ts", "--depth", "30"),
  ok("outline", "--under", "file:src/broken.ts"),
  ok("outline", "--under", "file:src/empty.ts"),
  ok("outline", "--under", "file:src/naïve ünïcode.ts"),
  ok("outline", "--under", "dir:config", "--keys", "--depth", "6"),
  ok("show", "src/unicode.ts#afterEmoji", "--refs"),
  ok("show", "src/unicode.ts#計算", "--refs"),
  ok("show", "src/unicode.ts#Größe.länge", "--refs"),
  ok("show", "src/unicode.ts#rocket", "--refs"),
  json(ok("show", "src/unicode.ts#callAll", "--refs")),
  ok("show", "src/unicode.ts"),
  ok("show", "src/naïve ünïcode.ts#fromOddName", "--refs"),
  ok("show", "src/crlf.ts"),
  ok("show", "src/crlf.ts#crlfFunction", "--refs"),
  json(ok("show", "src/crlf.ts#Windows")),
  ok("show", "src/bom.ts"),
  json(ok("show", "src/bom.ts#afterBom", "--refs")),
  ok("show", "src/tabs.ts#Tabbed.method", "--context", "2"),
  ok("show", "src/empty.ts"),
  ok("show", "src/broken.ts"),
  ok("show", "src/broken.ts#AfterTheError.method", "--refs"),
  ok("show", "src/no-newline.ts"),
  ok("show", "src/no-newline.ts#tail", "--refs"),
  ok("show", "src/cr-only.js"),
  ok("show", "src/whitespace.ts"),
  json(ok("show", "src/whitespace.ts#afterNel", "--refs")),
  ok("show", "src/long-line.js#afterLongLine"),
  ok("show", "src/long-line.js", "--lines", "3-5"),
  ok("show", "src/deep.ts#level0", "--max-lines", "0"),
  ok("show", "src/duplicates.ts#Left.value~2"),
  ok("show", "src/duplicates.ts#Box~2", "--refs"),
  ok("show", "src/duplicates.ts#other.helper", "--refs"),
  ok("show", "src/component.tsx#Item", "--refs"),
  ok("show", "py/latin1.py"),
  ok("show", "py/latin1.py#uses_latin1", "--refs"),
  ok("show", "py/app.py#make", "--refs"),
  ok("show", "go/main.go#Größe.Name", "--refs"),
  ok("show", "java/src/main/java/edge/App.java#App", "--refs"),
  ok("show", "rs/src/lib.rs"),
  ok("show", "rb/lib/edge.rb"),
  ok("show", "php/src/Edge.php"),
  ok("show", "config/settings.yaml#queue", "--refs"),
  ok("show", "config/data.json"),
  ok("show", "config/app.toml#database.primary"),
  ok("show", "docs/read me.md"),
  ok("refs", "src/unicode.ts#größe", "--in"),
  ok("refs", "src/unicode.ts#callAll", "--depth", "3"),
  json(ok("refs", "src/unicode.ts#callAll", "--depth", "3")),
  ok("refs", "src/cli.ts#run", "--depth", "2", "--kind", "call"),
  ok("refs", "src/shapes.ts#Shape.area", "--in", "--depth", "2"),
  ok("refs", "src/shapes.ts#totalArea", "--depth", "2"),
  ok("refs", "src/shapes.ts#Base", "--in", "--kind", "extends,implements"),
  ok("search", "日本語"),
  ok("search", "😀"),
  json(ok("search", "😀")),
  ok("search", "GRÖSSE", "-i"),
  ok("search", "größe", "-i"),
  ok("search", "Größe"),
  ok("search", "ß|é|名前", "--regex"),
  ok("search", "\\bafter\\w+", "--regex", "--code"),
  ok("search", ".", "--regex", "--under", "src/cr-only.js"),
  ok("search", "return", "--under", "src/whitespace.ts"),
  ok("search", "ve", "--under", "py/latin1.py"),
  ok("search", "table", "--under", "src/long-line.js"),
  ok("search", "\t", "--under", "src/tabs.ts"),
  ok("search", "name", "--under", "config"),
  ok("health"),
  json(ok("health")),
]);

// ---------------------------------------------------------------------------------------------------
// xpl guides, new
// ---------------------------------------------------------------------------------------------------
add("guides-and-new/ts", "ts", [
  ok("guides"),
  json(ok("guides")),
  INDEX,
  ok("new", "demo"),
  no("new", "demo"),
  json(no("new", "demo")),
  ok(
    "new",
    "second",
    "--title",
    "Second guide",
    "--repo",
    "my-repo",
    "--url",
    "https://example.com/acme/repo",
  ),
  json(ok("new", "third", "--url", "https://example.com/acme/repo")),
  ok("new", "with-dash_and.dot"),
  bad("new", "bad/name"),
  bad("new", "../escape"),
  bad("new", ""),
  ok("guides"),
  json(ok("guides")),
  writeRepo(".explainer/broken.explainer.json", "{ not json"),
  writeRepo(".explainer/odd.explainer.json", '{ "schema": "code-explainer@0", "title": 7 }\n'),
  no("guides"),
  json(no("guides")),
  bad("validate"), // several guides: a name is needed
  bad("status"),
  no("validate", "broken"),
  no("validate", "odd"),
  no("status", "broken"),
  ok("status", "odd"),
  ok("status", "--all"),
  json(ok("status", "--all")),
]);

add("guides-and-new/no-guides", "rb", [
  ok("guides"),
  json(ok("guides")),
  INDEX,
  bad("validate"),
  bad("status"),
  bad("lint"),
  no("validate", "missing"),
  json(no("validate", "missing")),
  ok("status", "--all"),
  ok("new", "only"),
  ok("validate"), // one guide: the name may be left out, `using only` goes to stderr
  ok("status"),
  no("ready"),
  ok("anchors"),
  ok("resolve"),
  no("lint"),
]);

// ---------------------------------------------------------------------------------------------------
// xpl apply, validate, anchors, resolve, status
// ---------------------------------------------------------------------------------------------------
add("apply/ts", "ts", [
  INDEX,
  ok("new", "demo"),
  ok("apply", "demo", "../patches/ts-example.patch.json", "--dry-run"),
  json(ok("apply", "demo", "../patches/ts-example.patch.json", "--dry-run")),
  ok("apply", "demo", "../patches/ts-example.patch.json"),
  ok("apply", "demo", "../patches/ts-example.patch.json"), // no changes: the patch matches
  json(ok("apply", "demo", "../patches/ts-example.patch.json")),
  ok("validate", "demo"),
  json(ok("apply", "demo", "../patches/ts-complete.patch.json")),
  { ...ok("apply", "demo", "-"), stdin: '{ "title": "Read from stdin" }' },
  { ...no("apply", "demo", "-"), stdin: "" },
  { ...no("apply", "demo", "-"), stdin: "[]" },
  no("apply", "demo", "../patches/ts-bad.patch.json"),
  json(no("apply", "demo", "../patches/ts-bad.patch.json")),
  no("apply", "demo", "../patches/ts-schema.patch.json"),
  json(no("apply", "demo", "../patches/ts-schema.patch.json")),
  no("apply", "demo", "../patches/cut-off.patch"),
  json(no("apply", "demo", "../patches/cut-off.patch")),
  no("apply", "demo", "../patches/not-object.json"),
  no("apply", "demo", "../patches/missing.json"),
  no("apply", "nobody", "../patches/ts-complete.patch.json"),
  bad("apply", "demo", "../patches/ts-complete.patch.json", "--actor", "robot"),
  no("apply", "demo", "../patches/ts-remove-used.patch.json"),
  ok("apply", "demo", "../patches/ts-remove.patch.json"),
  json(ok("validate", "demo")),
  ok("status", "demo"),
]);

add("apply/user-edits-win", "ts", [
  ...TS_GUIDE,
  ok("apply", "demo", "../patches/ts-user.patch.json", "--actor", "user"),
  json(ok("apply", "demo", "../patches/ts-user.patch.json", "--actor", "user")),
  no("apply", "demo", "../patches/ts-llm-rewrite.patch.json"), // everything is protected
  json(no("apply", "demo", "../patches/ts-llm-rewrite.patch.json")),
  ok("apply", "demo", "../patches/ts-llm-partial.patch.json"), // part is protected
  json(no("apply", "demo", "../patches/ts-llm-partial.patch.json", "--dry-run")), // nothing is left to apply
  ok("apply", "demo", "../patches/ts-llm-rewrite.patch.json", "--actor", "user"),
  ok("status", "demo"),
  json(ok("status", "demo")),
  ok("anchors", "demo"),
  ok("validate", "demo"),
]);

add("apply/patch-format-examples", "ts", [
  INDEX,
  ok("new", "fmt"),
  ...Array.from({ length: 18 }, (_, i) =>
    ok("apply", "fmt", `../patches/format/${String(i + 1).padStart(2, "0")}.json`),
  ),
  ok("validate", "fmt"),
  ok("status", "fmt"),
  json(ok("status", "fmt")),
  ok("status", "fmt", "--view", "view:overview"),
  ok("status", "fmt", "--view", "view:system"),
  ok("status", "fmt", "--view", "view:dispatch"),
  ok("anchors", "fmt"),
  json(ok("anchors", "fmt")),
  no("lint", "fmt"),
  json(no("lint", "fmt")),
  no("ready", "fmt"),
  ok("bundle", "fmt", "-o", "../out/fmt.html", "--draft"),
]);

add("apply/other-languages", "go", [
  INDEX,
  ok("new", "retry"),
  ok("apply", "retry", "../patches/go-retry.patch.json"),
  ok("validate", "retry"),
  ok("anchors", "retry"),
  ok("status", "retry"),
  ok("lint", "retry", "--warn-only"),
  json(ok("ready", "retry")),
  ok("bundle", "retry", "-o", "../out/retry.html", "--draft"),
]);

add("apply/python-example", "py", [
  INDEX,
  ok("new", "overview"),
  ok("apply", "overview", "../patches/py-overview.patch.json"),
  ok("validate", "overview"),
  ok("anchors", "overview", "--full"),
  json(ok("status", "overview")),
  ok("bundle", "overview", "-o", "../out/overview.html", "--draft", "--files", "all"),
]);

add("apply/edge-unicode", "edge", [
  INDEX,
  ok("new", "u"),
  ok("apply", "u", "../patches/edge-unicode.patch.json"),
  ok("validate", "u"),
  ok("anchors", "u"),
  json(ok("anchors", "u")),
  ok("anchors", "u", "concept:columns", "--max-lines", "1"),
  ok("status", "u"),
  no("lint", "u"),
  json(no("ready", "u")),
  ok("guides"),
  ok("bundle", "u", "-o", "../out/u.html", "--draft"),
  ok(
    "bundle",
    "u",
    "-o",
    "../out/u-all.html",
    "--draft",
    "--files",
    "all",
    "--embed-index",
    "full",
  ),
]);

add("validate/committed-guides", "ts", [
  INDEX,
  ok("validate", "jobrunner"), // bound to another index: a warning
  json(ok("validate", "jobrunner")),
  ok("validate", "jobrunner", "--lenient"),
  ok("validate"), // one guide
  ok("resolve", "jobrunner"),
  json(ok("resolve", "jobrunner")),
  ok("resolve", "jobrunner", "--write"),
  ok("validate", "jobrunner"),
  ok("status", "jobrunner"),
  json(ok("status", "jobrunner")),
  ok("status", "jobrunner", "--view", "view:overview"),
  ok("status", "jobrunner", "--view", "view:dispatch"),
  json(ok("status", "jobrunner", "--view", "view:overview")),
  no("status", "jobrunner", "--view", "view:nope"),
  ok("status", "--all"),
  json(ok("status", "--all")),
  bad("status", "jobrunner", "--all"),
  bad("status", "--all", "--view", "view:overview"),
  ok("anchors", "jobrunner"),
  ok("anchors", "jobrunner", "--full"),
  ok("anchors", "jobrunner", "--max-lines", "3"),
  json(ok("anchors", "jobrunner")),
  ok("anchors", "jobrunner", "concept:retry-policy", "dispatch:1"),
  ok("anchors", "jobrunner", "tour:intro"),
  ok("anchors", "jobrunner", "tour:intro/t2"),
  ok("anchors", "jobrunner", "view:dispatch"),
  ok("anchors", "jobrunner", "file:src/worker.ts"),
  ok("anchors", "concept:retry-policy"), // one guide: the first id holds a colon
  no("anchors", "jobrunner", "concept:nope"),
  json(no("anchors", "jobrunner", "dispatch:99")),
  no("lint", "jobrunner"),
  no("ready", "jobrunner"),
]);

for (const corpus of ["py", "go"])
  add(`validate/committed-guides-${corpus}`, corpus, [
    INDEX,
    ok("validate", "jobrunner", "--lenient"),
    ok("resolve", "jobrunner", "--write"),
    ok("validate", "jobrunner"),
    ok("status", "jobrunner"),
    json(ok("status", "jobrunner")),
    ok("anchors", "jobrunner"),
    ok("lint", "jobrunner", "--warn-only"),
    json(no("ready", "jobrunner")),
    ok("bundle", "jobrunner", "-o", "../out/jobrunner.html", "--draft"),
  ]);

// A guide whose code changed under it: drifted and missing anchors, broken references, a stale index.
add("resolve/after-the-code-changed", "ts-change", [
  INDEX,
  no("validate", "jobrunner"),
  json(no("validate", "jobrunner")),
  ok("validate", "jobrunner", "--lenient"),
  ok("resolve", "jobrunner"),
  json(ok("resolve", "jobrunner")),
  ok("status", "jobrunner"),
  json(ok("status", "jobrunner")),
  ok("status", "--all"),
  json(ok("status", "--all")),
  ok("anchors", "jobrunner"),
  json(ok("anchors", "jobrunner")),
  ok("anchors", "jobrunner", "edge:job-completed"),
  ok("resolve", "jobrunner", "--write"),
  no("validate", "jobrunner"),
  no("bundle", "jobrunner", "-o", "../out/drifted.html"),
  ok("bundle", "jobrunner", "-o", "../out/drifted-allowed.html", "--allow-drift"),
  ok("bundle", "jobrunner", "-o", "../out/drifted.html", "--draft"),
  json(no("ready", "jobrunner")),
  no("stage", "jobrunner", "--dir", "../out/staged"),
  // Now the tree changes after `xpl index`: the index is stale.
  editRepo("src/queue.ts", "this.acked += 1;", "this.acked += 1; // counted"),
  ok("status", "jobrunner"),
  no("validate", "jobrunner"),
  { ...no("validate", "jobrunner"), env: { XPL_SKIP_STALE_CHECK: "1" } },
  ok("validate", "jobrunner", "--lenient"),
  no("resolve", "jobrunner", "--write"),
  json(no("resolve", "jobrunner", "--write")),
  ok("resolve", "jobrunner", "--write", "--allow-stale"),
  { ...ok("resolve", "jobrunner", "--write"), env: { XPL_SKIP_STALE_CHECK: "1" } },
  ok("bundle", "jobrunner", "-o", "../out/stale.html", "--draft"), // a warning, and the page says so
  no("ready", "jobrunner"),
  ok("draft", "map", "jobrunner"),
  INDEX,
  ok("resolve", "jobrunner", "--write"),
  ok("status", "jobrunner"),
]);

// ---------------------------------------------------------------------------------------------------
// xpl lint, ready
// ---------------------------------------------------------------------------------------------------
const LINT_FIX = {
  nodes: [
    { id: "file:src/worker.ts", summary: "Runs the assigned job with a timeout." },
    { id: "file:src/metrics.ts", summary: "Counts the jobs completed by workers." },
  ],
};
add("lint-and-ready/ts", "ts", [
  ...TS_GUIDE,
  no("lint", "demo"),
  json(no("lint", "demo")),
  ok("lint", "demo", "--warn-only"),
  no("lint", "demo", "--strict"),
  no("ready", "demo"),
  json(no("ready", "demo")),
  no("lint", "demo", "--patch", "../patches/ts-lint-findings.patch.json"),
  json(no("lint", "demo", "--patch", "../patches/ts-lint-findings.patch.json")),
  no("lint", "demo", "--patch", "../patches/ts-lint-findings.patch.json", "--warn-only"), // todo-left
  no("lint", "demo", "--patch", "../patches/ts-bad.patch.json"),
  json(no("lint", "demo", "--patch", "../patches/ts-bad.patch.json")),
  no("lint", "demo", "--patch", "../patches/cut-off.patch"),
  no("lint", "demo", "--patch", "../patches/missing.json"),
  ok("lint", "demo", "--patch", "../patches/ts-complete.patch.json"),
  json(ok("lint", "demo", "--patch", "../patches/ts-complete.patch.json")),
  {
    ...ok("lint", "demo", "--patch", "-"),
    stdin: readFileSync(new URL("./patches/ts-complete.patch.json", import.meta.url), "utf8"),
  },
  ok("apply", "demo", "../patches/ts-lint-findings.patch.json"),
  no("lint", "demo"),
  json(no("lint", "demo")),
  no("lint", "demo", "--warn-only"),
  json(no("ready", "demo")),
  ok("apply", "demo", "../patches/ts-complete.patch.json"),
  { ...ok("apply", "demo", "-"), stdin: JSON.stringify(LINT_FIX) }, // the two boxes the findings patch rewrote
  ok("lint", "demo"),
  ok("ready", "demo"),
  json(ok("ready", "demo")),
  ok("ready", "demo", "--note", "The retry test is left out on purpose."),
  json(ok("ready", "demo", "--note", "The retry test is left out on purpose.")),
  no("ready", "demo", "--require-review"),
  json(no("ready", "demo", "--require-review")),
  no("ready", "nobody"),
]);
// ---------------------------------------------------------------------------------------------------
// xpl health
// ---------------------------------------------------------------------------------------------------
// Key shapes are built from two halves so that no scanner takes this file for a leak.
const AWS_KEY = ["AKIA", "Q3EGT5RL7NB2XW4Y"].join("");
const GITHUB_TOKEN = ["ghp_", "x7Qm2Lk9Vb4Tn8Rw1Zc6Yd3Hs5Jf0PgAeUi2"].join("");
add("health/findings", "ts", [
  writeRepo("src/orphan.ts", `// Nothing imports this file.\nexport const key = "${AWS_KEY}";\n`),
  writeRepo(".env", `API_TOKEN=${GITHUB_TOKEN}\nPORT=3000\n`),
  writeRepo(".env.example", "API_TOKEN=\nPORT=3000\n"),
  writeRepo(
    "src/web.ts",
    `export const NEXT_PUBLIC_SERVICE_ROLE_SECRET = "${GITHUB_TOKEN}";\nconst password = "hV7#kq92LmZx!pT4";\nexport const db = "postgres://admin:s3cr3tPassw0rd@db.example.com/app";\nexport const fine = process.env.PASSWORD ?? "changeme";\nexport { password };\n`,
  ),
  writeRepo("test/keys.test.ts", `export const fake = "${AWS_KEY}";\n`),
  writeRepo("src/huge.ts", `${"export const filler = 1;\n".repeat(1001)}`),
  INDEX,
  ok("health"),
  json(ok("health")),
]);

// ---------------------------------------------------------------------------------------------------
// xpl change, show --at base, draft change, base anchors
// ---------------------------------------------------------------------------------------------------
add("change/ts", "ts-change", [
  INDEX,
  ok("new", "pr", "--title", "The change"),
  no("draft", "change", "pr"),
  no("change", "pr"),
  no("show", "--at", "base", "src/runner.ts"),
  ok("change", "pr", "HEAD~1..HEAD"),
  ok("change", "pr"),
  json(ok("change", "pr")),
  json(ok("change", "pr", "HEAD~1..HEAD")),
  ok("change", "pr", "HEAD~1...HEAD"),
  ok("change", "pr", "HEAD~1"),
  ok("change", "pr", "main~1..main"),
  no("change", "pr", "nosuchrev..HEAD"),
  no("change", "pr", "HEAD..HEAD"),
  no("change", "pr", "HEAD~1..HEAD~1"),
  bad("change", "HEAD~1..HEAD"), // two guides: which one?
  no("change", "nobody", "HEAD~1..HEAD"),
  ok("show", "--at", "base", "src/runner.ts"),
  ok("show", "--at", "base", "src/runner.ts", "--lines", "78-84"),
  ok("show", "--at", "base", "src/legacy.ts"),
  ok("show", "--at", "base", "src/telemetry.ts", "--lines", "1-3"),
  ok("show", "--at", "base", "src/metrics.ts", "--lines", "1-3"),
  ok("show", "--at", "base", "src/runner.ts", "--explainer", "pr"),
  json(ok("show", "--at", "base", "src/main.ts")),
  no("show", "--at", "base", "src/audit.ts"),
  no("show", "--at", "base", "src/queue.ts"),
  no("show", "--at", "base", "src/nope.ts"),
  no("show", "--at", "base", "src/runner.ts", "--explainer", "jobrunner"),
  no("show", "--at", "base", "src/runner.ts", "--lines", "500-600"),
  ok("draft", "change", "pr", "-o", "../out/change.json"),
  json(ok("draft", "change", "pr")),
  ok("draft", "change", "pr", "--audience", "Reviewers", "--question", "What changes for callers?"),
  no("lint", "pr", "--patch", "../out/change.json"),
  ok("apply", "pr", "../out/change.json"),
  ok("apply", "pr", "../patches/ts-base-anchor.patch.json"),
  no("apply", "pr", "../patches/ts-base-anchor-bad.patch.json"),
  ok("validate", "pr"),
  ok("anchors", "pr", "concept:dead-letter-reason"),
  json(ok("anchors", "pr", "concept:dead-letter-reason")),
  ok("anchors", "pr"),
  ok("status", "pr"),
  no("lint", "pr"),
  json(no("ready", "pr")),
  ok("guides"),
  ok("bundle", "pr", "-o", "../out/pr.html", "--draft"),
  json(ok("bundle", "pr", "-o", "../out/pr-boundary.html", "--draft", "--files", "boundary")),
  ok("draft", "map", "pr", "-o", "../out/map.json"),
  ok("draft", "repo", "pr", "-o", "../out/repo.json"),
]);

add("change/worktree", "ts-change", [
  INDEX,
  ok("new", "wip"),
  no("change", "wip", "HEAD", "--worktree"), // no difference
  editRepo("src/queue.ts", "this.acked += 1;", "this.acked += 2;"),
  writeRepo("src/untracked.ts", "export function untracked(): number {\n  return 1;\n}\n"),
  removeRepo("src/audit.ts"),
  no("change", "wip", "HEAD", "--worktree"), // the index is stale
  INDEX,
  ok("resolve", "wip", "--write"),
  ok("change", "wip", "HEAD", "--worktree"),
  json(ok("change", "wip")),
  ok("change", "wip", "HEAD~1", "--worktree"),
  ok("show", "--at", "base", "src/queue.ts", "--lines", "90-100"),
  ok("draft", "change", "wip", "-o", "../out/wip.json"),
  ok("apply", "wip", "../out/wip.json"),
  ok("draft", "map", "wip", "-o", "../out/wip-map.json"),
  ok("bundle", "wip", "-o", "../out/wip.html", "--draft"),
  ok("change", "wip", "--worktree"), // the base recorded before
  bad("change", "wip", "HEAD~1..HEAD", "--worktree"),
]);

for (const corpus of ["py-change", "go-change"])
  add(`change/${corpus.slice(0, 2)}`, corpus, [
    INDEX,
    ok("new", "pr"),
    ok("change", "pr", "HEAD~1..HEAD"),
    json(ok("change", "pr")),
    ok("draft", "change", "pr", "-o", "../out/change.json"),
    ok("apply", "pr", "../out/change.json"),
    ok("validate", "pr"),
    ok("anchors", "pr"),
    ok("status", "pr"),
    ok(
      "show",
      "--at",
      "base",
      corpus === "py-change" ? "jobrunner/runner.py" : "internal/runner/runner.go",
    ),
    ok("resolve", "jobrunner"),
    json(ok("status", "jobrunner")),
    ok("bundle", "pr", "-o", "../out/pr.html", "--draft", "--files", "boundary"),
  ]);

// ---------------------------------------------------------------------------------------------------
// xpl draft
// ---------------------------------------------------------------------------------------------------
add("draft/ts", "ts", [
  INDEX,
  ok("new", "d"),
  ok("draft", "repo", "d"),
  ok("draft", "repo", "d", "-o", "../out/repo.json"),
  json(ok("draft", "repo", "d")),
  ok(
    "draft",
    "repo",
    "d",
    "--audience",
    "New maintainers",
    "--question",
    "How are retries selected?",
  ),
  ok("draft", "map", "d"),
  json(ok("draft", "map", "d", "--out", "../out/map.json")),
  ok("draft", "data", "d"),
  ok("draft", "data", "d", "dir:src"),
  ok("draft", "data", "d", "file:src/queue.ts"),
  json(ok("draft", "data", "d", "sym:src/queue.ts#Job", "-o", "../out/data.json")),
  ok("draft", "path", "d", `sym:${DISPATCH}`),
  ok("draft", "path", "d", DISPATCH, "-o", "../out/path.json"),
  json(ok("draft", "path", "d", "src/main.ts#main")),
  ok("draft", "path", "d", "src/main.ts#main", "src/worker.ts#Worker.run"),
  ok("draft", "path", "d", "src/runner.ts#Runner.start"),
  ok("draft", "class", "d", "test/retry.test.ts#RecordingQueue"),
  no("draft", "class", "d", "src/worker.ts#Handler"),
  no("draft", "class", "d", "src/queue.ts#Queue"),
  no("draft", "states", "d", "src/queue.ts#Job"),
  no("draft", "states", "d", "src/worker.ts#RunResult"),
  no("draft", "path", "d", "src/nope.ts#nope"),
  no("draft", "path", "d", "file:src/runner.ts"),
  no("draft", "data", "d", "dir:nowhere"),
  bad("draft", "path", "d"),
  bad("draft", "class", "d"),
  bad("draft", "bogus", "d"),
  no("draft", "change", "d"),
  no("draft", "repo", "nobody"),
  // The drafts apply as they are, one after the other; later drafts do not reuse ids.
  ok("apply", "d", "../out/repo.json"),
  ok("draft", "repo", "d"),
  ok("apply", "d", "../out/map.json"),
  ok("apply", "d", "../out/path.json"),
  ok("apply", "d", "../out/data.json"),
  ok("draft", "map", "d"),
  ok("draft", "path", "d", DISPATCH),
  ok("validate", "d"),
  ok("status", "d"),
  json(ok("status", "d")),
  no("lint", "d"),
  ok("anchors", "d", "--max-lines", "2"),
  ok("bundle", "d", "-o", "../out/d.html", "--draft"),
]);

for (const [corpus, names] of Object.entries(LANGUAGES))
  add(`draft/${corpus}`, corpus, [
    INDEX,
    ok("new", "d"),
    ok("draft", "repo", "d", "-o", "../out/repo.json"),
    json(ok("draft", "repo", "d")),
    ok("draft", "map", "d", "-o", "../out/map.json"),
    // Rust, Ruby and PHP have declarations only: no data model and no call path to draw.
    (names.declarationsOnly ? no : ok)("draft", "data", "d", "-o", "../out/data.json"),
    (names.declarationsOnly ? no : ok)(
      "draft",
      "path",
      "d",
      names.symbol,
      "-o",
      "../out/path.json",
    ),
    no("draft", "class", "d", names.symbol),
    ok("apply", "d", "../out/repo.json"),
    ok("apply", "d", "../out/map.json"),
    ok("validate", "d"),
    ok("status", "d"),
    ok("bundle", "d", "-o", "../out/d.html", "--draft"),
  ]);

add("draft/class-and-states", "edge", [
  INDEX,
  ok("new", "d"),
  ok("draft", "class", "d", "src/shapes.ts#Base"),
  ok("draft", "class", "d", "src/shapes.ts#Shape", "-o", "../out/shape.json"),
  json(ok("draft", "class", "d", "src/shapes.ts#Square")),
  ok("draft", "class", "d", "py/app.py#Item"),
  no("draft", "class", "d", "java/src/main/java/edge/App.java#App.Shape"),
  ok("draft", "class", "d", "go/main.go#Named"),
  ok("draft", "states", "d", "src/cli.ts#Status"),
  ok("draft", "states", "d", "src/cli.ts#Status", "-o", "../out/status.json"),
  json(ok("draft", "states", "d", "src/cli.ts#Mode")),
  ok("draft", "states", "d", "py/app.py#Farbe"),
  ok("draft", "states", "d", "go/main.go#State"),
  ok("draft", "data", "d"),
  ok("draft", "data", "d", "dir:src", "-o", "../out/data.json"),
  ok("draft", "repo", "d", "-o", "../out/repo.json"),
  ok("draft", "map", "d", "-o", "../out/map.json"),
  ok("draft", "path", "d", "src/cli.ts#run", "-o", "../out/path.json"),
  ok("draft", "path", "d", "src/unicode.ts#callAll"),
  ok("apply", "d", "../out/shape.json"),
  ok("apply", "d", "../out/status.json"),
  ok("apply", "d", "../out/data.json"),
  ok("apply", "d", "../out/repo.json"),
  ok("apply", "d", "../out/map.json"),
  ok("apply", "d", "../out/path.json"),
  ok("validate", "d"),
  ok("status", "d"),
  ok("anchors", "d", "--max-lines", "2"),
  no("lint", "d"),
  ok("bundle", "d", "-o", "../out/d.html", "--draft"),
]);

// ---------------------------------------------------------------------------------------------------
// xpl start, update, live --once
// ---------------------------------------------------------------------------------------------------
add("start/ts", "ts", [
  ok(
    "start",
    "first",
    "--question",
    "How does a failed job get retried?",
    "--audience",
    "maintainers",
    "--precise",
    "off",
  ),
  no(
    "start",
    "first",
    "--question",
    "How does a failed job get retried?",
    "--audience",
    "maintainers",
    "--precise",
    "off",
  ),
  json(
    ok(
      "start",
      "second",
      "--question",
      "Where do metrics come from?",
      "--audience",
      "operators",
      "--precise",
      "off",
    ),
  ),
  ok(
    "start",
    "path",
    "--question",
    "How is a job dispatched?",
    "--audience",
    "maintainers",
    "--entry",
    DISPATCH,
    "--precise",
    "off",
  ),
  json(
    ok(
      "start",
      "path2",
      "--question",
      "How is a job dispatched?",
      "--audience",
      "maintainers",
      "--entry",
      `sym:${DISPATCH}`,
      "--precise",
      "off",
    ),
  ),
  no(
    "start",
    "bad-entry",
    "--question",
    "How?",
    "--audience",
    "anyone",
    "--entry",
    "src/nope.ts#nope",
    "--precise",
    "off",
  ),
  ok(
    "start",
    "common-words",
    "--question",
    "How does it work?",
    "--audience",
    "anyone",
    "--precise",
    "off",
  ),
  bad("start", "no-audience", "--question", "How?"),
  bad("start", "no-question", "--audience", "anyone"),
  ok("guides"),
  ok("validate", "first"),
  ok("status", "path"),
  no("lint", "first"),
]);

for (const corpus of ["py", "go", "java", "rs", "rb", "php", "edge"])
  add(`start/${corpus}`, corpus, [
    ok(
      "start",
      "first",
      "--question",
      "How does a failed job get retried?",
      "--audience",
      "maintainers",
      "--precise",
      "off",
    ),
    ok("validate", "first"),
    ok("status", "first"),
  ]);

add("update/ts", "ts-change", [
  ok("update", "jobrunner", "--since", "HEAD~1", "-o", "../out/map.json", "--precise", "off"),
  json(
    ok("update", "jobrunner", "--since", "HEAD~1", "-o", "../out/map2.json", "--precise", "off"),
  ),
  ok("update", "jobrunner", "--precise", "off"), // the draft goes to a new folder outside the repository
  no("update", "nobody", "--precise", "off"),
  no("update", "jobrunner", "--since", "nosuchrev", "--precise", "off"),
  ok("status", "jobrunner"),
  ok("apply", "jobrunner", "../out/map.json"),
  editRepo("src/queue.ts", "this.acked += 1;", "this.acked += 2;"),
  no("update", "jobrunner", "--since", "HEAD~1", "-o", "../out/map3.json", "--precise", "off"), // uncommitted work
  ok("update", "jobrunner", "-o", "../out/map4.json", "--precise", "off"),
]);

add("live/once", "ts-change", [
  ok("live", "--once", "--precise", "off"),
  json(ok("live", "--once", "--precise", "off")),
  ok("live", "--once", "--precise", "off", "--since", "HEAD~1"),
  ok("status", "live"),
  ok("guides"),
  editRepo("src/queue.ts", "this.acked += 1;", "this.acked += 2;"),
  writeRepo("src/extra.ts", "export function extra(): number {\n  return 1;\n}\n"),
  removeRepo("src/audit.ts"),
  ok("live", "--once", "--precise", "off"),
  json(ok("live", "--once", "--precise", "off")),
  ok("live", "named", "--once", "--precise", "off", "--since", "HEAD"),
  ok("status", "named"),
  no("live", "--once", "--precise", "off", "--since", "nosuchrev"),
  bad("live", "--once", "--backend", "gpt"),
  bad("live", "--once", "--agent-quiet", "soon"),
  no("lint", "live"),
  ok("bundle", "live", "-o", "../out/live.html", "--draft"),
  // The Claude backend: the skill is missing, then the `claude` command is.
  no("live", "--once", "--precise", "off", "--backend", "claude"),
  no("live", "--once", "--precise", "off", "--backend", "claude", "--skill-dir", "../out/none"),
  ok("skill", "install"),
  no("live", "--once", "--precise", "off", "--backend", "claude", "--agent-quiet", "0"),
]);

// ---------------------------------------------------------------------------------------------------
// xpl bundle, stage
// ---------------------------------------------------------------------------------------------------
add("bundle/ts", "ts", [
  ...TS_GUIDE,
  no("bundle", "demo", "-o", "../out/not-ready.html"),
  json(no("bundle", "demo", "-o", "../out/not-ready.html")),
  ok("bundle", "demo", "-o", "../out/draft.html", "--draft"),
  json(ok("bundle", "demo", "-o", "../out/draft2.html", "--draft")),
  ok("apply", "demo", "../patches/ts-complete.patch.json"),
  ok("bundle", "demo", "-o", "../out/demo.html"),
  json(ok("bundle", "demo", "-o", "../out/demo-json.html")),
  ok("bundle", "demo", "--out", "../out/present.html", "--mode", "present"),
  ok("bundle", "demo", "-o", "../out/tour.html", "--tour", "tour:intro"),
  ok("bundle", "demo", "-o", "../out/tour2.html", "--tour", "intro"),
  ok("bundle", "demo", "-o", "../out/all.html", "--files", "all"),
  json(ok("bundle", "demo", "-o", "../out/boundary.html", "--files", "boundary")),
  ok("bundle", "demo", "-o", "../out/boundary1.html", "--files", "boundary", "--boundary-max", "1"),
  ok("bundle", "demo", "-o", "../out/full.html", "--embed-index", "full"),
  ok("bundle", "demo", "-o", "../out/pruned.html", "--files", "all", "--embed-index", "pruned"),
  ok(
    "bundle",
    "demo",
    "-o",
    "../out/note.html",
    "--note",
    "The retry test is left out on purpose.",
  ),
  ok("bundle", "demo", "-o", "relative.html"), // inside the repository: the next index must leave it out
  INDEX,
  ok("bundle", "demo", "-o", "../out/after-export.html"),
  no("bundle", "demo", "-o", "../out/review.html", "--require-review"),
  no("bundle", "demo", "-o", "../out/guides.html", "--include-guides", "jobrunner"),
  ok("bundle", "demo", "-o", "../out/guides.html", "--include-guides", "jobrunner", "--draft"),
  no("bundle", "demo", "-o", "../out/guides2.html", "--include-guides", "nobody"),
  no("bundle", "demo", "-o", "../out/no-tour.html", "--tour", "tour:nope"),
  bad("bundle", "demo", "-o", "../out/mode.html", "--mode", "sideways"),
  bad("bundle", "demo", "-o", "../out/files.html", "--files", "some"),
  bad("bundle", "demo"),
  no("bundle", "nobody", "-o", "../out/nobody.html"),
  ok("bundle", "demo", "-o", "../out/no/such/folder/x.html"), // the folders are made
  {
    ...ok("bundle", "demo", "-o", "../out/stub-viewer.html"),
    env: { XPL_VIEWER_HTML: "../patches/stub-viewer.html" },
  },
  {
    ...no("bundle", "demo", "-o", "../out/no-viewer.html"),
    env: { XPL_VIEWER_HTML: "../patches/missing.html" },
  },
]);

add("stage/ts", "ts", [
  ...TS_READY,
  ok("stage", "demo", "--dir", "../out/staged", "--preview"),
  json(ok("stage", "demo", "--dir", "../out/staged", "--preview")),
  ok("stage", "demo", "--dir", "../out/staged"),
  json(ok("stage", "demo", "--dir", "../out/staged")), // a second version; `current` moves to it
  ok(
    "stage",
    "demo",
    "--dir",
    "../out/staged-all",
    "--files",
    "all",
    "--note",
    "Everything is in.",
  ),
  json(ok("stage", "demo", "--dir", "../out/staged-boundary", "--files", "boundary", "--preview")),
  no("stage", "demo", "--dir", "../out/staged", "--require-review"),
  no("stage", "demo", "--dir", "inside-the-checkout"),
  json(no("stage", "demo", "--dir", "inside-the-checkout")),
  no("stage", "jobrunner", "--dir", "../out/staged"), // not ready
  json(no("stage", "jobrunner", "--dir", "../out/staged", "--preview")),
  no("stage", "nobody", "--dir", "../out/staged"),
  no("stage", "demo", "--dir", "../out/staged", "--pr-result", "../out/missing-result.json"),
  bad("stage", "demo", "--dir", "../out/staged", "--files", "some"),
  no(
    "pr",
    "link",
    "../out/staged",
    "--url",
    "https://previews.example/demo",
    "--visibility",
    "team",
  ),
  editRepo("src/queue.ts", "this.acked += 1;", "this.acked += 2;"),
  no("stage", "demo", "--dir", "../out/staged"), // stale
  { ...no("stage", "demo", "--dir", "../out/staged"), env: { XPL_SKIP_STALE_CHECK: "1" } },
]);

// ---------------------------------------------------------------------------------------------------
// xpl feedback, revise
// ---------------------------------------------------------------------------------------------------
const REQUESTS = [
  {
    id: "correct-runner",
    elementId: "sym:src/runner.ts#Runner.dispatch",
    kind: "correct",
    note: "The summary skips the retry branch.",
    range: { file: "src/runner.ts", fromLine: 72, toLine: 80, side: "head" },
  },
  { id: "expand-queue", elementId: "file:src/queue.ts", kind: "expand" },
  {
    id: "explain-worker",
    elementId: "file:src/worker.ts",
    kind: "explain",
    note: "Does a timeout count as a failed attempt?",
  },
  {
    id: "explain-worker-again",
    elementId: "file:src/worker.ts",
    kind: "explain",
    note: "Does a timeout count as a failed attempt?",
  },
];
const PROPOSAL = [
  {
    id: "correct-runner",
    patch: {
      nodes: [
        {
          id: "sym:src/runner.ts#Runner.dispatch",
          summary: "Leases a worker, runs the job and requeues a failed one.",
        },
      ],
    },
  },
  {
    id: "expand-queue",
    patch: { nodes: [{ id: "file:src/queue.ts", summary: "Keeps jobs until a worker is free." }] },
  },
];

add("feedback/ts", "ts", [
  ...TS_READY,
  ok("feedback", "demo"),
  json(ok("feedback", "demo")),
  ok("feedback", "demo", "--export", "../out/empty.json"),
  json(ok("ready", "demo")),
  feedbackFile("feedback.json", REQUESTS),
  ok("feedback", "demo", "--import", "../out/feedback.json"),
  json(ok("feedback", "demo", "--import", "../out/feedback.json")), // nothing new
  ok("feedback", "demo"),
  json(ok("feedback", "demo")),
  ok("status", "demo"),
  json(ok("status", "demo")),
  outcomesFile("outcomes.json", [
    { id: "explain-worker", status: "unresolved", reason: "Run failed; retry available." },
    { id: "expand-queue", status: "rejected", reason: "The summary is enough." },
  ]),
  ok("feedback", "demo", "--outcomes", "../out/outcomes.json"),
  json(ok("feedback", "demo", "--outcomes", "../out/outcomes.json")),
  ok("feedback", "demo", "--export", "../out/export.json"),
  json(ok("feedback", "demo", "--export", "../out/export2.json")),
  ok("feedback", "demo", "--import", "../out/export.json"),
  writeOut("no-outcome.json", {
    schema: "code-explainer/feedback@1",
    requests: [
      {
        id: "r2",
        elementId: "file:src/runner.ts",
        kind: "explain",
        at: "2026-10-04T12:00:00.000Z",
        context: null,
      },
    ],
  }),
  no("feedback", "demo", "--import", "../out/no-outcome.json"),
  writeOut("broken.json", { schema: "code-explainer/feedback@1", requests: [{ id: "broken" }] }),
  no("feedback", "demo", "--import", "../out/broken.json"),
  json(no("feedback", "demo", "--import", "../out/broken.json")),
  writeOut("wrong-schema.json", { schema: "something-else@9", requests: [] }),
  no("feedback", "demo", "--import", "../out/wrong-schema.json"),
  no("feedback", "demo", "--import", "../patches/cut-off.patch"),
  no("feedback", "demo", "--import", "../out/missing.json"),
  writeOut("bad-outcomes.json", [{ id: "nope", context: null, status: "done", reason: "" }]),
  no("feedback", "demo", "--outcomes", "../out/bad-outcomes.json"),
  no("feedback", "demo", "--import", "../out/feedback.json", "--export", "../out/x.json"),
  no("feedback", "nobody"),
  // The code changes: the stored requests are outdated, never rebound.
  editRepo(
    "src/runner.ts",
    "this.stats.deadLettered += 1;",
    "this.stats.deadLettered += 1; // counted",
  ),
  INDEX,
  ok("feedback", "demo"),
  json(ok("feedback", "demo", "--import", "../out/feedback.json")),
]);

add("revise/ts", "ts", [
  ...TS_READY,
  {
    ...ok("apply", "demo", "-", "--actor", "user"),
    stdin: JSON.stringify({
      nodes: [{ id: "sym:src/runner.ts#Runner.dispatch", label: "My dispatch label" }],
    }),
  },
  json(ok("ready", "demo")),
  feedbackFile("feedback.json", REQUESTS.slice(0, 3)),
  ok("feedback", "demo", "--import", "../out/feedback.json"),
  no("revise", "demo"),
  no("revise", "demo", "--select", "nope"),
  no("revise", "demo", "--run", "nope"),
  no("revise", "nobody", "--select", "correct-runner"),
  {
    ...json(
      ok(
        "revise",
        "demo",
        "--select",
        "correct-runner,expand-queue",
        "--include",
        "file:src/worker.ts",
      ),
    ),
    capture: { run: (record) => JSON.parse(record.stdout).runId },
  },
  ok("revise", "demo", "--run", "${run}"),
  writeOut("proposal.json", PROPOSAL),
  ok("revise", "demo", "--run", "${run}", "--proposal", "../out/proposal.json"),
  json(
    ok(
      "revise",
      "demo",
      "--run",
      "${run}",
      "--proposal",
      "../out/proposal.json",
      "-o",
      "../out/review.json",
    ),
  ),
  writeOut("out-of-scope.json", [
    {
      id: "correct-runner",
      patch: { nodes: [{ id: "file:src/bus.ts", summary: "Not in scope." }] },
    },
  ]),
  no("revise", "demo", "--run", "${run}", "--proposal", "../out/out-of-scope.json"),
  no("revise", "demo", "--run", "${run}", "--proposal", "../patches/cut-off.patch"),
  no("revise", "demo", "--run", "${run}", "--accept"), // no decisions yet
  writeOut("decisions.json", [
    { id: "correct-runner", status: "addressed", reason: "Checked source." },
    { id: "expand-queue", status: "rejected", reason: "The summary is enough." },
  ]),
  ok("revise", "demo", "--run", "${run}", "--decisions", "../out/decisions.json"),
  json(ok("revise", "demo", "--run", "${run}", "--decisions", "../out/decisions.json")),
  writeOut("half-decisions.json", [
    { id: "correct-runner", status: "addressed", reason: "Checked source." },
  ]),
  no("revise", "demo", "--run", "${run}", "--decisions", "../out/half-decisions.json"),
  ok("revise", "demo", "--run", "${run}", "--decisions", "../out/decisions.json"),
  ok("revise", "demo", "--run", "${run}", "--accept"),
  ok("revise", "demo", "--run", "${run}", "--accept"), // again: nothing is applied twice
  json(ok("revise", "demo", "--run", "${run}")),
  ok("feedback", "demo"),
  ok("validate", "demo"),
  ok("ready", "demo"),
  // A second run, started in text mode; the code changes before it is accepted.
  json(ok("ready", "demo")),
  feedbackFile("feedback2.json", [
    {
      id: "again",
      elementId: "file:src/queue.ts",
      kind: "correct",
      note: "Say that retries wait.",
    },
  ]),
  ok("feedback", "demo", "--import", "../out/feedback2.json"),
  {
    ...ok("revise", "demo", "--select", "again"),
    capture: { run2: (record) => /Revision (\S+):/.exec(record.stdout)[1] },
  },
  writeOut("proposal2.json", [
    {
      id: "again",
      patch: {
        nodes: [{ id: "file:src/queue.ts", summary: "Stores waiting jobs and delays each retry." }],
      },
    },
  ]),
  ok("revise", "demo", "--run", "${run2}", "--proposal", "../out/proposal2.json"),
  writeOut("decisions2.json", [{ id: "again", status: "addressed", reason: "Checked source." }]),
  ok("revise", "demo", "--run", "${run2}", "--decisions", "../out/decisions2.json"),
  editRepo("src/queue.ts", "this.acked += 1;", "this.acked += 2;"),
  no("revise", "demo", "--run", "${run2}", "--accept"),
  json(no("revise", "demo", "--run", "${run2}", "--accept")),
  no("revise", "demo", "--run", "${run2}"), // a run cannot be read either while the index is stale
]);

// ---------------------------------------------------------------------------------------------------
// xpl doctor, skill, completion
// ---------------------------------------------------------------------------------------------------
add("doctor-and-skill/ts", "ts", [
  ok("doctor"),
  json(ok("doctor")),
  no("doctor", "--agent", "claude"),
  json(no("doctor", "--agent", "claude")),
  ok("doctor", "--agent", "none"),
  bad("doctor", "--agent", "copilot"),
  ok("doctor", "--skill-dir", "../out/no-skill"),
  ok("skill", "install"),
  ok("skill", "install"), // again: an update in place
  json(ok("skill", "install")),
  ok("doctor"),
  no("doctor", "--agent", "claude"), // the skill is there; the `claude` command is not
  json(ok("skill", "install", "--agent", "codex")),
  ok("skill", "install", "--agent", "pi"),
  ok("skill", "install", "--agent", "droid"),
  ok("skill", "install", "--agent", "devin"),
  ok("skill", "install", "--dir", "../out/skill"),
  json(ok("doctor", "--skill-dir", "../out/skill")),
  no("doctor", "--agent", "codex"),
  ok("doctor", "--agent", "devin"),
  ({ root }) => writeFileSync(join(root, "out/skill/SKILL.md"), "edited by hand\n"),
  no("skill", "install", "--dir", "../out/skill"),
  ok("doctor", "--skill-dir", "../out/skill"),
  ({ root }) => write(root, "out/unmanaged/notes.txt", "mine\n"),
  no("skill", "install", "--dir", "../out/unmanaged"),
  ({ root }) => symlinkSync(join(root, "out/skill"), join(root, "out/link")),
  no("skill", "install", "--dir", "../out/link"),
  bad("skill", "install", "--agent", "copilot"),
  bad("skill", "remove"),
]);

add("completion/ts", "ts", [
  ok("completion", "bash"),
  ok("completion", "zsh"),
  ok("completion", "fish"),
  json(ok("completion", "bash")),
  json(ok("completion", "fish")),
  bad("completion", "tcsh"),
  bad("completion", "bash", "zsh"),
]);

// ---------------------------------------------------------------------------------------------------
// xpl pr: it needs GitHub, so only the paths that end before any request
// ---------------------------------------------------------------------------------------------------
add("pr/errors", "ts", [
  bad("pr", "bogus"),
  bad("pr", "prepare"),
  bad("pr", "prepare", "not-a-pr"),
  bad("pr", "prepare", "owner/repo"),
  bad("pr", "prepare", "owner/repo", "0"),
  bad("pr", "prepare", "owner/repo#x"),
  bad("pr", "prepare", "https://gitlab.com/a/b/pull/1"),
  bad("pr", "prepare", "owner/repo", "12", "--precise", "sometimes"),
  no("pr", "prepare", "owner/repo", "12", "--cache-dir", "../out/pr-cache"), // gh is not installed
  json(
    no("pr", "prepare", "https://github.com/owner/repo/pull/12", "--cache-dir", "../out/pr-cache"),
  ),
  no("pr", "prepare", "owner/repo#12"), // the default cache, under XDG_CACHE_HOME
  no("pr", "prepare", "owner/repo#12", "--cache-dir", "inside-the-checkout"),
  bad("pr", "create", "owner/repo", "1"),
  bad("pr", "create", "owner/repo#1", "--name", "g", "--audience", "a"),
  no(
    "pr",
    "create",
    "owner/repo#1",
    "--name",
    "g",
    "--audience",
    "a",
    "--question",
    "q",
    "--cache-dir",
    "../out/pr-cache",
  ),
  bad("pr", "finish"),
  no("pr", "finish", "../out/nope"),
  no("pr", "finish", "../out/nope", "--cache-dir", "../out/pr-cache"),
  no("pr", "cleanup", "../out/nope"),
  no("pr", "cleanup", "../out"),
  bad("pr", "link"),
  bad("pr", "link", "../out/staged"),
  bad("pr", "link", "../out/staged", "--url", "http://x.example/p", "--visibility", "nobody"),
  bad(
    "pr",
    "link",
    "../out/staged",
    "--url",
    "https://user:pw@x.example/p",
    "--visibility",
    "team",
  ),
  bad("pr", "link", "../out/staged", "--url", "https://x.example/p?q=1", "--visibility", "team"),
  bad("pr", "link", "../out/staged", "--url", "ftp://x.example/p", "--visibility", "public"),
  no("pr", "link", "../out/staged", "--url", "https://x.example/p", "--visibility", "team"),
  bad("pr", "check-link"),
  bad("pr", "check-link", "owner/repo#0"),
  no("pr", "check-link", "owner/repo#12"),
  json(no("pr", "check-link", "owner/repo", "12")),
]);

// ---------------------------------------------------------------------------------------------------
// xpl view, live and service: the server commands
// ---------------------------------------------------------------------------------------------------
const JSON_HEADERS = { "content-type": "application/json" };
add("view/routes", "ts", [
  ...TS_READY,
  serve(
    ["view", "demo", "--no-open", "--port", "0"],
    [
      get("/"),
      get("/index.html"),
      { http: { method: "HEAD", path: "/" } },
      get("/favicon.ico"),
      get("/api/bundle"),
      get("/api/export"),
      get("/api/guides"),
      get("/api/guides?id=jobrunner"),
      get("/api/guides?id=nobody"),
      get("/?guide=jobrunner"),
      { ...get("/api/explainer"), capture: { etag: (record) => record.headers.etag } },
      get("/api/explainer", { "if-none-match": "${etag}" }), // 304
      get("/api/explainer", { "if-none-match": '"something-else"' }),
      get("/api/file?path=src/runner.ts"),
      get("/api/file?path=config/default.yaml"),
      get("/api/file?path=src/nope.ts"),
      get("/api/file?path=src/runer.ts"),
      get("/api/file"),
      get("/api/file?path=/etc/passwd"),
      get("/api/file?path=../outside.ts"),
      get("/api/file?path=src%5Crunner.ts"),
      get("/api/file?path=.git/config"),
      get("/api/base-file?path=src/runner.ts"), // no change recorded
      get("/api/base-file"),
      get("/api/live"), // only under `xpl live`
      get("/api/jobs"),
      get("/api/service"),
      get("/api/nope"),
      get("/nope"),
      send("POST", "/api/bundle", {}),
      send("DELETE", "/api/explainer", {}),
      send("POST", "/", {}),
      get("/api/bundle", { host: "evil.example" }),
      get("/api/bundle", { host: "localhost:${port}" }),
      get("/api/requests"),
      // What the viewer sends for "Explain this", old and new shape.
      send("POST", "/api/requests", { elementId: "file:src/runner.ts", note: "how does it stop?" }),
      send("POST", "/api/requests", {
        kind: "expand",
        id: "sym:src/queue.ts#Queue",
        view: "view:overview",
        label: "Queue",
      }),
      send("POST", "/api/requests", { elementId: "" }),
      send("POST", "/api/requests", { elementId: "file:src/runner.ts", kind: "shout" }),
      send("POST", "/api/requests", { elementId: "file:src/runner.ts", note: 7 }),
      send("POST", "/api/requests", "{ not json"),
      send("POST", "/api/requests", "[1]"),
      send(
        "POST",
        "/api/requests",
        { elementId: "file:src/runner.ts" },
        { "content-type": "text/plain" },
      ),
      send(
        "POST",
        "/api/requests",
        { elementId: "file:src/runner.ts" },
        { ...JSON_HEADERS, origin: "http://evil.example" },
      ),
      send(
        "POST",
        "/api/requests",
        { elementId: "file:src/runner.ts" },
        { ...JSON_HEADERS, origin: "http://127.0.0.1:${port}" },
      ),
      send("POST", "/api/requests", {
        id: "00000000-0000-4000-8000-000000000001",
        elementId: "file:src/worker.ts",
        kind: "explain",
        note: "bound",
        at: "2026-10-04T12:00:00.000Z",
        context: { explainerHash: "sha256-v2:000000000000", sourceHash: "sha256-v2:000000000000" },
        outcome: {
          revision: 0,
          status: "pending",
          reason: "Awaiting an explicit revision pass.",
          at: "2026-10-04T12:00:00.000Z",
        },
      }),
      send("POST", "/api/requests", { id: "x", context: {}, outcome: {} }),
      get("/api/requests"),
      ok("feedback", "demo"),
      ok("status", "demo"),
      // Edits the viewer saves as the user: a view, a tour, an author review.
      send("PUT", "/api/views/view%3Aoverview", {
        type: "graph",
        title: "Overview, edited",
        include: ["grp:scheduling", "file:src/worker.ts"],
      }),
      send("PUT", "/api/views/view%3Aoverview", { id: "view:other", type: "graph" }),
      send("PUT", "/api/views/view%3Aoverview", { type: "graph", include: ["file:src/nope.ts"] }),
      send("PUT", "/api/views/view%3Anew-one", {
        type: "graph",
        title: "New view",
        include: ["file:src/bus.ts"],
      }),
      send("PUT", "/api/views/", { type: "graph" }),
      send("PUT", "/api/views/%E0%A4%A", { type: "graph" }),
      send("GET", "/api/views/view%3Aoverview"),
      send("PUT", "/api/tours/tour%3Aintro", {
        stepsUpdate: [{ id: "t1", note: "### Scheduling, edited\n\nTwo files do the scheduling." }],
      }),
      send("PUT", "/api/tours/tour%3Anope", { stepsUpdate: [{ id: "t1", note: "x" }] }),
      send("PUT", "/api/review", { review: null }),
      send("PUT", "/api/review", { review: null, extra: 1 }),
      send("PUT", "/api/review", { review: { reviewer: "A. Author" } }),
      send("PUT", "/api/edits", { version: {}, edits: [] }),
      get("/api/explainer"),
      get("/api/bundle"),
      // An llm patch now meets what the user edited in the viewer: the view stays, the rest applies.
      ok("apply", "demo", "../patches/ts-llm-rewrite.patch.json"),
      // The page follows the files: a changed source file shows up with a stale-index warning.
      editRepo("src/queue.ts", "this.acked += 1;", "this.acked += 2;"),
      get("/api/file?path=src/queue.ts"),
      get("/api/bundle"),
      get("/api/export"),
    ],
  ),
  ok("status", "demo"),
  ok("guides"),
]);

add(
  "view/change-and-errors",
  "ts-change",
  [
    INDEX,
    ok("new", "pr"),
    ok("change", "pr", "HEAD~1..HEAD"),
    ok("draft", "change", "pr", "-o", "../out/change.json"),
    ok("apply", "pr", "../out/change.json"),
    serve(
      ["view", "pr", "--no-open", "--port", "0"],
      [
        get("/api/bundle"),
        get("/api/base-file?path=src/runner.ts"),
        get("/api/base-file?path=src/legacy.ts"),
        get("/api/base-file?path=src/telemetry.ts"),
        get("/api/base-file?path=src/metrics.ts"),
        get("/api/base-file?path=src/audit.ts"),
        get("/api/base-file?path=src/queue.ts"),
        get("/api/base-file?path=../x"),
        get("/api/file?path=src/telemetry.ts"),
        get("/api/file?path=src/legacy.ts"),
      ],
    ),
    // A guide with drifted anchors is served all the same: view is where they get fixed.
    serve(
      ["view", "jobrunner", "--no-open", "--port", "0"],
      [get("/api/explainer"), get("/api/bundle")],
    ),
    serve(["view", "--no-open", "--port", "0"], []), // two guides: which one?
    serve(["view", "nobody", "--no-open", "--port", "0"], []),
    serve(["view", "pr", "--no-open", "--port", "${busyPort}"], []),
    serve(["view", "pr", "--no-open", "--port", "99999"], []),
    serve(["view", "pr", "--no-open", "--port", "0", "--host", "localhost"], [get("/api/guides")]),
    serve(["view", "pr", "--no-open", "--port", "0", "--json"], [get("/api/guides")]),
    {
      serve: ["view", "pr", "--no-open", "--port", "0"],
      env: { XPL_VIEWER_HTML: "../patches/stub-viewer.html" },
      during: [get("/")],
    },
    {
      serve: ["view", "pr", "--no-open", "--port", "0"],
      env: { XPL_VIEWER_HTML: "../patches/missing.html" },
      during: [get("/")],
    },
  ],
  { needsBusyPort: true },
);

add("live/serve", "ts-change", [
  serve(
    ["live", "--no-open", "--port", "0", "--precise", "off", "--since", "HEAD~1"],
    [
      get("/api/live"),
      get("/api/bundle"),
      get("/api/explainer"),
      get("/api/base-file?path=src/runner.ts"),
      get("/"),
    ],
  ),
  ok("status", "live"),
  ok("guides"),
  {
    serve: ["live", "--no-open", "--port", "0", "--precise", "off", "--json"],
    during: [get("/api/live")],
  },
]);

// What the TypeScript service prints while it changes state depends on how far it got: `service resume`
// said "watch pending" in one run and "watch paused" in the next, and `service stop` added the line about
// the lock once in five runs. The steps right after wait for the settled state and compare all of it.
const WATCH_IN_FLIGHT = /^watch (?:pending|paused|current): (?:out of date|checked snapshot)/m;
const LOCK_IN_FLIGHT =
  /\n(?:Ownership transaction lock remains; inspect its writer before removing it\.\n)?$/;

const waitForWatch = async ({ repo, last }) => {
  if (last.exit !== 0) throw new Error("the service did not start");
  const file = join(repo, ".explainer/service/watch.json");
  for (let i = 0; i < 400; i++) {
    if (existsSync(file) && /"state": "current"/.test(readFileSync(file, "utf8"))) return;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error("the watch did not reach the state current in 20 s");
};

add(
  "service/foreground",
  "ts",
  [
    ...TS_READY,
    ok("service", "status"),
    json(ok("service", "status")),
    ok("service", "stop"),
    bad("service", "start"), // the first start needs a guide
    no("service", "start", "nobody"),
    no("service", "pause"),
    no("service", "resume"),
    bad("service", "restart"),
    bad("service", "start", "demo", "--backend", "gpt"),
    bad("service", "start", "demo", "--job-timeout", "0"),
    serve(
      ["service", "start", "demo", "--port", "0"],
      [
        ok("service", "status"),
        json(ok("service", "status")),
        no("service", "start", "demo"), // a second owner is refused
        no("service", "start", "jobrunner", "--port", "0"),
        no("service", "pause"), // no watch
        get("/api/service"),
        get("/api/jobs"),
        get("/api/watch"),
        get("/api/bundle"),
        get("/api/guides"),
        send("POST", "/api/jobs", {
          id: "00000000-0000-4000-8000-000000000002",
          selectedRequestIds: ["x"],
        }), // backend none: 503
        send("POST", "/api/answers", {
          id: "00000000-0000-4000-8000-000000000003",
          requestId: "x",
        }),
        get("/api/jobs/00000000-0000-4000-8000-000000000002"),
        send("POST", "/api/service/stop", {}), // needs the owner's token
        send("POST", "/api/watch", { action: "pause" }),
      ],
      ok("service", "stop"),
    ),
    ok("service", "status"),
    json(ok("service", "status")),
    ok("service", "stop"), // already stopped
    // The next start reuses the saved guide, port and backend.
    serve(
      ["service", "start"],
      [json(ok("service", "status")), get("/api/explainer")],
      ok("service", "stop"),
    ),
    serve(["service", "start", "--port", "${busyPort}"], []),
  ],
  { needsBusyPort: true },
);

add(
  "service/background-and-watch",
  "ts",
  [
    ...TS_READY,
    ok("service", "start", "demo", "--background", "--port", "0"),
    ok("service", "status"),
    json(ok("service", "status")),
    no("service", "start", "demo", "--background"),
    ok("service", "stop"),
    ok("service", "status"),
    ok("service", "start", "--background", "--watch"),
    waitForWatch,
    ok("service", "status"),
    json(ok("service", "status")),
    ok("status", "--all"),
    json(ok("status", "--all")),
    ok("service", "pause"),
    ok("service", "pause"), // repeated controls are safe
    json(ok("service", "status")),
    no("ready", "demo"), // paused evidence refuses a ready export
    { ...ok("service", "resume"), timing: WATCH_IN_FLIGHT },
    waitForWatch,
    ok("service", "status"),
    ok("ready", "demo"),
    { ...ok("service", "stop"), timing: LOCK_IN_FLIGHT },
    json(ok("service", "status")),
    bad("service", "start", "--watch", "--index", ".explainer/index-x.json"),
  ],
  { cleanup: [["service", "stop"]] },
);

const waitForWatchState = (state) =>
  Object.assign(
    async ({ repo }) => {
      const file = join(repo, ".explainer/service/watch.json");
      for (let i = 0; i < 400; i++) {
        if (existsSync(file) && readFileSync(file, "utf8").includes(`"state": "${state}"`)) return;
        await new Promise((resolve) => setTimeout(resolve, 50));
      }
      throw new Error(`the watch did not reach the state ${state} in 20 s`);
    },
    { label: `wait for the watch state ${state}` },
  );

add(
  "service/options",
  "ts",
  [
    ...TS_READY,
    bad("service", "start", "demo", "--precise", "off"), // only with --watch
    bad("service", "start", "demo", "--scip", "../out/none.scip"),
    // The Claude backend starts without the `claude` command; the saved settings come back next time.
    ok("service", "start", "demo", "--background", "--port", "0", "--backend", "claude"),
    json(ok("service", "status")),
    { ...ok("service", "stop"), timing: LOCK_IN_FLIGHT },
    ok("service", "start", "--background", "--job-timeout", "5", "--skill-dir", "../out/none"),
    json(ok("service", "status")),
    { ...ok("service", "stop"), timing: LOCK_IN_FLIGHT },
    ok("service", "start", "--background", "--recover"), // no owner died: an ordinary start
    { ...ok("service", "stop"), timing: LOCK_IN_FLIGHT },
    bad("service", "start", "--background", "--watch", "--precise", "off", "--scip", "../x.scip"),
    // A watch that cannot read its SCIP input says why. The start prints the watch as it is at that
    // moment: "pending" in one run, "failed" in the next. The status after the wait compares all of it.
    {
      ...ok("service", "start", "--background", "--watch", "--scip", "../out/none.scip"),
      timing: /^watch (?:pending|failed): .*$/m,
    },
    waitForWatchState("failed"),
    ok("service", "status"),
    json(ok("service", "status")),
    { ...ok("service", "stop"), timing: LOCK_IN_FLIGHT },
  ],
  { cleanup: [["service", "stop"]] },
);

// ---------------------------------------------------------------------------------------------------
// The real repositories: one long case each, so the index is built once per side
// ---------------------------------------------------------------------------------------------------
const REAL = {
  xpl: {
    symbol: "packages/core/src/util.ts#cmp",
    file: "packages/cli/src/args.ts",
    word: "applyPatch",
    dir: "packages/core",
  },
  ken: {
    symbol: "src/repo/parse-diff.ts#parseDiff",
    file: "src/server/index.ts",
    word: "export function",
    dir: "src",
  },
  aigents: {
    symbol: "src/tracing.ts#thrownType",
    file: "src/engine.ts",
    word: "export function",
    dir: "src",
  },
  comitia: {
    symbol: "internal/schema/coordination.go#ProtocolTime",
    file: "internal/schema/approvals.go",
    word: "func Valid",
    dir: "internal",
  },
};
for (const [corpus, names] of Object.entries(REAL))
  add(`real/${corpus}`, corpus, [
    INDEX,
    INDEX, // warm: the cache holds every file
    json(INDEX),
    ok("outline", "--depth", "1"),
    ok("outline"),
    ok("outline", "--under", `dir:${names.dir}`, "--depth", "3", "--limit", "0"),
    json(ok("outline", "--depth", "3")),
    ok("outline", "--kind", "class,interface,enum", "--limit", "0"),
    ok("show", names.symbol, "--refs"),
    json(ok("show", names.symbol, "--refs")),
    ok("show", names.file, "--max-lines", "0"),
    ok("refs", names.symbol, "--in", "--depth", "2"),
    json(ok("refs", names.symbol, "--in", "--depth", "3", "--max-children", "0", "--limit", "0")),
    ok("refs", `file:${names.file}`, "--out", "--limit", "0"),
    ok("refs", `dir:${names.dir}`, "--in", "--limit", "0"),
    ok("search", names.word, "--limit", "0"),
    json(ok("search", names.word, "--code")),
    ok("search", "TODO|FIXME", "--regex", "-i", "--limit", "0"),
    ok("health"),
    json(ok("health")),
    ok("new", "big"),
    ok("draft", "repo", "big", "-o", "../out/repo.json"),
    json(ok("draft", "repo", "big")),
    ok("draft", "map", "big", "-o", "../out/map.json"),
    ok("draft", "data", "big", "-o", "../out/data.json"),
    ok("apply", "big", "../out/repo.json"),
    ok("apply", "big", "../out/map.json"),
    ok("apply", "big", "../out/data.json"),
    ok("validate", "big"),
    ok("status", "big"),
    json(ok("status", "big")),
    ok("anchors", "big", "--max-lines", "2"),
    no("lint", "big"),
    json(no("ready", "big")),
    ok("status", "--all"),
    ok("guides"),
    ok("bundle", "big", "-o", "../out/big.html", "--draft"),
    json(ok("bundle", "big", "-o", "../out/big-all.html", "--draft", "--files", "all")),
    ok("live", "--once", "--precise", "off"),
  ]);

// xpl explains itself: its own committed guide. The repository moves on while the port is written, and
// whether the guide is ready at its HEAD is not the harness's business: these steps name no exit code.
add("real/xpl-own-guide", "xpl", [
  INDEX,
  ok("guides"),
  ok("resolve", "xpl", "--write"),
  either("validate", "xpl"),
  ok("status", "xpl"),
  json(ok("status", "xpl")),
  ok("anchors", "xpl", "--max-lines", "2"),
  either("lint", "xpl"),
  json(either("ready", "xpl")),
  ok("bundle", "xpl", "-o", "../out/xpl.html", "--draft"),
  either("bundle", "xpl", "-o", "../out/xpl-ready.html"),
  either("stage", "xpl", "--dir", "../out/staged", "--preview"),
  json(either("stage", "xpl", "--dir", "../out/staged")),
]);

// ---------------------------------------------------------------------------------------------------
// Precise references: the SCIP tools are downloaded, so these run only with --with-precise
// ---------------------------------------------------------------------------------------------------
for (const corpus of ["ts", "py", "go"])
  add(
    `precise/${corpus}`,
    corpus,
    [
      // The tools come from npx or go, so this one step sees the real PATH and HOME.
      {
        ...either("index", "--precise", "require"),
        env: { PATH: process.env.PATH, HOME: process.env.HOME ?? "" },
      },
      ok("outline"),
      ok("show", corpus === "ts" ? DISPATCH : LANGUAGES[corpus].symbol, "--refs"),
      ok(
        "refs",
        corpus === "ts" ? DISPATCH : LANGUAGES[corpus].symbol,
        "--depth",
        "2",
        "--kind",
        "call",
      ),
      either("validate", "jobrunner", "--lenient"),
    ],
    {
      group: "precise",
      // The caches of the tools the step runs, not of xpl: Node's compile cache (npx, scip-typescript,
      // scip-python) and Go's build cache and telemetry files (scip-go). They hold times and build ids,
      // and differ between two runs of the TypeScript CLI. Each case line says how many it left out.
      toolFiles: /^(?:tmp\/node-compile-cache|home\/\.cache\/go-build|home\/\.config\/go)\//,
    },
  );

export const CASES = cases;
