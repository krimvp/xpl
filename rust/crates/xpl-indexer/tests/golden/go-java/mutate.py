"""Writes damaged copies of Go and Java files: what a parser makes of code that is being typed.

    python3 mutate.py <out directory> <source directory>...

Each .go and .java file below the source directories gives 12 copies, each with one to six random edits
(a span deleted or doubled, a token put in, the file cut off, two characters swapped). The edits come from
a fixed seed, so the same sources give the same copies. corpus.sh runs it for the `mutants` corpus.
"""
import os
import random
import sys

out, *roots = sys.argv[1:]
random.seed(20261204)
TOKENS = [
    "{", "}", "(", ")", "[", "]", ";", ",", ".", ":=", "=", "func", "type", "struct", "interface", "class",
    "new ", "import ", "package ", "return ", "if ", "for ", '"', "'", "`", "/*", "*/", "//", "\n", "\r\n",
    "<", ">", "@", "->", "...", "*", "&", "é", "😀", "\t", " x ", "go ", "defer ", "var ", "const ",
    "static ", "extends ", "implements ", "enum ", "record ", "this.", "super.",
]

files = []
for root in roots:
    for directory, _, names in os.walk(root):
        for name in names:
            if name.endswith((".go", ".java")):
                files.append(os.path.join(directory, name))
files.sort()

count = 0
for i, path in enumerate(files):
    with open(path, "rb") as source:
        text = source.read().decode("utf-8", "replace")
    if not text or len(text) > 60000:
        continue
    extension = ".go" if path.endswith(".go") else ".java"
    for copy in range(12):
        s = text
        for _ in range(random.choice([1, 1, 2, 3, 6])):
            at = random.randrange(len(s) + 1)
            edit = random.randrange(6)
            if edit == 0:  # delete a span
                s = s[:at] + s[at + random.choice([1, 1, 2, 5, 20, 200]) :]
            elif edit == 1:  # put a token in
                s = s[:at] + random.choice(TOKENS) + s[at:]
            elif edit == 2:  # cut the file off
                s = s[:at]
            elif edit == 3:  # double a span
                end = min(len(s), at + random.choice([3, 10, 40, 300]))
                s = s[:end] + s[at:end] + s[end:]
            elif edit == 4:  # swap two characters
                if at + 1 < len(s):
                    s = s[:at] + s[at + 1] + s[at] + s[at + 2 :]
            else:  # a token in place of a character
                s = s[:at] + random.choice(TOKENS) + s[at + 1 :]
            if not s:
                break
        directory = os.path.join(out, "m%03d" % (i % 40))
        os.makedirs(directory, exist_ok=True)
        # without `_test`, so that a copy is a file of the package like the others
        name = os.path.basename(path)[: -len(extension)].replace("_test", "")
        with open(os.path.join(directory, "%s_%d_%d%s" % (name, i, copy, extension)), "w", encoding="utf-8", newline="") as target:
            target.write(s)
        count += 1
print("%d damaged copies of %d files" % (count, len(files)), file=sys.stderr)
