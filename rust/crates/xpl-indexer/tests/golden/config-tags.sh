#!/usr/bin/env bash
# Rebuilds, from the TypeScript implementation, the golden files of the config packs (json, yaml, toml) and of
# the tags providers (rust-tags, ruby-tags, php-tags):
#
#   config-sample.json     what the packs give for config-sample.tree.json (config-facts.mts)
#   config-fixtures.json   the same for the JSON, YAML and TOML files of fixtures/
#   tags-sample.json       what the providers return for each project in tags-sample.tree.json
#                          (provider-facts.mts)
#   tags-fixtures.json     the same for each fixture
#
# tests/config_golden.rs and tests/tags_golden.rs compare the Rust code with them. A file that changed since
# is left out there, so run this again after a fixture or a sample changes.
#
#   rust/crates/xpl-indexer/tests/golden/config-tags.sh             # the four files above
#   rust/crates/xpl-indexer/tests/golden/config-tags.sh --corpus    # the big comparison, below
#
# --corpus copies real files of this machine to config-tags-corpus/ and writes config.json and tags.json
# there. Git ignores the directory; the two `the_corpus_...` tests skip when it is not there. What it takes:
#
#   config   every .json, .yaml, .yml and .toml of this repository at XPL_CORPUS_COMMIT, of the repositories
#            in XPL_CORPUS_REPOS, and 400 of each kind, evenly spread, below the cargo registry, node_modules
#            and each directory in XPL_CORPUS_CONFIG.
#            A file gets a number for a name (manifest.tsv says which is which): discovery skips lockfiles,
#            `*.explainer.json`, `node_modules` and directories that start with a dot.
#   tags     one project per crate of the cargo registry and of rust/crates, per directory of the Ruby
#            standard library and per installed gem, and one of the PHP files below the directories in
#            XPL_CORPUS_PHP (numbered and side by side: discovery skips a directory named `build`); plus
#            generated projects that go over the limits of JavaScript (see MAX_SPREAD_ARGUMENTS in
#            src/tags/mod.rs).
#
# It needs a checkout with node_modules (`npm install`): the one this script is in, or XPL_REPO.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../../../../.." && pwd)"
repo="${XPL_REPO:-$root}"
[ -d "$repo/node_modules" ] || { echo "no node_modules in $repo: run npm install, or set XPL_REPO" >&2; exit 1; }
tsx() { (cd "$repo" && XPL_REPO="$repo" npx tsx "$@"); }
work="$(mktemp -d "${TMPDIR:-/tmp}/xpl-config-tags.XXXXXX")"
trap 'rm -rf "${work:?}"' EXIT

if [ "${1:-}" != "--corpus" ]; then
  tsx "$here/tree.mts" unpack "$here/config-sample.tree.json" "$work/config-sample"
  tsx "$here/tree.mts" unpack "$here/tags-sample.tree.json" "$work/tags-sample"
  tsx "$here/config-facts.mts" "$work/config-sample" "$here/config-sample.json"
  tsx "$here/config-facts.mts" "$root/fixtures" "$here/config-fixtures.json"
  tsx "$here/provider-facts.mts" "$work/tags-sample" "$here/tags-sample.json"
  tsx "$here/provider-facts.mts" "$root/fixtures" "$here/tags-fixtures.json"
  exit 0
fi

out="$here/config-tags-corpus"
commit="${XPL_CORPUS_COMMIT:-569f0b9}"
repos="${XPL_CORPUS_REPOS:-$repo/../ken $repo/../aigents $repo/../comitia}"
cargo="${CARGO_HOME:-$HOME/.cargo}/registry/src"
php="${XPL_CORPUS_PHP:-/usr/lib/php /usr/share/php /opt/node-tools/node_modules}"
config="${XPL_CORPUS_CONFIG:-/opt/google-cloud-sdk/lib /usr/share/pandoc /opt/node-tools/node_modules}"

rm -rf "$out"
mkdir -p "$out" "$work/xpl" "$work/crates"
printf '*\n' > "$out/.gitignore"
git -C "$repo" archive "$commit" | tar -x -C "$work/xpl"
git -C "$root" archive HEAD rust/crates | tar -x -C "$work/crates"

python3 - "$out" "$work" "$repo" "$cargo" "$php" "$config" $repos <<'PY'
import os, shutil, subprocess, sys

out, work, repo, cargo, php, config, *repos = sys.argv[1:]
CONFIG = (".json", ".yaml", ".yml", ".toml")
LIMIT = 1024 * 1024  # discovery skips a larger file


def walk(top, extensions, skip=(".git",)):
    """Paths below `top` with one of the extensions, sorted."""
    found = []
    for directory, names, files in os.walk(top):
        names[:] = sorted(name for name in names if name not in skip)
        for name in sorted(files):
            path = os.path.join(directory, name)
            if name.lower().endswith(extensions) and os.path.isfile(path) and not os.path.islink(path):
                found.append(path)
    return found


def tracked(top, extensions):
    """The files git tracks in `top` (all files when it is not a repository)."""
    listed = subprocess.run(["git", "-C", top, "ls-files", "-z"], capture_output=True)
    if listed.returncode != 0:
        return walk(top, extensions, skip=(".git", "node_modules"))
    paths = [os.path.join(top, name) for name in listed.stdout.decode().split("\0") if name]
    return sorted(p for p in paths if p.lower().endswith(extensions) and os.path.isfile(p))


def usable(path):
    with open(path, "rb") as file:
        return os.path.getsize(path) <= LIMIT and b"\0" not in file.read(8192)


# ── config: numbered copies, by group ──
manifest = []


def stage(group, paths, base, limit=None):
    kept = [path for path in paths if usable(path)]
    by_kind = {}
    for path in kept:
        by_kind.setdefault(os.path.splitext(path)[1].lower(), []).append(path)
    for extension, group_paths in sorted(by_kind.items()):
        step = max(1, len(group_paths) // limit) if limit else 1
        for number, path in enumerate(group_paths[::step][:limit]):
            name = f"{group}/{extension[1:]}-{number:04d}{extension}"
            target = os.path.join(out, "config", name)
            os.makedirs(os.path.dirname(target), exist_ok=True)
            shutil.copyfile(path, target)
            manifest.append(f"{name}\t{os.path.relpath(path, base)}\n")


xpl = os.path.join(work, "xpl")
stage("fixtures", walk(os.path.join(xpl, "fixtures"), CONFIG), xpl)
stage("xpl", [p for p in walk(xpl, CONFIG) if not p.startswith(os.path.join(xpl, "fixtures") + os.sep)], xpl)
for top in repos:
    if os.path.isdir(top):
        stage(os.path.basename(os.path.normpath(top)), tracked(top, CONFIG), top)
stage("cargo", walk(cargo, CONFIG), cargo, limit=400)
stage("node-modules", walk(os.path.join(repo, "node_modules"), CONFIG), repo, limit=400)
for number, top in enumerate(top for top in config.split() if os.path.isdir(top)):
    stage(f"machine-{number}", walk(top, CONFIG), top, limit=400)
generated = os.path.join(out, "config", "generated")
os.makedirs(generated)
with open(os.path.join(generated, "many-keys.json"), "w") as file:
    file.write("{\n" + ",\n".join(f'  "key{i}": {i}' for i in range(2100)) + "\n}\n")
with open(os.path.join(generated, "many-keys.yaml"), "w") as file:
    file.write("".join(f"key{i}: {i}\n" for i in range(2100)))
with open(os.path.join(generated, "many-keys.toml"), "w") as file:
    file.write("".join(f"key{i} = {i}\n" for i in range(2100)))
with open(os.path.join(out, "config", "manifest.tsv"), "w") as file:
    file.writelines(manifest)


# ── tags: one directory per project, paths kept ──
def project(name, top, extensions, paths=None):
    for path in paths if paths is not None else walk(top, extensions):
        if not usable(path):
            continue
        target = os.path.join(out, "tags", name, os.path.relpath(path, top))
        os.makedirs(os.path.dirname(target), exist_ok=True)
        shutil.copyfile(path, target)


RUST = (".rs", "cargo.toml")
if os.path.isdir(cargo):
    for registry in sorted(os.listdir(cargo)):
        for crate in sorted(os.listdir(os.path.join(cargo, registry))):
            project(f"cargo-{crate}", os.path.join(cargo, registry, crate), RUST)
crates = os.path.join(work, "crates", "rust", "crates")
for crate in sorted(os.listdir(crates)):
    project(f"xpl-{crate}", os.path.join(crates, crate), RUST)

ruby = subprocess.run(["ruby", "-e", 'print RbConfig::CONFIG["rubylibdir"]'], capture_output=True, text=True)
ruby = ruby.stdout if ruby.returncode == 0 else ""
if os.path.isdir(ruby):
    for name in sorted(os.listdir(ruby)):
        top = os.path.join(ruby, name)
        if os.path.isdir(top):
            project(f"ruby-{name}", top, (".rb",))
    project("ruby-top", ruby, (".rb",), [p for p in walk(ruby, (".rb",)) if os.path.dirname(p) == ruby])
gems = subprocess.run(["ruby", "-e", "print Gem.default_dir"], capture_output=True, text=True)
gems = os.path.join(gems.stdout, "gems") if gems.returncode == 0 else ""
if os.path.isdir(gems):
    for name in sorted(os.listdir(gems)):
        project(f"gem-{name}", os.path.join(gems, name), (".rb",))
sources = [path for top in php.split() if os.path.isdir(top) for path in walk(top, (".php",)) if usable(path)]
for number, path in enumerate(sources):
    target = os.path.join(out, "tags", "php", f"{number:04d}-{os.path.basename(path)}")
    os.makedirs(os.path.dirname(target), exist_ok=True)
    shutil.copyfile(path, target)


def write(name, text):
    target = os.path.join(out, "tags", name)
    os.makedirs(os.path.dirname(target), exist_ok=True)
    with open(target, "w") as file:
        file.write(text)


# More items than JavaScript can spread into `push(...)`, and a number it can.
for count in (100_000, 200_000):
    write(f"generated-variants-{count}/src/lib.rs", "enum E{" + ",".join(["A"] * (count - 1)) + "}\n")
for files in (2, 3):
    name = f"generated-imports-{files * 50_000}"
    write(f"{name}/src/lib.rs", "mod a;\n" + "".join(f"mod u{i};\n" for i in range(files)))
    write(f"{name}/src/a.rs", "pub struct X;\n")
    for i in range(files):
        write(f"{name}/src/u{i}.rs", "use crate::a::X;\n" * 50_000)
PY

tsx "$here/config-facts.mts" "$out/config" "$out/config.json"
tsx "$here/provider-facts.mts" "$out/tags" "$out/tags.json"
