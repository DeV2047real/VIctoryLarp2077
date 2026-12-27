//! [nvfix] The data in a mod's Luau files, read without running them: the assignments of literal
//! values at a file's top level (`Config.enabled = { .. }`, `local T: {..} = { .. }`,
//! `I18n.LANG_ID_MAP = { .. }`). Function bodies are skipped, and an expression that is not a
//! literal (a call, another variable) reads as [`Value::Nil`]. Real Florida Overhaul keeps its
//! names, toggles and translations this way (`scripts/lib/*.luau`).

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Nil,
    Bool(bool),
    Num(f64),
    Str(String),
    Table(Table),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Table {
    /// The positional items, in order.
    pub items: Vec<Value>,
    /// The keyed fields, in file order (string keys, or numbers written as `[n] =`).
    pub fields: Vec<(Key, Value)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    Str(String),
    Num(f64),
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_num(&self) -> Option<f64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }
    #[cfg(test)]
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn as_table(&self) -> Option<&Table> {
        match self {
            Value::Table(t) => Some(t),
            _ => None,
        }
    }
    /// A field by name (`Nil` when absent or not a table).
    pub fn get(&self, key: &str) -> &Value {
        self.as_table().map_or(&Value::Nil, |t| t.get(key))
    }
}

impl Table {
    pub fn get(&self, key: &str) -> &Value {
        self.fields.iter().rev().find(|(k, _)| matches!(k, Key::Str(s) if s == key)).map_or(&Value::Nil, |(_, v)| v)
    }
    pub fn get_num(&self, key: f64) -> &Value {
        self.fields.iter().rev().find(|(k, _)| matches!(k, Key::Num(n) if *n == key)).map_or(&Value::Nil, |(_, v)| v)
    }
    /// The string-keyed fields, in file order, a later one of the same name replacing an earlier.
    pub fn named(&self) -> Vec<(&str, &Value)> {
        let mut out: Vec<(&str, &Value)> = Vec::new();
        for (k, v) in &self.fields {
            if let Key::Str(k) = k {
                match out.iter_mut().find(|(n, _)| n == k) {
                    Some(slot) => slot.1 = v,
                    None => out.push((k, v)),
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Name(String),
    Str(String),
    Num(f64),
    Sym(&'static str),
}

const SYMS: [&str; 22] = ["...", "..", "==", "~=", "<=", ">=", "::", "->", "{", "}", "[", "]", "(", ")", "=", ",", ";", ".", ":", "-", "?", "|"];

fn lex(src: &str) -> Vec<Tok> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    // The level of a long bracket at `i` (`[[` 0, `[=[` 1, ..).
    let long = |i: usize| -> Option<usize> {
        if b.get(i) != Some(&b'[') {
            return None;
        }
        let mut j = i + 1;
        while b.get(j) == Some(&b'=') {
            j += 1;
        }
        (b.get(j) == Some(&b'[')).then_some(j - i - 1)
    };
    let close_long = |from: usize, level: usize| -> usize {
        let close = format!("]{}]", "=".repeat(level));
        src[from..].find(&close).map_or(b.len(), |k| from + k)
    };
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if src[i..].starts_with("--") {
            i += 2;
            if let Some(level) = long(i) {
                i = (close_long(i + level + 2, level) + level + 2).min(b.len());
            } else {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
        } else if c == b'"' || c == b'\'' || c == b'`' {
            let mut s = Vec::new();
            i += 1;
            while i < b.len() && b[i] != c {
                if b[i] == b'\\' && i + 1 < b.len() {
                    i += 1;
                    match b[i] {
                        b'n' => s.push(b'\n'),
                        b't' => s.push(b'\t'),
                        b'r' => s.push(b'\r'),
                        b'0' => s.push(0),
                        b'x' if i + 2 < b.len() => {
                            if let Ok(v) = u8::from_str_radix(&src[i + 1..i + 3], 16) {
                                s.push(v);
                                i += 2;
                            }
                        }
                        other => s.push(other),
                    }
                } else {
                    s.push(b[i]);
                }
                i += 1;
            }
            i += 1;
            out.push(Tok::Str(String::from_utf8_lossy(&s).into_owned()));
        } else if let Some(level) = long(i) {
            let start = i + level + 2;
            let end = close_long(start, level);
            let text = src[start..end].strip_prefix('\n').unwrap_or(&src[start..end]);
            out.push(Tok::Str(text.to_owned()));
            i = (end + level + 2).min(b.len());
        } else if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let start = i;
            if src[i..].starts_with("0x") || src[i..].starts_with("0X") {
                i += 2;
                while i < b.len() && (b[i].is_ascii_hexdigit() || b[i] == b'_') {
                    i += 1;
                }
                let digits: String = src[start + 2..i].chars().filter(|&c| c != '_').collect();
                out.push(Tok::Num(u64::from_str_radix(&digits, 16).map_or(0.0, |v| v as f64)));
            } else {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.' || b[i] == b'_' || ((b[i] == b'-' || b[i] == b'+') && matches!(b[i - 1], b'e' | b'E'))) {
                    i += 1;
                }
                let digits: String = src[start..i].chars().filter(|&c| c != '_').collect();
                out.push(Tok::Num(digits.parse().unwrap_or(0.0)));
            }
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(Tok::Name(src[start..i].to_owned()));
        } else if let Some(s) = SYMS.iter().find(|s| src[i..].starts_with(**s)) {
            out.push(Tok::Sym(s));
            i += s.len();
        } else {
            // Any other operator character: a symbol of its own that no literal uses.
            let len = src[i..].chars().next().map_or(1, char::len_utf8);
            out.push(Tok::Sym("?"));
            i += len;
        }
    }
    out
}

struct Parser {
    toks: Vec<Tok>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }
    fn peek_at(&self, n: usize) -> Option<&Tok> {
        self.toks.get(self.at + n)
    }
    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.at).cloned();
        self.at += 1;
        t
    }
    fn is_sym(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Sym(x)) if *x == s)
    }
    fn is_name(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Name(x)) if x == s)
    }
    fn eat_sym(&mut self, s: &str) -> bool {
        let yes = self.is_sym(s);
        if yes {
            self.at += 1;
        }
        yes
    }

    /// Skips a block from just after its opening word to its `end` (or `until` .. for `repeat`).
    fn skip_block(&mut self) {
        let mut depth = 1usize;
        while let Some(t) = self.next() {
            if let Tok::Name(n) = t {
                match n.as_str() {
                    "function" | "if" | "do" | "repeat" => depth += 1,
                    "end" | "until" => {
                        depth -= 1;
                        if depth == 0 {
                            return;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Skips a type annotation after `:` up to the `=` that follows it at depth 0.
    fn skip_type(&mut self) {
        let mut depth = 0i32;
        while let Some(t) = self.peek() {
            match t {
                Tok::Sym("{") | Tok::Sym("(") | Tok::Sym("[") => depth += 1,
                Tok::Sym("}") | Tok::Sym(")") | Tok::Sym("]") => depth -= 1,
                Tok::Sym("=") if depth <= 0 => return,
                _ => {}
            }
            self.at += 1;
        }
    }

    /// A path `a.b.c` (after the first name).
    fn path(&mut self, first: String) -> Vec<String> {
        let mut path = vec![first];
        while self.is_sym(".") {
            if let Some(Tok::Name(n)) = self.peek_at(1).cloned() {
                self.at += 2;
                path.push(n);
            } else {
                break;
            }
        }
        path
    }

    fn expr(&mut self, env: &BTreeMap<String, Value>) -> Value {
        let v = self.simple(env);
        // A binary operator or call after a literal: not a literal; skip to the expression's end.
        if matches!(self.peek(), Some(Tok::Sym("..")) | Some(Tok::Sym("(")) | Some(Tok::Sym("?")) | Some(Tok::Sym(":"))) {
            self.skip_expr_tail();
            return Value::Nil;
        }
        v
    }

    fn skip_expr_tail(&mut self) {
        let mut depth = 0i32;
        while let Some(t) = self.peek() {
            match t {
                Tok::Sym("{") | Tok::Sym("(") | Tok::Sym("[") => depth += 1,
                Tok::Sym("}") | Tok::Sym(")") | Tok::Sym("]") => {
                    if depth == 0 {
                        return;
                    }
                    depth -= 1;
                }
                Tok::Sym(",") | Tok::Sym(";") if depth == 0 => return,
                // A name right after a value (not after an operator) starts the next statement.
                Tok::Name(_) if depth == 0 && self.at > 0 && !matches!(self.toks[self.at - 1], Tok::Sym(s) if !matches!(s, ")" | "]" | "}")) => return,
                _ => {}
            }
            self.at += 1;
        }
    }

    fn simple(&mut self, env: &BTreeMap<String, Value>) -> Value {
        match self.next() {
            Some(Tok::Str(s)) => Value::Str(s),
            Some(Tok::Num(n)) => Value::Num(n),
            Some(Tok::Name(n)) => match n.as_str() {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                "nil" => Value::Nil,
                "function" => {
                    self.skip_block();
                    Value::Nil
                }
                _ => {
                    let path = self.path(n);
                    lookup(env, &path).cloned().unwrap_or(Value::Nil)
                }
            },
            Some(Tok::Sym("-")) => match self.simple(env) {
                Value::Num(n) => Value::Num(-n),
                _ => Value::Nil,
            },
            Some(Tok::Sym("{")) => Value::Table(self.table(env)),
            Some(Tok::Sym("(")) => {
                let v = self.expr(env);
                self.eat_sym(")");
                v
            }
            _ => Value::Nil,
        }
    }

    fn table(&mut self, env: &BTreeMap<String, Value>) -> Table {
        let mut t = Table::default();
        loop {
            if self.eat_sym("}") || self.peek().is_none() {
                return t;
            }
            if self.eat_sym("[") {
                let k = self.expr(env);
                self.eat_sym("]");
                self.eat_sym("=");
                let v = self.expr(env);
                match k {
                    Value::Str(s) => t.fields.push((Key::Str(s), v)),
                    Value::Num(n) => t.fields.push((Key::Num(n), v)),
                    _ => {}
                }
            } else if let (Some(Tok::Name(n)), Some(Tok::Sym("="))) = (self.peek().cloned(), self.peek_at(1).cloned()) {
                self.at += 2;
                let v = self.expr(env);
                t.fields.push((Key::Str(n), v));
            } else {
                let before = self.at;
                let v = self.expr(env);
                t.items.push(v);
                if self.at == before {
                    self.at += 1;
                }
            }
            if !self.eat_sym(",") {
                self.eat_sym(";");
            }
        }
    }
}

fn lookup<'a>(env: &'a BTreeMap<String, Value>, path: &[String]) -> Option<&'a Value> {
    let mut v = env.get(path.first()?)?;
    for k in &path[1..] {
        v = match v {
            Value::Table(t) => t.get(k),
            _ => return None,
        };
    }
    Some(v)
}

fn assign(env: &mut BTreeMap<String, Value>, path: &[String], value: Value) {
    let Some(first) = path.first() else { return };
    if path.len() == 1 {
        env.insert(first.clone(), value);
        return;
    }
    let mut v = env.entry(first.clone()).or_insert_with(|| Value::Table(Table::default()));
    for (i, k) in path[1..].iter().enumerate() {
        if !matches!(v, Value::Table(_)) {
            *v = Value::Table(Table::default());
        }
        let Value::Table(t) = v else { return };
        let last = i + 2 == path.len();
        let slot = t.fields.iter().rposition(|(key, _)| matches!(key, Key::Str(s) if s == k));
        let slot = match slot {
            Some(s) => s,
            None => {
                t.fields.push((Key::Str(k.clone()), Value::Table(Table::default())));
                t.fields.len() - 1
            }
        };
        if last {
            t.fields[slot].1 = value;
            return;
        }
        v = &mut t.fields[slot].1;
    }
}

/// The top-level variables of `src` with the literal values assigned to them (fields assigned as
/// `Config.x = ..` are inside `Config`), and the value of a final `return <name>` as `"return"`.
pub fn read(src: &str) -> BTreeMap<String, Value> {
    let mut p = Parser { toks: lex(src), at: 0 };
    let mut env: BTreeMap<String, Value> = BTreeMap::new();
    while let Some(t) = p.peek().cloned() {
        match t {
            Tok::Name(n) if n == "local" => {
                p.at += 1;
                if p.is_name("function") {
                    p.at += 1;
                    p.skip_block();
                    continue;
                }
                let Some(Tok::Name(name)) = p.next() else { continue };
                if p.eat_sym(":") {
                    p.skip_type();
                }
                if p.eat_sym("=") {
                    let v = p.expr(&env);
                    env.insert(name, v);
                }
            }
            Tok::Name(n) if n == "function" => {
                p.at += 1;
                p.skip_block();
            }
            Tok::Name(n) if matches!(n.as_str(), "if" | "for" | "while" | "do" | "repeat") => {
                p.at += 1;
                p.skip_block();
            }
            Tok::Name(n) if n == "return" => {
                p.at += 1;
                let v = p.expr(&env);
                env.insert("return".into(), v);
            }
            Tok::Name(n) if n == "export" || n == "type" => {
                // `type X = ..` / `export type X = ..`: skip to the next line's statement.
                p.at += 1;
                if p.is_name("type") {
                    p.at += 1;
                }
                p.next();
                if p.eat_sym("=") {
                    p.skip_type_expr();
                }
            }
            Tok::Name(n) => {
                p.at += 1;
                let path = p.path(n);
                if p.eat_sym("=") {
                    let v = p.expr(&env);
                    assign(&mut env, &path, v);
                }
            }
            _ => p.at += 1,
        }
    }
    env
}

impl Parser {
    fn skip_type_expr(&mut self) {
        let mut depth = 0i32;
        while let Some(t) = self.peek() {
            match t {
                Tok::Sym("{") | Tok::Sym("(") | Tok::Sym("[") => depth += 1,
                Tok::Sym("}") | Tok::Sym(")") | Tok::Sym("]") => {
                    depth -= 1;
                    if depth <= 0 {
                        self.at += 1;
                        if depth == 0 {
                            return;
                        }
                        continue;
                    }
                }
                Tok::Name(_) if depth == 0 && self.at > 0 && matches!(self.toks[self.at - 1], Tok::Name(_)) => return,
                _ => {}
            }
            self.at += 1;
        }
    }
}

/// The value a file returns (`return Config`), or `Nil`.
pub fn returned(src: &str) -> Value {
    read(src).remove("return").unwrap_or(Value::Nil)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_config_assignments_and_return() {
        let src = r#"--!strict
-- comment
--[[ long
comment ]]
local Config = {}
Config.language = "auto"    -- trailing
Config.flag = false
Config.enabled = {
    a = true, -- x
    b = false,
}
Config.categories = {
    one = {
        { orig = "A", name = "Real \"A\"", hashes = { 0x99E9E600, 0x0179139D } },
        { orig = 'B', name = [[Long
B]], hashes = { 12 } },
    },
}
Config.alias = Config.enabled
Config.neg = -2.5
return Config
"#;
        let c = returned(src);
        assert_eq!(c.get("language").as_str(), Some("auto"));
        assert_eq!(c.get("flag").as_bool(), Some(false));
        assert_eq!(c.get("enabled").get("a").as_bool(), Some(true));
        assert_eq!(c.get("alias").get("b").as_bool(), Some(false));
        assert_eq!(c.get("neg").as_num(), Some(-2.5));
        let one = c.get("categories").get("one").as_table().unwrap();
        assert_eq!(one.items.len(), 2);
        assert_eq!(one.items[0].get("name").as_str(), Some("Real \"A\""));
        assert_eq!(one.items[0].get("hashes").as_table().unwrap().items[0].as_num(), Some(0x99E9_E600_u32 as f64));
        assert_eq!(one.items[1].get("name").as_str(), Some("Long\nB"));
    }

    #[test]
    fn reads_typed_locals_and_skips_functions() {
        let src = r#"local I18n = {}
I18n.LANG_ID_MAP = { [0] = "en", [11] = "es", }
local T: { [string]: { [string]: string } } = {
    fr = { ["Florida"] = "Floride", ["Key West"] = "Key West" },
    ["zh-tw"] = { ["Florida"] = "佛羅里達州" },
}
function I18n.translate(name: string, lang: string): string
    if lang == "en" then return name end
    for k, v in pairs(T) do if v then end end
    local x = { function() end }
    return name
end
return I18n
"#;
        let env = read(src);
        assert_eq!(env["I18n"].get("LANG_ID_MAP").as_table().unwrap().get_num(11.0).as_str(), Some("es"));
        assert_eq!(env["T"].get("fr").get("Florida").as_str(), Some("Floride"));
        assert_eq!(env["T"].get("zh-tw").get("Florida").as_str(), Some("佛羅里達州"));
        assert!(matches!(env["return"], Value::Table(_)));
    }

    #[test]
    fn non_literals_read_as_nil() {
        let env = read("local A = foo(1)\nlocal B = \"x\" .. \"y\"\nlocal C = 3\n");
        assert_eq!(env["A"], Value::Nil);
        assert_eq!(env["B"], Value::Nil);
        assert_eq!(env["C"].as_num(), Some(3.0));
    }
}
