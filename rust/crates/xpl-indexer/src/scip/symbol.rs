//! Port of `packages/indexer/src/scip/symbol.ts`.
//!
//! Parser for SCIP symbol strings (the grammar in `scip.proto`, message `Symbol`):
//!
//!   <symbol>     ::= <scheme> ' ' <manager> ' ' <package-name> ' ' <version> ' ' (<descriptor>)+ | 'local ' <id>
//!   <descriptor> ::= <name> '/' (namespace) | <name> '#' (type) | <name> '.' (term) | <name> ':' (meta)
//!                  | <name> '!' (macro) | <name> '(' [<disambiguator>] ').' (method)
//!                  | '[' <name> ']' (type parameter) | '(' <name> ')' (parameter)
//!   <name>       ::= a simple identifier, or `escaped text` with doubled backticks; spaces in the four
//!                    package fields are doubled.
//!
//! The importer only needs a few facts (is it local, what is the last descriptor, what would the symbol's path
//! be in our index), so the parser is lenient: a simple name runs up to the next suffix character.
//!
//! Rust: the TypeScript walks UTF-16 units and this walks bytes. Every character the grammar looks for is
//! ASCII, and an ASCII byte never occurs inside a longer UTF-8 sequence, so both cut at the same places.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DescriptorSuffix {
    Namespace,
    Type,
    Term,
    Method,
    TypeParameter,
    Parameter,
    Meta,
    Macro,
}

impl DescriptorSuffix {
    pub fn as_str(self) -> &'static str {
        match self {
            DescriptorSuffix::Namespace => "namespace",
            DescriptorSuffix::Type => "type",
            DescriptorSuffix::Term => "term",
            DescriptorSuffix::Method => "method",
            DescriptorSuffix::TypeParameter => "type-parameter",
            DescriptorSuffix::Parameter => "parameter",
            DescriptorSuffix::Meta => "meta",
            DescriptorSuffix::Macro => "macro",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScipDescriptor {
    pub name: String,
    pub suffix: DescriptorSuffix,
    /// Only methods have one (overload marker), otherwise "".
    pub disambiguator: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScipSymbol {
    pub scheme: String,
    pub manager: String,
    pub package_name: String,
    pub version: String,
    pub descriptors: Vec<ScipDescriptor>,
}

/// `local 12`: a symbol that cannot be referenced outside its document.
pub fn is_local_symbol(symbol: &str) -> bool {
    symbol.starts_with("local ")
}

/// Read one space-terminated package field (a doubled space is an escaped space).
fn read_field(text: &str, from: usize) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    let mut value: Vec<u8> = Vec::new();
    let mut i = from;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b' ' {
            if bytes.get(i + 1) == Some(&b' ') {
                value.push(b' ');
                i += 2;
                continue;
            }
            return Some((bytes_to_string(value), i + 1));
        }
        value.push(c);
        i += 1;
    }
    None
}

/// The bytes are whole characters of a `&str` with ASCII bytes dropped or added: always valid UTF-8.
fn bytes_to_string(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// The symbol without its package version (the fourth field): the same declaration named by the indexes of
/// different modules of one repository. Local and malformed symbols are returned as they are.
pub fn without_version(symbol: &str) -> String {
    if is_local_symbol(symbol) {
        return symbol.to_string();
    }
    let mut i = 0;
    for _ in 0..3 {
        let Some((_, next)) = read_field(symbol, i) else {
            return symbol.to_string();
        };
        i = next;
    }
    match read_field(symbol, i) {
        Some((_, next)) => format!("{}~ {}", &symbol[..i], &symbol[next..]),
        None => symbol.to_string(),
    }
}

/// Characters that end a simple (unescaped) descriptor name.
const NAME_END: &[u8] = b"/#.:!()[]";

/// Parse a global symbol. `None` for local symbols, the empty string and anything that does not follow the
/// grammar closely enough to read its descriptors.
pub fn parse_scip_symbol(text: &str) -> Option<ScipSymbol> {
    if text.is_empty() || is_local_symbol(text) {
        return None;
    }
    let bytes = text.as_bytes();
    let mut fields: Vec<String> = Vec::new();
    let mut i = 0;
    for _ in 0..4 {
        let (value, next) = read_field(text, i)?;
        fields.push(value);
        i = next;
    }
    let index_of = |needle: u8, from: usize| -> Option<usize> {
        if from > bytes.len() {
            return None;
        }
        bytes[from..]
            .iter()
            .position(|b| *b == needle)
            .map(|at| at + from)
    };
    let mut descriptors: Vec<ScipDescriptor> = Vec::new();
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'(' || c == b'[' {
            // `(name)` parameter, `[name]` type parameter
            let close = if c == b'(' { b')' } else { b']' };
            let end = index_of(close, i + 1)?;
            descriptors.push(ScipDescriptor {
                name: text[i + 1..end].to_string(),
                suffix: if c == b'(' {
                    DescriptorSuffix::Parameter
                } else {
                    DescriptorSuffix::TypeParameter
                },
                disambiguator: String::new(),
            });
            i = end + 1;
            continue;
        }
        let name = if c == b'`' {
            let mut escaped: Vec<u8> = Vec::new();
            i += 1;
            loop {
                if i >= bytes.len() {
                    return None;
                }
                let d = bytes[i];
                if d == b'`' {
                    if bytes.get(i + 1) == Some(&b'`') {
                        escaped.push(b'`');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                escaped.push(d);
                i += 1;
            }
            bytes_to_string(escaped)
        } else {
            let start = i;
            while i < bytes.len() && !NAME_END.contains(&bytes[i]) {
                i += 1;
            }
            text[start..i].to_string()
        };
        let suffix_char = bytes.get(i).copied();
        i += 1;
        let plain = |name: String, suffix: DescriptorSuffix| ScipDescriptor {
            name,
            suffix,
            disambiguator: String::new(),
        };
        match suffix_char {
            Some(b'/') => descriptors.push(plain(name, DescriptorSuffix::Namespace)),
            Some(b'#') => descriptors.push(plain(name, DescriptorSuffix::Type)),
            Some(b'.') => descriptors.push(plain(name, DescriptorSuffix::Term)),
            Some(b':') => descriptors.push(plain(name, DescriptorSuffix::Meta)),
            Some(b'!') => descriptors.push(plain(name, DescriptorSuffix::Macro)),
            Some(b'(') => {
                let end = index_of(b')', i)?;
                if bytes.get(end + 1) != Some(&b'.') {
                    return None;
                }
                descriptors.push(ScipDescriptor {
                    name,
                    suffix: DescriptorSuffix::Method,
                    disambiguator: text[i..end].to_string(),
                });
                i = end + 2;
            }
            _ => return None,
        }
    }
    if descriptors.is_empty() {
        return None;
    }
    let mut fields = fields.into_iter();
    Some(ScipSymbol {
        scheme: fields.next()?,
        manager: fields.next()?,
        package_name: fields.next()?,
        version: fields.next()?,
        descriptors,
    })
}

/// Marker names indexers give constructors (`<constructor>` in scip-typescript).
const CONSTRUCTOR_NAME: &str = "<constructor>";

/// Is the last descriptor a constructor (scip-typescript: `` Queue#`<constructor>`(). ``)?
pub fn is_constructor_symbol(symbol: &ScipSymbol) -> bool {
    symbol.descriptors.last().is_some_and(|last| {
        last.suffix == DescriptorSuffix::Method && last.name == CONSTRUCTOR_NAME
    })
}

/// Does the symbol stand for a whole module or package (a namespace descriptor, or a Python module's
/// `__init__:` marker)? Such symbols are defined once per file at the top of the file, not by a declaration.
pub fn is_module_symbol(symbol: &ScipSymbol) -> bool {
    let Some(last) = symbol.descriptors.last() else {
        return false;
    };
    last.suffix == DescriptorSuffix::Namespace
        || (last.suffix == DescriptorSuffix::Meta && last.name == "__init__")
}

/// Is the symbol a type (class, interface, struct, alias...) judging by its last descriptor alone?
pub fn is_type_symbol(symbol: &ScipSymbol) -> bool {
    symbol
        .descriptors
        .last()
        .is_some_and(|last| last.suffix == DescriptorSuffix::Type)
}

/// The dotted path our index would use for the declaration this symbol names, e.g. `Runner.dispatch` for
/// scip-typescript's `` src/`runner.ts`/Runner#dispatch(). ``: the names of the type, term and method
/// descriptors after the module/package part. `None` when the symbol is not a plain declaration (module
/// symbols, parameters, type parameters, macros and synthetic `meta` members such as `typeLiteral0:`).
pub fn symbol_path(symbol: &ScipSymbol) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for d in &symbol.descriptors {
        match d.suffix {
            DescriptorSuffix::Namespace => {
                if !parts.is_empty() {
                    return None; // a namespace below a member: not a declaration we index
                }
            }
            DescriptorSuffix::Type | DescriptorSuffix::Term | DescriptorSuffix::Method => {
                parts.push(member_name(&d.name));
            }
            _ => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("."))
    }
}

/// `<constructor>` -> `constructor`, `<get>size` / `<set>size` -> `size`.
fn member_name(name: &str) -> &str {
    if name == CONSTRUCTOR_NAME {
        return "constructor";
    }
    // /^<(?:get|set)>(.+)$/: `.` does not match a line terminator of JavaScript.
    let rest = name
        .strip_prefix("<get>")
        .or_else(|| name.strip_prefix("<set>"));
    match rest {
        Some(rest) if !rest.is_empty() && !rest.contains(['\n', '\r', '\u{2028}', '\u{2029}']) => {
            rest
        }
        _ => name,
    }
}
