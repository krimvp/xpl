//! Port of `packages/cli/src/outside.ts`.
//!
//! What a project talks to outside its own code, found from its import lines: databases, caches, queues, file
//! stores, other systems' APIs (outbound), and the web server or command-line framework people reach it through
//! (inbound). `xpl draft repo` turns each into a box of the system map (`Node.role`), anchored at the import
//! lines, so every box points at the code that proves it.
//!
//! A match is a hint, not a fact: an import of `requests` says the code makes HTTP calls, not to whom. The draft
//! leaves a TODO for what the code must tell (which database, which API).
//!
//! Rust only: the regular expressions are written with JavaScript's classes (`S` is `\s`, `DOT` is `.`, `\w` is
//! ASCII). A pattern with the `m` flag runs through [`js_multiline`], which tries it at every start of a line as
//! JavaScript sees one (after `\n`, `\r`, U+2028 or U+2029).

use std::collections::HashSet;
use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};
use regex::{Captures, Regex};
use serde::Serialize;
use serde_json::Value;
use xpl_core::collate::locale_compare;
use xpl_core::util::{cmp, js_entries, js_trim, utf16_slice};
use xpl_core::{Error, IndexModel, IndexedSymbol, NodeRole, ReferenceKind, SymbolKind, TextCache};

use crate::node_path;

/// JavaScript's `\s`.
pub(crate) const S: &str = r"[\t\n\x0B\x0C\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]";
/// JavaScript's `\S`.
pub(crate) const NOT_S: &str = r"[^\t\n\x0B\x0C\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]";
/// JavaScript's `.`.
pub(crate) const DOT: &str = r"[^\n\r\u{2028}\u{2029}]";

/// A pattern with `{S}`, `{NOT_S}` and `{DOT}` in it.
pub(crate) fn js_regex(pattern: &str) -> Regex {
    let source = pattern
        .replace("{NOT_S}", NOT_S)
        .replace("{S}", S)
        .replace("{DOT}", DOT);
    Regex::new(&source).expect("a valid pattern")
}

/// The positions where JavaScript's `^` matches with the `m` flag: the start, and after each line terminator.
fn line_starts(text: &str) -> impl Iterator<Item = usize> + '_ {
    std::iter::once(0).chain(
        text.char_indices()
            .filter(|(_, c)| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
            .map(|(at, c)| at + c.len_utf8()),
    )
}

/// Every match of `re` (a pattern anchored with `\A` where JavaScript writes `^` under the `m` flag) as
/// `text.matchAll(/.../gm)` finds them: from the end of each match on. `limit` stops after that many.
pub(crate) fn js_multiline<'t>(re: &Regex, text: &'t str, limit: usize) -> Vec<Captures<'t>> {
    let mut out = Vec::new();
    let mut from = 0;
    for start in line_starts(text) {
        if out.len() >= limit {
            break;
        }
        if start < from {
            continue;
        }
        if let Some(caps) = re.captures(&text[start..]) {
            let end = start + caps.get(0).map_or(0, |m| m.end());
            from = end.max(start + 1);
            out.push(caps);
        }
    }
    out
}

/// The first match of a `^...` pattern under the `m` flag (`re.exec(text)`), with the offset of its slice.
fn js_multiline_first<'t>(re: &Regex, text: &'t str) -> Option<(usize, Captures<'t>)> {
    line_starts(text).find_map(|start| re.captures(&text[start..]).map(|caps| (start, caps)))
}

#[derive(Clone, Copy, Debug)]
pub struct OutsideKind {
    /// Slug of the box: `grp:<slug>`. Libraries for the same system share it (pg, psycopg, pgx -> postgres).
    pub slug: &'static str,
    pub label: &'static str,
    pub role: NodeRole,
    pub tech: &'static str,
    /// Inbound: people or programs reach the project through it (a web server, a CLI framework).
    pub inbound: bool,
}

/// Where the code imports an outside system: file and 1-based line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Site {
    pub file: String,
    pub line: i64,
    pub module: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OutsideSystem {
    pub slug: String,
    pub label: String,
    pub role: NodeRole,
    pub tech: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub inbound: bool,
    /// Where the code imports it: file and 1-based line, in path order.
    pub sites: Vec<Site>,
}

impl OutsideSystem {
    fn of(kind: &OutsideKind, sites: Vec<Site>) -> OutsideSystem {
        OutsideSystem {
            slug: kind.slug.to_string(),
            label: kind.label.to_string(),
            role: kind.role,
            tech: kind.tech.to_string(),
            inbound: kind.inbound,
            sites,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    Js,
    Py,
    Go,
    Java,
}

/// Module names (or prefixes, ending in `/` or `.`) per language family, and what they stand for.
struct Entry {
    kind: OutsideKind,
    js: &'static [&'static str],
    py: &'static [&'static str],
    go: &'static [&'static str],
    java: &'static [&'static str],
}

impl Entry {
    fn names(&self, family: Family) -> &'static [&'static str] {
        match family {
            Family::Js => self.js,
            Family::Py => self.py,
            Family::Go => self.go,
            Family::Java => self.java,
        }
    }
}

const fn kind(
    slug: &'static str,
    label: &'static str,
    role: NodeRole,
    tech: &'static str,
) -> OutsideKind {
    OutsideKind {
        slug,
        label,
        role,
        tech,
        inbound: false,
    }
}

const POSTGRES: OutsideKind = kind(
    "postgres",
    "PostgreSQL database",
    NodeRole::Database,
    "PostgreSQL",
);
const SQL: OutsideKind = kind("database", "SQL database", NodeRole::Database, "SQL");
const NONE: &[&str] = &[];

const CATALOG: &[Entry] = &[
    // databases
    Entry {
        kind: POSTGRES,
        js: &["pg", "postgres", "pg-promise"],
        py: &["psycopg2", "psycopg", "asyncpg"],
        go: NONE,
        java: NONE,
    },
    Entry {
        kind: POSTGRES,
        js: NONE,
        py: NONE,
        go: &["github.com/jackc/pgx", "github.com/lib/pq"],
        java: &["org.postgresql"],
    },
    Entry {
        kind: kind("mysql", "MySQL database", NodeRole::Database, "MySQL"),
        js: &["mysql", "mysql2"],
        py: &["pymysql", "mysql.connector", "MySQLdb", "aiomysql"],
        go: &["github.com/go-sql-driver/mysql"],
        java: NONE,
    },
    Entry {
        kind: kind("sqlite", "SQLite database", NodeRole::Database, "SQLite"),
        js: &["sqlite3", "better-sqlite3", "sqlite"],
        py: &["sqlite3", "aiosqlite"],
        go: &["github.com/mattn/go-sqlite3", "modernc.org/sqlite"],
        java: NONE,
    },
    Entry {
        kind: kind("mongodb", "MongoDB database", NodeRole::Database, "MongoDB"),
        js: &["mongodb", "mongoose"],
        py: &["pymongo", "motor"],
        go: &["go.mongodb.org/mongo-driver"],
        java: NONE,
    },
    Entry {
        kind: OutsideKind {
            tech: "SQL (ORM)",
            ..SQL
        },
        js: &[
            "@prisma/client",
            "typeorm",
            "sequelize",
            "knex",
            "drizzle-orm",
            "kysely",
        ],
        py: &["sqlalchemy", "django.db", "peewee", "sqlmodel", "tortoise"],
        go: &["gorm.io/gorm", "github.com/jmoiron/sqlx", "entgo.io/ent"],
        java: NONE,
    },
    Entry {
        kind: SQL,
        js: NONE,
        py: NONE,
        go: &["database/sql"],
        java: &[
            "java.sql",
            "javax.sql",
            "jakarta.persistence",
            "org.hibernate",
            "org.springframework.data.jpa",
        ],
    },
    Entry {
        kind: kind("dynamodb", "DynamoDB table", NodeRole::Database, "DynamoDB"),
        js: &["@aws-sdk/client-dynamodb", "@aws-sdk/lib-dynamodb"],
        py: NONE,
        go: NONE,
        java: NONE,
    },
    Entry {
        kind: kind(
            "elasticsearch",
            "Search index",
            NodeRole::Database,
            "Elasticsearch",
        ),
        js: &["@elastic/elasticsearch"],
        py: &["elasticsearch"],
        go: &["github.com/elastic/go-elasticsearch"],
        java: NONE,
    },
    // caches
    Entry {
        kind: kind("redis", "Redis", NodeRole::Cache, "Redis"),
        js: &["redis", "ioredis", "@upstash/redis"],
        py: &["redis", "aioredis"],
        go: &[
            "github.com/redis/go-redis",
            "github.com/go-redis/redis",
            "github.com/gomodule/redigo",
        ],
        java: &[
            "org.springframework.data.redis",
            "redis.clients.jedis",
            "io.lettuce.core",
        ],
    },
    Entry {
        kind: kind("memcached", "Memcached", NodeRole::Cache, "Memcached"),
        js: &["memjs"],
        py: &["pymemcache", "memcache"],
        go: &["github.com/bradfitz/gomemcache"],
        java: NONE,
    },
    // queues and event streams
    Entry {
        kind: kind("kafka", "Kafka topics", NodeRole::Queue, "Kafka"),
        js: &["kafkajs"],
        py: &["kafka", "confluent_kafka", "aiokafka"],
        go: &[
            "github.com/segmentio/kafka-go",
            "github.com/Shopify/sarama",
            "github.com/IBM/sarama",
        ],
        java: &["org.apache.kafka", "org.springframework.kafka"],
    },
    Entry {
        kind: kind("rabbitmq", "RabbitMQ queues", NodeRole::Queue, "RabbitMQ"),
        js: &["amqplib", "amqp-connection-manager"],
        py: &["pika", "aio_pika", "kombu"],
        go: &[
            "github.com/rabbitmq/amqp091-go",
            "github.com/streadway/amqp",
        ],
        java: NONE,
    },
    Entry {
        kind: kind("sqs", "SQS queue", NodeRole::Queue, "Amazon SQS"),
        js: &["@aws-sdk/client-sqs"],
        py: NONE,
        go: NONE,
        java: NONE,
    },
    Entry {
        kind: kind("job-queue", "Job queue", NodeRole::Queue, "Redis queue"),
        js: &["bullmq", "bull", "bee-queue"],
        py: &["celery", "rq", "dramatiq"],
        go: NONE,
        java: NONE,
    },
    Entry {
        kind: kind("nats", "NATS", NodeRole::Queue, "NATS"),
        js: &["nats"],
        py: &["nats"],
        go: &["github.com/nats-io/nats.go"],
        java: NONE,
    },
    Entry {
        kind: kind(
            "pubsub",
            "Pub/Sub topics",
            NodeRole::Queue,
            "Google Pub/Sub",
        ),
        js: &["@google-cloud/pubsub"],
        py: &["google.cloud.pubsub", "google.cloud.pubsub_v1"],
        go: &["cloud.google.com/go/pubsub"],
        java: NONE,
    },
    // file stores
    Entry {
        kind: kind(
            "object-storage",
            "File storage",
            NodeRole::Storage,
            "Amazon S3",
        ),
        js: &["@aws-sdk/client-s3"],
        py: NONE,
        go: &["github.com/aws/aws-sdk-go-v2/service/s3"],
        java: NONE,
    },
    Entry {
        kind: kind(
            "object-storage",
            "File storage",
            NodeRole::Storage,
            "Cloud Storage",
        ),
        js: &["@google-cloud/storage"],
        py: &["google.cloud.storage"],
        go: &["cloud.google.com/go/storage"],
        java: NONE,
    },
    Entry {
        kind: kind("aws", "AWS services", NodeRole::External, "AWS SDK"),
        js: &["aws-sdk"],
        py: &["boto3", "botocore", "aioboto3"],
        go: &["github.com/aws/aws-sdk-go"],
        java: NONE,
    },
    // other systems' APIs
    Entry {
        kind: kind("http-api", "Outside HTTP API", NodeRole::External, "HTTP"),
        js: &["axios", "node-fetch", "got", "undici", "ky", "superagent"],
        py: &["requests", "httpx", "aiohttp", "urllib3"],
        go: &["github.com/go-resty/resty"],
        java: &[
            "java.net.http",
            "org.springframework.web.client",
            "org.springframework.web.reactive.function.client",
        ],
    },
    Entry {
        kind: kind("grpc", "gRPC service", NodeRole::External, "gRPC"),
        js: &["@grpc/grpc-js"],
        py: &["grpc"],
        go: &["google.golang.org/grpc"],
        java: NONE,
    },
    Entry {
        kind: kind("stripe", "Stripe", NodeRole::External, "payments API"),
        js: &["stripe"],
        py: &["stripe"],
        go: &["github.com/stripe/stripe-go"],
        java: NONE,
    },
    Entry {
        kind: kind("twilio", "Twilio", NodeRole::External, "SMS API"),
        js: &["twilio"],
        py: &["twilio"],
        go: NONE,
        java: NONE,
    },
    Entry {
        kind: kind("sendgrid", "SendGrid", NodeRole::External, "email API"),
        js: &["@sendgrid/mail"],
        py: &["sendgrid"],
        go: NONE,
        java: NONE,
    },
    Entry {
        kind: kind("slack", "Slack", NodeRole::External, "Slack API"),
        js: &["@slack/web-api", "@slack/bolt"],
        py: &["slack_sdk", "slack_bolt"],
        go: &["github.com/slack-go/slack"],
        java: NONE,
    },
    Entry {
        kind: kind("openai", "OpenAI", NodeRole::External, "LLM API"),
        js: &["openai"],
        py: &["openai"],
        go: &["github.com/sashabaranov/go-openai"],
        java: NONE,
    },
    Entry {
        kind: kind("anthropic", "Claude API", NodeRole::External, "LLM API"),
        js: &["@anthropic-ai/sdk"],
        py: &["anthropic"],
        go: &["github.com/anthropics/anthropic-sdk-go"],
        java: NONE,
    },
    Entry {
        kind: kind("github-api", "GitHub", NodeRole::External, "GitHub API"),
        js: &["@octokit/rest", "@octokit/core", "octokit"],
        py: &["github"],
        go: &["github.com/google/go-github"],
        java: NONE,
    },
    Entry {
        kind: kind("sentry", "Sentry", NodeRole::External, "error tracking"),
        js: &["@sentry/node"],
        py: &["sentry_sdk"],
        go: &["github.com/getsentry/sentry-go"],
        java: NONE,
    },
    // how people and programs reach the project
    Entry {
        kind: CLIENTS,
        js: &[
            "express",
            "fastify",
            "koa",
            "hono",
            "@nestjs/core",
            "@hapi/hapi",
            "restify",
            "next",
        ],
        py: &[
            "flask",
            "fastapi",
            "django",
            "starlette",
            "aiohttp.web",
            "tornado",
            "sanic",
            "bottle",
            "falcon",
        ],
        go: &[
            "github.com/gin-gonic/gin",
            "github.com/labstack/echo",
            "github.com/go-chi/chi",
            "github.com/gorilla/mux",
            "github.com/gofiber/fiber",
        ],
        java: &[
            "org.springframework.web.bind.annotation",
            "org.springframework.web.servlet",
            "org.springframework.boot.web",
        ],
    },
    Entry {
        kind: USER,
        js: &["commander", "yargs", "cac", "meow", "oclif", "@oclif/core"],
        py: &["argparse", "click", "typer", "fire", "docopt"],
        go: &["github.com/spf13/cobra", "github.com/urfave/cli", "flag"],
        java: NONE,
    },
];

/// `CATALOG.find((entry) => entry.slug === "clients")`.
const CLIENTS: OutsideKind = OutsideKind {
    slug: "clients",
    label: "Clients",
    role: NodeRole::Person,
    tech: "HTTP",
    inbound: true,
};
/// `CATALOG.find((entry) => entry.slug === "user")`.
const USER: OutsideKind = OutsideKind {
    slug: "user",
    label: "User at the terminal",
    role: NodeRole::Person,
    tech: "command line",
    inbound: true,
};

/// `FAMILY[language]`.
pub fn family_of(language: &str) -> Option<Family> {
    match language {
        "typescript" | "tsx" | "javascript" => Some(Family::Js),
        "python" => Some(Family::Py),
        "go" => Some(Family::Go),
        "java" => Some(Family::Java),
        _ => None,
    }
}

/// `module` is `name`, or inside it (`name/sub` for js and go, `name.sub` for python and Java).
fn within(module: &str, name: &str, family: Family) -> bool {
    if module == name {
        return true;
    }
    let sep = if matches!(family, Family::Py | Family::Java) {
        '.'
    } else {
        '/'
    };
    module
        .strip_prefix(name)
        .is_some_and(|rest| rest.starts_with(sep))
}

fn lookup(module: &str, family: Family) -> Option<OutsideKind> {
    // a relative import is the project's own code
    if module.starts_with('.') || module.starts_with('/') {
        return None;
    }
    // `node:http` is Node's own; aiohttp.web is a server even though aiohttp is a client: the longest name wins
    let mut best: Option<(&Entry, usize)> = None;
    for entry in CATALOG {
        for name in entry.names(family) {
            let length = xpl_core::util::utf16_len(name);
            if within(module, name, family) && best.is_none_or(|(_, longest)| length > longest) {
                best = Some((entry, length));
            }
        }
    }
    best.map(|(entry, _)| entry.kind)
}

static JS_IMPORTS: LazyLock<[Regex; 5]> = LazyLock::new(|| {
    [
        js_regex(r#"^{S}*import{S}+(?:type{S}+)?[^'"]*?{S}from{S}*['"]([^'"]+)['"]"#),
        js_regex(r#"^{S}*import{S}*['"]([^'"]+)['"]"#),
        js_regex(r#"^{S}*export{S}+[^'"]*?{S}from{S}*['"]([^'"]+)['"]"#),
        js_regex(r#"(?-u:\b)require\({S}*['"]([^'"]+)['"]{S}*\)"#),
        js_regex(r#"(?-u:\b)import\({S}*['"]([^'"]+)['"]{S}*\)"#),
    ]
});
static PY_IMPORT: LazyLock<Regex> =
    LazyLock::new(|| js_regex(r"^{S}*import{S}+([\w.]+(?:{S}*,{S}*[\w.]+)*)"));
static PY_FROM: LazyLock<Regex> =
    LazyLock::new(|| js_regex(r"^{S}*from{S}+([\w.]+){S}+import(?-u:\b)"));
static GO_SPEC: LazyLock<Regex> = LazyLock::new(|| js_regex(r#"^{S}*(?:[\w.]+{S}+)?"([^"]+)""#));
static JAVA_IMPORT: LazyLock<Regex> =
    LazyLock::new(|| js_regex(r"^{S}*import{S}+(?:static{S}+)?([\w.]+)(?:\.\*)?{S}*;"));
static GO_BLOCK_END: LazyLock<Regex> = LazyLock::new(|| js_regex(r"^{S}*\)"));
static GO_BLOCK_START: LazyLock<Regex> = LazyLock::new(|| js_regex(r"^{S}*import{S}*\({S}*$"));
static GO_IMPORT: LazyLock<Regex> =
    LazyLock::new(|| js_regex(r#"^{S}*import{S}+(?:[\w.]+{S}+)?"([^"]+)""#));

/// Each line with its comments blanked out: from `//` to the end of the line, and block comments across lines. Quoted
/// strings on one line are kept whole, so a glob in a string opens no comment. A JSDoc `@example` that shows
/// `import ky from 'ky'` is documentation, not an import.
fn without_comments<S: AsRef<str>>(lines: &[S]) -> Vec<String> {
    let mut block = false;
    lines
        .iter()
        .map(|text| {
            let text = text.as_ref();
            let chars: Vec<char> = text.chars().collect();
            let mut out = String::with_capacity(text.len());
            let mut quote: Option<char> = None;
            let mut i = 0;
            while i < chars.len() {
                let c = chars[i];
                let next = chars.get(i + 1).copied();
                if block {
                    if c == '*' && next == Some('/') {
                        block = false;
                        i += 1;
                    }
                    i += 1;
                    continue;
                }
                if let Some(q) = quote {
                    out.push(c);
                    if c == '\\' {
                        i += 1;
                        if let Some(escaped) = chars.get(i) {
                            out.push(*escaped);
                        }
                    } else if c == q {
                        quote = None;
                    }
                    i += 1;
                    continue;
                }
                if c == '/' && next == Some('/') {
                    break;
                }
                if c == '/' && next == Some('*') {
                    block = true;
                    i += 2;
                    continue;
                }
                if c == '"' || c == '\'' || c == '`' {
                    quote = Some(c);
                }
                out.push(c);
                i += 1;
            }
            out
        })
        .collect()
}

/// Python lines inside a triple-quoted string (a docstring that shows `>>> import x`) blanked out.
fn without_docstrings<S: AsRef<str>>(lines: &[S]) -> Vec<String> {
    let mut open: Option<&str> = None;
    lines
        .iter()
        .map(|text| {
            let text = text.as_ref();
            let inside = open.is_some();
            // `text.matchAll(/"""|'''/g)`
            let mut at = 0;
            while at + 3 <= text.len() {
                let quote = match &text.as_bytes()[at..at + 3] {
                    b"\"\"\"" => "\"\"\"",
                    b"'''" => "'''",
                    _ => {
                        at += 1;
                        continue;
                    }
                };
                match open {
                    None => open = Some(quote),
                    Some(o) if o == quote => open = None,
                    Some(_) => {}
                }
                at += 3;
            }
            if inside {
                String::new()
            } else {
                text.to_string()
            }
        })
        .collect()
}

/// One import: the module and its 1-based line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Import {
    pub module: String,
    pub line: i64,
}

/// The modules a file imports, each with its 1-based line. Imports inside comments and docstrings do not count.
pub fn imports_of<S: AsRef<str>>(source: &[S], family: Family) -> Vec<Import> {
    let mut out = Vec::new();
    let lines = if family == Family::Py {
        without_docstrings(source)
    } else {
        without_comments(source)
    };
    let mut go_block = false;
    for (i, text) in lines.iter().enumerate() {
        let line = i as i64 + 1;
        let push = |out: &mut Vec<Import>, module: &str| {
            out.push(Import {
                module: module.to_string(),
                line,
            })
        };
        match family {
            Family::Js => {
                if let Some(m) = JS_IMPORTS.iter().find_map(|re| re.captures(text)) {
                    push(&mut out, &m[1]);
                }
            }
            Family::Py => {
                if let Some(from) = PY_FROM.captures(text) {
                    push(&mut out, &from[1]);
                } else if let Some(plain) = PY_IMPORT.captures(text) {
                    for name in plain[1].split(',') {
                        push(&mut out, js_trim(name));
                    }
                }
            }
            Family::Java => {
                if let Some(imported) = JAVA_IMPORT.captures(text) {
                    push(&mut out, &imported[1]);
                }
            }
            Family::Go => {
                if go_block {
                    if GO_BLOCK_END.is_match(text) {
                        go_block = false;
                    } else if let Some(m) = GO_SPEC.captures(text) {
                        push(&mut out, &m[1]);
                    }
                } else if GO_BLOCK_START.is_match(text) {
                    go_block = true;
                } else if let Some(m) = GO_IMPORT.captures(text) {
                    push(&mut out, &m[1]);
                }
            }
        }
    }
    out
}

/// A standard-library web server: the modules that serve HTTP, and the call that starts the server. The import alone
/// proves nothing (`net/http` is also a client), so a file counts only when it also starts a server.
fn server_starts(family: Family) -> Option<(&'static [&'static str], &'static Regex)> {
    static GO: LazyLock<Regex> =
        LazyLock::new(|| js_regex(r"\.(?:ListenAndServe|ListenAndServeTLS|Serve|ServeTLS){S}*\("));
    static JS: LazyLock<Regex> = LazyLock::new(|| js_regex(r"(?-u:\b)createServer{S}*\("));
    static PY: LazyLock<Regex> = LazyLock::new(|| {
        js_regex(r"(?-u:\b)(?:serve_forever|make_server|(?:Threading)?HTTPServer){S}*\(")
    });
    match family {
        Family::Go => Some((&["net/http"], &GO)),
        Family::Js => Some((
            &[
                "http",
                "https",
                "http2",
                "node:http",
                "node:https",
                "node:http2",
            ],
            &JS,
        )),
        Family::Py => Some((
            &["http.server", "wsgiref.simple_server", "socketserver"],
            &PY,
        )),
        Family::Java => None,
    }
}

/// The first line of `lines` (comments blanked) that starts a standard-library web server, with what it called.
fn server_start<S: AsRef<str>>(lines: &[S], family: Family) -> Option<(i64, String)> {
    static TRIM: LazyLock<Regex> = LazyLock::new(|| js_regex(r"^[.{S}]+|[{S}(]+$"));
    let (modules, start) = server_starts(family)?;
    if !imports_of(lines, family)
        .iter()
        .any(|i| modules.contains(&i.module.as_str()))
    {
        return None;
    }
    let code = if family == Family::Py {
        without_docstrings(lines)
    } else {
        without_comments(lines)
    };
    for (i, text) in code.iter().enumerate() {
        if let Some(m) = start.find(text) {
            return Some((i as i64 + 1, TRIM.replace_all(m.as_str(), "").into_owned()));
        }
    }
    None
}

/// The lines of a file as a list (`texts.lines(file)`).
fn lines_of(texts: &TextCache, file: &str) -> Option<Vec<String>> {
    texts
        .lines(file)
        .map(|text| text.lines().map(str::to_string).collect())
}

/// The outside systems the code files import, by slug, most used first (then by name). `is_code` says which files
/// count (not tests, examples or docs). At most `max_sites` sites per system are kept, in path order. A file that
/// starts a standard-library web server (`http.ListenAndServe`, `createServer`, `serve_forever`) adds the inbound
/// Clients, at the line that starts it.
///
/// `Err` is the `TypeError` TypeScript throws for a `package.json` that holds `null` (`declared_entry`).
pub fn find_outside_systems(
    model: &IndexModel,
    texts: &TextCache,
    is_code: &dyn Fn(&str) -> bool,
    max_sites: usize,
) -> Result<Vec<OutsideSystem>, Error> {
    static COMMAND: LazyLock<Regex> = LazyLock::new(|| {
        js_regex(
            r"(?:(?-u:\b)(?:ArgumentParser|Typer|Fire){S}*\(|@(?:[\w.]+\.)?(?:command|group)(?-u:\b)|\.(?:parse_args|parseArgs|Execute|execute|command|add_command){S}*\(|(?-u:\b)cobra\.Command{S}*\{)",
        )
    });
    let mut found: IndexMap<String, (OutsideSystem, IndexSet<String>)> = IndexMap::new();
    let own = own_modules(model, texts);
    let mut files: Vec<&str> = model
        .files()
        .iter()
        .map(|f| f.path.as_str())
        .filter(|path| is_code(path))
        .collect();
    files.sort_by(|a, b| cmp(a, b));
    for file in files {
        let family = model
            .file(file)
            .and_then(|f| family_of(f.language.as_str()));
        let Some(family) = family else { continue };
        let Some(lines) = lines_of(texts, file) else {
            continue;
        };
        let mut command: Option<bool> = None;
        for Import { module, line } in imports_of(&lines, family) {
            // a package importing itself (chi's middleware imports chi) is not an outside system
            if own.iter().any(|name| within(&module, name, family)) {
                continue;
            }
            let Some(kind) = lookup(&module, family) else {
                continue;
            };
            // A CLI dependency alone can be a helper in a framework/library. Require a command definition
            // or parser entry point before suggesting a terminal user; the resulting role is still a hint.
            if kind.slug == "user"
                && !*command
                    .get_or_insert_with(|| lines.iter().any(|source| COMMAND.is_match(source)))
            {
                continue;
            }
            let existed = found.contains_key(kind.slug);
            let (system, files) = found
                .entry(kind.slug.to_string())
                .or_insert_with(|| (OutsideSystem::of(&kind, Vec::new()), IndexSet::new()));
            if existed && system.tech != kind.tech && !system.tech.contains(kind.tech) {
                // pg and an ORM both say "a database": keep both names
                system.tech = format!("{}, {}", system.tech, kind.tech);
            }
            files.insert(file.to_string());
            if system.sites.len() < max_sites && !system.sites.iter().any(|s| s.file == file) {
                system.sites.push(Site {
                    file: file.to_string(),
                    line,
                    module,
                });
            }
        }
        let start = if found.contains_key(CLIENTS.slug) {
            None
        } else {
            server_start(&lines, family)
        };
        if let Some((line, module)) = start {
            let sites = vec![Site {
                file: file.to_string(),
                line,
                module,
            }];
            found.insert(
                CLIENTS.slug.to_string(),
                (
                    OutsideSystem::of(&CLIENTS, sites),
                    IndexSet::from([file.to_string()]),
                ),
            );
        }
    }
    // A package.json `bin` is a command run at the terminal, whatever parses its arguments (`node:util` `parseArgs` is
    // no import of a framework); a JS program has no `main` an Operator could start. A library's bin is a secondary tool.
    let program = if found.contains_key(USER.slug) || declared_library(model, texts) {
        None
    } else {
        declared_entry(model, texts, is_code, &[DeclaredKey::Bin])?
    };
    if let Some(program) = program {
        let module = program
            .how
            .strip_prefix("the ")
            .unwrap_or(&program.how)
            .to_string();
        // where the declared file calls the function the program starts at, and that function (the declared file can be
        // too small to be a part of a map: a `main.ts` that only calls `run`)
        let call = model
            .refs_from(&model.module_scope_id(&program.file))
            .iter()
            .find(|r| r.kind == ReferenceKind::Call && r.to == program.symbol.id);
        let file = &program.symbol.file;
        let mut sites = Vec::new();
        if let Some(call) = call {
            if *file != program.file {
                sites.push(Site {
                    file: program.file.clone(),
                    line: call.site.start_line,
                    module: module.clone(),
                });
            }
        }
        sites.push(Site {
            file: file.clone(),
            line: program.symbol.range.start_line,
            module,
        });
        let files: IndexSet<String> = sites.iter().map(|s| s.file.clone()).collect();
        found.insert(
            USER.slug.to_string(),
            (OutsideSystem::of(&USER, sites), files),
        );
    }
    let mut systems: Vec<(OutsideSystem, IndexSet<String>)> = found.into_values().collect();
    systems.sort_by(|a, b| {
        b.1.len()
            .cmp(&a.1.len())
            .then_with(|| locale_compare(&a.0.label, &b.0.label))
    });
    Ok(systems.into_iter().map(|(system, _)| system).collect())
}

/// `JSON.parse(text)`: `None` when it throws.
fn parse_json(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok()
}

/// `value.key` on what `JSON.parse` returned: `Err` for `null` (a `TypeError`), `None` for a missing key or a
/// value that has no such property.
fn property<'v>(value: &'v Value, key: &str) -> Result<Option<&'v Value>, Error> {
    match value {
        Value::Null => Err(Error::new(format!(
            "Cannot read properties of null (reading '{key}')"
        ))),
        Value::Object(map) => Ok(map.get(key)),
        _ => Ok(None),
    }
}

/// `value?.key`: `None` for `null` too.
fn optional_property<'v>(value: Option<&'v Value>, key: &str) -> Option<&'v Value> {
    match value? {
        Value::Object(map) => map.get(key),
        _ => None,
    }
}

/// The module names the repository's own code is imported by: the `name` of each package.json, the name in each
/// pyproject.toml and the top-level Python packages (folders with an `__init__.py`), the `module` of each go.mod.
/// An import of one of them is the project itself, or another package of the same repository.
pub fn own_modules(model: &IndexModel, texts: &TextCache) -> Vec<String> {
    static PY_NAME: LazyLock<Regex> =
        LazyLock::new(|| js_regex(r#"\A{S}*name{S}*={S}*["']([^"']+)["']"#));
    static PARENT: LazyLock<Regex> =
        LazyLock::new(|| js_regex(r"<parent(?-u:\b)[^>]*>(?s:.)*?</parent>"));
    static GROUP_ID: LazyLock<Regex> =
        LazyLock::new(|| js_regex(r"<groupId>{S}*([^<{S}]+){S}*</groupId>"));
    static GO_MODULE: LazyLock<Regex> = LazyLock::new(|| js_regex(r"\A{S}*module{S}+({NOT_S}+)"));
    static JAVA_PACKAGE: LazyLock<Regex> =
        LazyLock::new(|| js_regex(r"\A{S}*package{S}+([\w.]+){S}*;"));
    let mut names: IndexSet<String> = IndexSet::new();
    let paths: Vec<&str> = model.files().iter().map(|f| f.path.as_str()).collect();
    for path in paths.iter().copied().filter(|p| is_manifest(p)) {
        let Some(text) = texts.text(path) else {
            continue;
        };
        let text = text.as_str();
        if path.ends_with("package.json") {
            // not JSON: no name
            if let Some(Value::Object(json)) = parse_json(text) {
                if let Some(Value::String(name)) = json.get("name") {
                    if !name.is_empty() {
                        names.insert(name.clone());
                    }
                }
            }
        } else if path.ends_with("pyproject.toml") {
            if let Some((_, caps)) = js_multiline_first(&PY_NAME, text) {
                names.insert(caps[1].replace(['-', '.'], "_").to_lowercase());
            }
        } else if path.ends_with("pom.xml") {
            // A parent POM names a dependency, not this project's Java package.
            let project = PARENT.replace_all(text, "");
            if let Some(caps) = GROUP_ID.captures(&project) {
                names.insert(caps[1].to_string());
            }
        } else if let Some((_, caps)) = js_multiline_first(&GO_MODULE, text) {
            names.insert(caps[1].to_string());
        }
    }
    let inits: IndexSet<&str> = paths
        .iter()
        .filter(|p| **p == "__init__.py" || p.ends_with("/__init__.py"))
        .map(|p| &p[..p.len().saturating_sub("/__init__.py".len())])
        .collect();
    for dir in &inits {
        if dir.is_empty() {
            continue;
        }
        let (parent, name) = match dir.rfind('/') {
            Some(slash) => (&dir[..slash], &dir[slash + 1..]),
            None => ("", *dir),
        };
        if !inits.contains(parent) {
            names.insert(name.to_string());
        }
    }
    // Java packages, not source directories, define the namespace. The common prefix excludes this
    // repository's own imports in a multi-module project such as Spring Framework.
    let java_packages: Vec<String> = paths
        .iter()
        .filter(|path| path.ends_with(".java") && !is_java_test(path))
        .filter_map(|path| {
            let text = texts.text(path);
            let source: Vec<&str> = text
                .as_ref()
                .map_or("", |t| t.as_str())
                .split('\n')
                .collect();
            let code = without_comments(&source).join("\n");
            js_multiline_first(&JAVA_PACKAGE, &code).map(|(_, caps)| caps[1].to_string())
        })
        .collect();
    if let Some((first, rest)) = java_packages.split_first() {
        let mut parts: Vec<&str> = first.split('.').collect();
        for name in rest {
            let next: Vec<&str> = name.split('.').collect();
            while !parts.is_empty()
                && parts
                    .iter()
                    .enumerate()
                    .any(|(i, part)| next.get(i) != Some(part))
            {
                parts.pop();
            }
        }
        if parts.len() >= 2 {
            names.insert(parts.join("."));
        }
    }
    names.into_iter().collect()
}

/// `MANIFESTS.test(path)`: manifest files that name a package, at any depth (a monorepo has one per package).
fn is_manifest(path: &str) -> bool {
    ["package.json", "pyproject.toml", "go.mod", "pom.xml"]
        .iter()
        .any(|name| path == *name || path.strip_suffix(name).is_some_and(|d| d.ends_with('/')))
}

/// `/(?:^|\/)src\/test\//.test(path)`.
fn is_java_test(path: &str) -> bool {
    path.starts_with("src/test/") || path.contains("/src/test/")
}

/// Is the project a library: it has package metadata, and nothing in it is a program people run (no `bin` or `start`
/// script in package.json, no scripts in pyproject.toml or setup.py, no `__main__.py`, no Go `package main`, no script with a
/// `#!` line among the code files)? A library's main user is the code of an app that calls it.
pub fn is_library<S: AsRef<str>>(model: &IndexModel, texts: &TextCache, code_files: &[S]) -> bool {
    static SCRIPTS: LazyLock<Regex> = LazyLock::new(|| {
        js_regex(r"\A{S}*\[(?:project\.(?:gui-)?scripts|tool\.poetry\.scripts)\]")
    });
    static SETUP: LazyLock<Regex> = LazyLock::new(|| js_regex(r"entry_points|scripts{S}*="));
    static PACKAGE_MAIN: LazyLock<Regex> = LazyLock::new(|| js_regex(r"^package main(?-u:\b)"));
    let root = &model.dir_children("").files;
    let text = |file: &str| {
        if root.iter().any(|f| f == file) {
            texts.text(file)
        } else {
            None
        }
    };
    let pkg = text("package.json");
    let pyproject = text("pyproject.toml");
    let setup = text("setup.py");
    let gomod = text("go.mod");
    if pkg.is_none() && pyproject.is_none() && setup.is_none() && gomod.is_none() {
        return false;
    }
    // Frameworks and libraries can ship secondary CLI tools. Their declared purpose takes precedence
    // over those entry points when drafting the primary application-facing relationship.
    if declared_library(model, texts) {
        return true;
    }
    if let Some(pkg) = &pkg {
        let Some(json) = parse_json(pkg.as_str()) else {
            return false;
        };
        // `json.bin` throws on `null`, inside the `try`
        let Ok(bin) = property(&json, "bin") else {
            return false;
        };
        let scripts = property(&json, "scripts").ok().flatten();
        if bin.is_some() || optional_property(scripts, "start").is_some() {
            return false;
        }
    }
    if pyproject
        .as_ref()
        .is_some_and(|text| js_multiline_first(&SCRIPTS, text.as_str()).is_some())
    {
        return false;
    }
    if setup
        .as_ref()
        .is_some_and(|text| SETUP.is_match(text.as_str()))
    {
        return false;
    }
    for file in code_files {
        let file = file.as_ref();
        if file == "__main__.py" || file.ends_with("/__main__.py") {
            return false;
        }
        let head: Vec<String> = texts
            .lines(file)
            .map(|text| text.slice(0, 40).into_iter().map(str::to_string).collect())
            .unwrap_or_default();
        if head.first().is_some_and(|line| line.starts_with("#!")) {
            return false;
        }
        let go = model
            .file(file)
            .is_some_and(|f| f.language.as_str() == "go");
        if go && head.iter().any(|line| PACKAGE_MAIN.is_match(line)) {
            return false;
        }
    }
    true
}

/// `/^readme(?:\.[a-z]+)?$/i.test(file)`.
pub(crate) fn is_readme(file: &str) -> bool {
    static README: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?i-u:readme(?:\.[a-z]+)?)$").expect("a valid pattern"));
    README.is_match(file)
}

/// A declared primary purpose can coexist with a secondary command-line tool.
pub fn declared_library(model: &IndexModel, texts: &TextCache) -> bool {
    static PURPOSE: LazyLock<Regex> = LazyLock::new(|| {
        js_regex(
            r"(?-u:\b)(?i-u:is|a|an){S}+(?:(?i-u:small|simple|lightweight|web|application|WSGI|HTTP|Python|TypeScript|JavaScript|Go|client|routing){S}+){0,6}(?i-u:library|framework)(?-u:\b)",
        )
    });
    let readme = model
        .dir_children("")
        .files
        .iter()
        .find(|file| is_readme(file));
    readme.is_some_and(|readme| {
        let text = texts.text(readme);
        let text = text.as_ref().map_or("", |t| t.as_str());
        PURPOSE.is_match(utf16_slice(text, 0, 2000))
    })
}

/// What `readme_usage` finds: the 1-based line of the import, and the names the block uses from there on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReadmeUsage {
    pub line: i64,
    pub names: Vec<String>,
}

/// The first line of a README code block that imports the project (`import ky from 'ky'`, `from itsdangerous import
/// ...`, a Go import path), 1-based, and the names the block uses from there on, in order (`ky`, `post`, ...);
/// `None` when no block does. It shows what the code of an app writes.
pub fn readme_usage<S: AsRef<str>, O: AsRef<str>>(lines: &[S], own: &[O]) -> Option<ReadmeUsage> {
    static FENCE: LazyLock<Regex> = LazyLock::new(|| js_regex(r"^{S}*(?:```|~~~)"));
    // `/(["'`])(?:\\.|(?!\1).)*\1/g`: the regex crate finds the match a backtracking engine finds
    static STRING: LazyLock<Regex> = LazyLock::new(|| {
        js_regex(
            r#""(?:\\{DOT}|[^"\n\r\u{2028}\u{2029}])*"|'(?:\\{DOT}|[^'\n\r\u{2028}\u{2029}])*'|`(?:\\{DOT}|[^`\n\r\u{2028}\u{2029}])*`"#,
        )
    });
    static NAME: LazyLock<Regex> = LazyLock::new(|| js_regex(r"[A-Za-z_][A-Za-z0-9_]*"));
    let mut start: Option<usize> = None;
    for (i, line) in lines.iter().enumerate() {
        if !FENCE.is_match(line.as_ref()) {
            continue;
        }
        let Some(from) = start else {
            start = Some(i + 1);
            continue;
        };
        let block = &lines[from.min(i)..i];
        for family in [Family::Js, Family::Py, Family::Go, Family::Java] {
            let hit = imports_of(block, family).into_iter().find(|import| {
                own.iter()
                    .any(|name| within(&import.module, name.as_ref(), family))
            });
            if let Some(hit) = hit {
                // the code after the import, without its strings (a URL, an import path)
                let after: Vec<&str> = block[(hit.line - 1) as usize..]
                    .iter()
                    .map(|l| l.as_ref())
                    .collect();
                let rest = STRING.replace_all(&after.join("\n"), "").into_owned();
                let names: IndexSet<&str> = NAME.find_iter(&rest).map(|m| m.as_str()).collect();
                return Some(ReadmeUsage {
                    line: from as i64 + hit.line,
                    names: names.into_iter().map(str::to_string).collect(),
                });
            }
        }
        start = None;
    }
    None
}

/// The folders that hold the packages of a JS/TS monorepo: the parents of the `dir/*` patterns of the root
/// `pnpm-workspace.yaml` (`packages:`) and of the root package.json's `workspaces` (an array, or `{packages}`).
/// `packages/*` gives `packages`; a pattern that names one package, or a negation, gives nothing.
pub fn workspace_parents(texts: &TextCache) -> Vec<String> {
    static PACKAGES: LazyLock<Regex> = LazyLock::new(|| js_regex(r"^packages{S}*:"));
    static TOP: LazyLock<Regex> = LazyLock::new(|| js_regex(r"^{NOT_S}"));
    static ITEM: LazyLock<Regex> =
        LazyLock::new(|| js_regex(r#"^{S}*-{S}*["']?([^"'#]+?)["']?{S}*(?:#{DOT}*)?$"#));
    static PARENT: LazyLock<Regex> = LazyLock::new(|| js_regex(r"^(?:\./)?([^!*][^*]*?)/\*{1,2}$"));
    let mut patterns: Vec<String> = Vec::new();
    if let Some(pnpm) = texts.text("pnpm-workspace.yaml") {
        let mut in_packages = false;
        for line in pnpm.as_str().split('\n') {
            if PACKAGES.is_match(line) {
                in_packages = true;
            } else if TOP.is_match(line) {
                in_packages = false;
            } else if in_packages {
                if let Some(item) = ITEM.captures(line) {
                    if !item[1].is_empty() {
                        patterns.push(item[1].to_string());
                    }
                }
            }
        }
    }
    if let Some(pkg) = texts.text("package.json") {
        // not JSON: no workspaces (a `null` throws inside the `try`)
        if let Some(Ok(workspaces)) =
            parse_json(pkg.as_str()).map(|json| property(&json, "workspaces").map(|w| w.cloned()))
        {
            let list = match &workspaces {
                Some(Value::Array(_)) => workspaces.as_ref(),
                other => optional_property(other.as_ref(), "packages"),
            };
            if let Some(Value::Array(list)) = list {
                for p in list {
                    if let Value::String(p) = p {
                        patterns.push(p.clone());
                    }
                }
            }
        }
    }
    let mut parents: IndexSet<String> = IndexSet::new();
    for pattern in &patterns {
        if let Some(m) = PARENT.captures(js_trim(pattern)) {
            parents.insert(m[1].to_string());
        }
    }
    let mut out: Vec<String> = parents.into_iter().collect();
    out.sort_by(|a, b| cmp(a, b));
    out
}

// ─── Where the project says it starts ───────────────────────────────────────────────────────────

/// The manifest fields that declare an entry: a program people run (`bin`, Python scripts), or the API of a library
/// (`exports`, `main`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeclaredKey {
    Bin,
    ProjectScripts,
    Exports,
    Main,
}

impl DeclaredKey {
    pub fn as_str(self) -> &'static str {
        match self {
            DeclaredKey::Bin => "bin",
            DeclaredKey::ProjectScripts => "[project.scripts]",
            DeclaredKey::Exports => "exports",
            DeclaredKey::Main => "main",
        }
    }
}

impl Serialize for DeclaredKey {
    fn serialize<Z: serde::Serializer>(&self, serializer: Z) -> Result<Z::Ok, Z::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// An entry a manifest declares: the source file it names, the function it names (Python scripts), and where.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Declared {
    file: String,
    name: Option<String>,
    key: DeclaredKey,
    /// Where it is declared, for a note: "the `bin` of `packages/cli/package.json`".
    how: String,
}

/// An entry a manifest declares, as the indexed function or method a path starts at.
#[derive(Clone, Debug, PartialEq)]
pub struct DeclaredEntry<'m> {
    pub file: String,
    pub key: DeclaredKey,
    pub how: String,
    pub name: Option<String>,
    pub symbol: &'m IndexedSymbol,
}

/// Folders of build output; their source is in `src/` or `source/`. `BUILT`.
fn is_built(part: &str) -> bool {
    matches!(
        part,
        "dist" | "build" | "out" | "lib" | "esm" | "cjs" | "distribution"
    )
}
const SOURCE_DIRS: [&str; 2] = ["src", "source"];
const SOURCE_EXT: [&str; 8] = [".ts", ".tsx", ".mts", ".cts", ".js", ".mjs", ".cjs", ".jsx"];

/// The indexed code file a manifest path names: the file itself, or, for build output (`dist/node/index.js`), the
/// source it is built from (`src/node/index.ts`), else the package's `src/main`, `src/cli` or `src/index` (a bundle,
/// `dist/xpl.mjs`, built from `src/main.ts`).
fn source_of(
    model: &IndexModel,
    is_code: &dyn Fn(&str) -> bool,
    dir: &str,
    path: &str,
) -> Option<String> {
    static JS_EXT: LazyLock<Regex> = LazyLock::new(|| js_regex(r"\.[cm]?jsx?$"));
    let in_dir = |rel: &str| {
        if dir.is_empty() {
            rel.to_string()
        } else {
            format!("{dir}/{rel}")
        }
    };
    let normalized = node_path::normalize(path);
    let rel = normalized.strip_prefix("./").unwrap_or(&normalized);
    if model.has_file(&in_dir(rel)) {
        return is_code(&in_dir(rel)).then(|| in_dir(rel));
    }
    let parts: Vec<&str> = rel.split('/').collect();
    let at = parts.iter().position(|part| is_built(part))?;
    let mut candidates: Vec<String> = Vec::new();
    for src in SOURCE_DIRS {
        let mut joined: Vec<&str> = parts[..at].to_vec();
        joined.push(src);
        joined.extend_from_slice(&parts[at + 1..]);
        let base = JS_EXT.replace(&joined.join("/"), "").into_owned();
        for ext in SOURCE_EXT {
            candidates.push(format!("{base}{ext}"));
            candidates.push(format!("{base}/index{ext}"));
        }
    }
    for src in SOURCE_DIRS {
        for name in ["main", "cli", "index"] {
            for ext in SOURCE_EXT {
                candidates.push(format!("{src}/{name}{ext}"));
            }
        }
    }
    candidates
        .iter()
        .map(|c| in_dir(c))
        .find(|file| model.has_file(file) && is_code(file))
}

/// The path of the package itself in an `exports` value: a string, `"."`, or the first condition but `types`.
fn export_path(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.clone()),
        Value::Object(map) => {
            let entries = js_entries(map);
            if let Some((_, own)) = entries.iter().find(|(key, _)| key.as_str() == ".") {
                return export_path(Some(own));
            }
            for (key, inner) in entries {
                if key.starts_with('.') || key == "types" {
                    continue;
                }
                // `if (found)`: an empty path is no path
                if let Some(found) = export_path(Some(inner)).filter(|found| !found.is_empty()) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

/// `PY_SCRIPTS.exec(text)?.[1]`: `/^\s*\[(?:project\.scripts|tool\.poetry\.scripts)\]\s*\n((?:(?!\s*\[).*\n?)*)/m`.
/// The capture is walked by hand: the regex crate has no look-ahead, and JavaScript ends a `*` loop at an
/// iteration that matches nothing (so a table after a line that ends in `\r` stops there).
fn py_scripts_table(text: &str) -> &str {
    static HEADER: LazyLock<Regex> =
        LazyLock::new(|| js_regex(r"\A{S}*\[(?:project\.scripts|tool\.poetry\.scripts)\]{S}*\n"));
    static NEXT_TABLE: LazyLock<Regex> = LazyLock::new(|| js_regex(r"\A{S}*\["));
    let Some((start, caps)) = js_multiline_first(&HEADER, text) else {
        return "";
    };
    let from = start + caps.get(0).map_or(0, |m| m.end());
    let mut at = from;
    loop {
        let rest = &text[at..];
        if NEXT_TABLE.is_match(rest) {
            break;
        }
        let line = rest
            .find(['\n', '\r', '\u{2028}', '\u{2029}'])
            .unwrap_or(rest.len());
        let mut next = at + line;
        if text[next..].starts_with('\n') {
            next += 1;
        }
        if next == at {
            break;
        }
        at = next;
    }
    &text[from..at]
}

/// The entries the manifests declare, as indexed code files (`is_code`), package by package, the package with the
/// most code first: a package.json's `bin`, then `exports["."]`, then `main` (`index.js` by default); a
/// pyproject.toml's `[project.scripts]` (`flask = "flask.cli:main"`).
fn declared_files(
    model: &IndexModel,
    texts: &TextCache,
    is_code: &dyn Fn(&str) -> bool,
) -> Result<Vec<Declared>, Error> {
    static SCRIPT: LazyLock<Regex> =
        LazyLock::new(|| js_regex(r#"\A{S}*[\w.-]+{S}*={S}*["']([\w.]+):([\w.]+)["']"#));
    let mut packages: Vec<(usize, Vec<Declared>)> = Vec::new();
    for manifest in model.files().iter().map(|f| f.path.as_str()) {
        let is_package = manifest == "package.json" || manifest.ends_with("/package.json");
        let is_pyproject = manifest == "pyproject.toml" || manifest.ends_with("/pyproject.toml");
        if !is_package && !is_pyproject {
            continue;
        }
        let Some(text) = texts.text(manifest) else {
            continue;
        };
        let dir = manifest.rfind('/').map_or("", |slash| &manifest[..slash]);
        let mut entries: Vec<Declared> = Vec::new();
        let mut add = |path: Option<&Value>, key: DeclaredKey, name: Option<&str>| {
            let file = match path {
                Some(Value::String(path)) => source_of(model, is_code, dir, path),
                _ => None,
            };
            if let Some(file) = file {
                if !entries
                    .iter()
                    .any(|e| e.file == file && e.name.as_deref() == name)
                {
                    entries.push(Declared {
                        file,
                        key,
                        how: format!("the `{}` of `{manifest}`", key.as_str()),
                        // `...(name ? { name } : {})`
                        name: name.filter(|n| !n.is_empty()).map(str::to_string),
                    });
                }
            }
        };
        if manifest.ends_with("package.json") {
            let Some(json) = parse_json(text.as_str()) else {
                continue;
            };
            let bin = property(&json, "bin")?;
            let bins: Vec<Option<&Value>> = match bin {
                Some(Value::Object(map)) => {
                    js_entries(map).into_iter().map(|(_, v)| Some(v)).collect()
                }
                Some(Value::Array(list)) => list.iter().map(Some).collect(),
                other => vec![other],
            };
            for bin in bins {
                add(bin, DeclaredKey::Bin, None);
            }
            let exports = export_path(property(&json, "exports")?).map(Value::String);
            add(exports.as_ref(), DeclaredKey::Exports, None);
            let main = match property(&json, "main")? {
                None | Some(Value::Null) => Value::String("index.js".to_string()),
                Some(main) => main.clone(),
            };
            add(Some(&main), DeclaredKey::Main, None);
        } else {
            let table = py_scripts_table(text.as_str());
            for m in js_multiline(&SCRIPT, table, usize::MAX) {
                let module = m[1].replace('.', "/");
                for file in [format!("{module}.py"), format!("{module}/__init__.py")] {
                    let file = Value::String(file);
                    add(Some(&file), DeclaredKey::ProjectScripts, Some(&m[2]));
                    let src = Value::String(format!("src/{}", file.as_str().unwrap_or("")));
                    add(Some(&src), DeclaredKey::ProjectScripts, Some(&m[2]));
                }
            }
        }
        if !entries.is_empty() {
            let size = model.files_under(dir).iter().filter(|f| is_code(f)).count();
            packages.push((size, entries));
        }
    }
    packages.sort_by_key(|b| std::cmp::Reverse(b.0));
    Ok(packages
        .into_iter()
        .flat_map(|(_, entries)| entries)
        .collect())
}

/// The calls between functions and methods of code files; a closure's calls are its enclosing function's.
fn call_graph(
    model: &IndexModel,
    is_code: &dyn Fn(&str) -> bool,
) -> IndexMap<String, IndexSet<String>> {
    let owner = |id: &str| -> String {
        let mut sym = model.symbol(id);
        while let Some(s) = sym {
            if s.kind == SymbolKind::Function
                && model
                    .parent_symbol(&s.id)
                    .is_some_and(|p| p.kind == SymbolKind::Function)
            {
                sym = model.parent_symbol(&s.id);
            } else {
                break;
            }
        }
        sym.map_or_else(|| id.to_string(), |s| s.id.clone())
    };
    let mut graph: IndexMap<String, IndexSet<String>> = IndexMap::new();
    for r in model.refs() {
        if r.kind != ReferenceKind::Call {
            continue;
        }
        let to = model.symbol(&r.to);
        let from_file = model.file_of_symbol_id(&r.from);
        let (Some(to), Some(from_file)) = (to, from_file) else {
            continue;
        };
        if !is_code(from_file) || !is_code(&to.file) {
            continue;
        }
        let from = owner(&r.from);
        if from == to.id {
            continue;
        }
        graph.entry(from).or_default().insert(to.id.clone());
    }
    graph
}

/// How many functions `id` reaches through calls.
fn reach(graph: &IndexMap<String, IndexSet<String>>, id: &str) -> usize {
    let mut seen: HashSet<&str> = HashSet::from([id]);
    let mut queue: Vec<&str> = vec![id];
    while let Some(current) = queue.pop() {
        for next in graph.get(current).into_iter().flatten() {
            if seen.insert(next.as_str()) {
                queue.push(next.as_str());
            }
        }
    }
    seen.len() - 1
}

fn callable(sym: Option<&IndexedSymbol>) -> Option<&IndexedSymbol> {
    sym.filter(|s| matches!(s.kind, SymbolKind::Function | SymbolKind::Method))
}

/// The function a declared file starts at: the one the manifest names, else the file's `main`, else, of the functions
/// its module scope calls or re-exports and its own top-level functions, the one that reaches the most code. A file
/// with none of those that loads another file (`module.exports = require('./lib/express')`) starts in that file.
fn start_of<'m>(
    model: &'m IndexModel,
    is_code: &dyn Fn(&str) -> bool,
    graph: &IndexMap<String, IndexSet<String>>,
    file: &str,
    name: Option<&str>,
    depth: usize,
) -> Option<&'m IndexedSymbol> {
    if let Some(name) = name {
        return callable(model.symbol_at(file, name));
    }
    let own: Vec<&IndexedSymbol> = model
        .top_level_symbols(file)
        .iter()
        .filter(|s| callable(Some(s)).is_some())
        .collect();
    if let Some(main) = own
        .iter()
        .find(|s| s.kind == SymbolKind::Function && s.path == "main")
    {
        return Some(main);
    }
    let scope = model.refs_from(&model.module_scope_id(file));
    let used = |kind: ReferenceKind| -> Vec<&'m IndexedSymbol> {
        scope
            .iter()
            .filter(|r| r.kind == kind)
            .filter_map(|r| callable(model.symbol(&r.to)))
            .filter(|s| is_code(&s.file))
            .collect()
    };
    let mut candidates: Vec<&IndexedSymbol> = Vec::new();
    for sym in used(ReferenceKind::Call)
        .into_iter()
        .chain(used(ReferenceKind::Import))
        .chain(own)
    {
        if !candidates.iter().any(|c| std::ptr::eq(*c, sym)) {
            candidates.push(sym);
        }
    }
    let mut best: Option<(&IndexedSymbol, usize)> = None;
    for sym in candidates {
        let n = reach(graph, &sym.id);
        if best.is_none_or(|(_, most)| n > most) {
            best = Some((sym, n));
        }
    }
    if best.is_some() || depth >= 3 {
        return best.map(|(sym, _)| sym);
    }
    for r in scope.iter() {
        let next = if r.kind == ReferenceKind::Import {
            model.file_of_symbol_id(&r.to)
        } else {
            None
        };
        let Some(next) = next else { continue };
        if !model.is_module_scope(&r.to) || !is_code(next) {
            continue;
        }
        if let Some(found) = start_of(model, is_code, graph, next, None, depth + 1) {
            return Some(found);
        }
    }
    None
}

/// Where the project says it starts, as a function: of the entries its manifests declare (`declared_files`), the
/// first whose function reaches other code, else the first with a function. Only entries of the given `keys` count
/// (a library's `bin` is a secondary tool). `None` when no manifest declares an indexed entry.
///
/// `Err` is the `TypeError` TypeScript throws when a `package.json` holds `null`.
pub fn declared_entry<'m>(
    model: &'m IndexModel,
    texts: &TextCache,
    is_code: &dyn Fn(&str) -> bool,
    keys: &[DeclaredKey],
) -> Result<Option<DeclaredEntry<'m>>, Error> {
    let entries: Vec<Declared> = declared_files(model, texts, is_code)?
        .into_iter()
        .filter(|e| keys.contains(&e.key))
        .collect();
    if entries.is_empty() {
        return Ok(None);
    }
    let graph = call_graph(model, is_code);
    let mut first: Option<DeclaredEntry<'m>> = None;
    for entry in entries {
        let Some(symbol) = start_of(
            model,
            is_code,
            &graph,
            &entry.file,
            entry.name.as_deref(),
            0,
        ) else {
            continue;
        };
        let found = DeclaredEntry {
            file: entry.file,
            key: entry.key,
            how: entry.how,
            name: entry.name,
            symbol,
        };
        if reach(&graph, &symbol.id) > 0 {
            return Ok(Some(found));
        }
        if first.is_none() {
            first = Some(found);
        }
    }
    Ok(first)
}
