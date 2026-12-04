//! Prints the dump of one file as the Rust syntax layer sees it: the text `tests/golden/syntax-dump.mts`
//! prints with `--full`. `tests/golden/regenerate.sh --syntax-diff <dir> <file>` compares the two.

#[path = "../tests/common/mod.rs"]
mod common;

fn main() {
    let path = std::env::args().nth(1).expect("usage: syntax_dump <file>");
    let grammar = common::dump_grammar(&path).expect("a file with a grammar");
    let bytes = std::fs::read(&path).expect("read the file");
    print!(
        "{}",
        common::syntax_dump(grammar, &xpl_indexer::files::read_utf8(&bytes)).1
    );
}
