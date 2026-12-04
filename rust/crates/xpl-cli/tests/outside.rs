//! Port of the `importsOf` cases of `packages/cli/test/draft-architecture.test.ts`. The rest of that file runs
//! `xpl draft repo`, so it waits for the command; `tests/draft_golden.rs` compares the drafts with TypeScript.

use xpl_cli::outside::{imports_of, Family};

fn found(lines: &[&str], family: Family, with_line: bool) -> Vec<String> {
    imports_of(lines, family)
        .into_iter()
        .map(|i| {
            if with_line {
                format!("{}@{}", i.module, i.line)
            } else {
                i.module
            }
        })
        .collect()
}

#[test]
fn skips_imports_inside_comments_and_docstrings() {
    assert_eq!(
        found(
            &[
                "/**",
                "@example",
                "import ky from 'ky';",
                " * import pg from 'pg';",
                "*/",
                "const glob = \"src/**/*.ts\";",
                "import Redis from \"ioredis\";",
                "import stripe from \"stripe\"; /* import got from \"got\"",
                "import axios from \"axios\";",
                "*/ export {};",
                "// import mysql from 'mysql';",
            ],
            Family::Js,
            true,
        ),
        ["ioredis@7", "stripe@8"]
    );
    assert_eq!(
        found(
            &[
                "\"\"\"Sign data.",
                "",
                ">>> import requests",
                "import redis",
                "\"\"\"",
                "import psycopg2",
            ],
            Family::Py,
            false,
        ),
        ["psycopg2"]
    );
    assert_eq!(
        found(
            &[
                "/*",
                "import \"github.com/lib/pq\"",
                "*/",
                "import \"flag\""
            ],
            Family::Go,
            false,
        ),
        ["flag"]
    );
}

#[test]
fn reads_the_imports_of_each_language_not_the_code_around_them() {
    assert_eq!(
        found(
            &[
                "import { a } from \"./a.js\";",
                "import type { B } from \"pg\";",
                "const x = require(\"ioredis\");",
                "// import nothing from \"stripe\";",
                "export * from \"kafkajs\";",
            ],
            Family::Js,
            false,
        ),
        ["./a.js", "pg", "ioredis", "kafkajs"]
    );
    assert_eq!(
        found(
            &[
                "import os, requests",
                "from sqlalchemy.orm import Session",
                "x = 'import y'",
            ],
            Family::Py,
            false,
        ),
        ["os", "requests", "sqlalchemy.orm"]
    );
    assert_eq!(
        found(
            &[
                "package main",
                "import (",
                "\t\"fmt\"",
                "\tpgx \"github.com/jackc/pgx/v5\"",
                ")",
                "import \"flag\"",
            ],
            Family::Go,
            true,
        ),
        ["fmt@3", "github.com/jackc/pgx/v5@4", "flag@6"]
    );
}
