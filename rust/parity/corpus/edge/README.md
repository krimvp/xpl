# Edge corpus

Small files that are hard to index the same way twice: text that is not ASCII, odd line ends, broken
code, one file per language. The parity harness copies this folder, commits it and runs xpl on it.

Do not reformat these files. Their bytes are the test: see `rust/parity/README.md`.
