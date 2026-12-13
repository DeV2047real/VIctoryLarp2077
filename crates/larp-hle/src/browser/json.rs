//! The JSON the browser is spoken to in (the DevTools protocol): read whole, written by hand.

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<Json>),
    Object(Vec<(String, Json)>),
}

/// How deep lists and objects may nest.
const DEPTH: usize = 64;

impl Json {
    /// The value at `path`, names apart by dots; [`Json::Null`] where there is none.
    pub fn at(&self, path: &str) -> &Json {
        path.split('.').fold(self, |v, name| match v {
            Json::Object(fields) => fields.iter().find(|(n, _)| n == name).map_or(&Json::Null, |(_, v)| v),
            _ => &Json::Null,
        })
    }

    pub fn text(&self) -> &str {
        match self {
            Json::Text(t) => t,
            _ => "",
        }
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Json::Number(n) => Some(*n),
            _ => None,
        }
    }

    pub fn list(&self) -> &[Json] {
        match self {
            Json::List(l) => l,
            _ => &[],
        }
    }

    pub fn is_true(&self) -> bool {
        *self == Json::Bool(true)
    }
}

/// `text` as a JSON string, its quotes included; safe inside a script too.
pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0}'..='\u{1F}' | '\u{7F}' | '\u{2028}' | '\u{2029}' | '<' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn parse(bytes: &[u8]) -> Option<Json> {
    let mut r = Reader { bytes, at: 0 };
    let v = r.value(0)?;
    r.space();
    (r.at == bytes.len()).then_some(v)
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn space(&mut self) {
        while matches!(self.bytes.get(self.at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn next(&mut self) -> Option<u8> {
        let b = *self.bytes.get(self.at)?;
        self.at += 1;
        Some(b)
    }

    fn word(&mut self, word: &str, value: Json) -> Option<Json> {
        self.bytes[self.at..].starts_with(word.as_bytes()).then(|| {
            self.at += word.len();
            value
        })
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        if depth > DEPTH {
            return None;
        }
        self.space();
        match *self.bytes.get(self.at)? {
            b'n' => self.word("null", Json::Null),
            b't' => self.word("true", Json::Bool(true)),
            b'f' => self.word("false", Json::Bool(false)),
            b'"' => self.string().map(Json::Text),
            b'[' => {
                let mut all = Vec::new();
                self.items(b']', |r| {
                    all.push(r.value(depth + 1)?);
                    Some(())
                })?;
                Some(Json::List(all))
            }
            b'{' => {
                let mut all = Vec::new();
                self.items(b'}', |r| {
                    let name = r.string()?;
                    r.space();
                    (r.next()? == b':').then_some(())?;
                    all.push((name, r.value(depth + 1)?));
                    Some(())
                })?;
                Some(Json::Object(all))
            }
            _ => {
                let from = self.at;
                while matches!(self.bytes.get(self.at), Some(b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')) {
                    self.at += 1;
                }
                std::str::from_utf8(&self.bytes[from..self.at]).ok()?.parse().ok().map(Json::Number)
            }
        }
    }

    /// A list's or an object's items, from its opening to its `end`.
    fn items(&mut self, end: u8, mut item: impl FnMut(&mut Self) -> Option<()>) -> Option<()> {
        self.at += 1;
        self.space();
        if self.bytes.get(self.at) == Some(&end) {
            self.at += 1;
            return Some(());
        }
        loop {
            self.space();
            item(self)?;
            self.space();
            match self.next()? {
                b',' => {}
                b if b == end => return Some(()),
                _ => return None,
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        (self.next()? == b'"').then_some(())?;
        let mut out = Vec::new();
        loop {
            // The plain run up to a quote or an escape, at once: a picture is one of these.
            let from = self.at;
            let len = self.bytes[from..].iter().position(|b| matches!(b, b'"' | b'\\'))?;
            out.extend_from_slice(&self.bytes[from..from + len]);
            self.at += len;
            if self.next()? == b'"' {
                return String::from_utf8(out).ok();
            }
            let c = match self.next()? {
                b'n' => '\n',
                b't' => '\t',
                b'r' => '\r',
                b'b' => '\u{8}',
                b'f' => '\u{C}',
                b'u' => {
                    let high = self.hex()?;
                    let code = if (0xD800..0xDC00).contains(&high) && self.bytes[self.at..].starts_with(b"\\u") {
                        self.at += 2;
                        let low = self.hex()?;
                        0x10000 + ((high - 0xD800) << 10) + (low.wrapping_sub(0xDC00) & 0x3FF)
                    } else {
                        high
                    };
                    char::from_u32(code).unwrap_or('\u{FFFD}')
                }
                c @ (b'"' | b'\\' | b'/') => c as char,
                _ => return None,
            };
            out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        }
    }

    fn hex(&mut self) -> Option<u32> {
        let digits = self.bytes.get(self.at..self.at + 4)?;
        self.at += 4;
        u32::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
    }
}

/// Base 64 as the protocol sends pictures in it.
pub fn base64(text: &str) -> Option<Vec<u8>> {
    const BAD: u8 = 0xFF;
    const TABLE: [u8; 256] = {
        let mut t = [BAD; 256];
        let order = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut i = 0;
        while i < 64 {
            t[order[i] as usize] = i as u8;
            i += 1;
        }
        t
    };
    let text = text.trim_end_matches('=').as_bytes();
    let mut out = Vec::with_capacity(text.len() / 4 * 3 + 3);
    for group in text.chunks(4) {
        let mut v = 0u32;
        for &b in group {
            let six = TABLE[b as usize];
            if six == BAD {
                return None;
            }
            v = v << 6 | u32::from(six);
        }
        v <<= 6 * (4 - group.len());
        out.extend_from_slice(&v.to_be_bytes()[1..group.len().max(1)]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_read() {
        let m = parse(br#" {"id":7,"result":{"list":[1,-2.5e1,{"a":null}],"ok":true,"t":"a\"\u00e9\ud83d\ude00\n"}} "#).unwrap();
        assert_eq!(m.at("id").number(), Some(7.0));
        assert_eq!(m.at("result.list").list()[1].number(), Some(-25.0));
        assert!(m.at("result.ok").is_true());
        assert_eq!(m.at("result.t").text(), "a\"é😀\n");
        assert_eq!(m.at("result.none.deeper"), &Json::Null);
        for bad in ["", "{", "[1,]", "{\"a\" 1}", "\"a", "[1] 2", "nul", "\"\\u12\""] {
            assert!(parse(bad.as_bytes()).is_none(), "{bad}");
        }
        assert!(parse("[".repeat(5000).as_bytes()).is_none());
    }

    #[test]
    fn a_quoted_text_comes_back() {
        for t in ["", "a\"b\\c\n\u{1}", "</script>é😀\u{2028}"] {
            let q = quote(t);
            assert!(!q.contains('<'));
            assert_eq!(parse(q.as_bytes()), Some(Json::Text(t.to_string())));
        }
    }

    #[test]
    fn base_64_is_read() {
        assert_eq!(base64("TWFu").unwrap(), b"Man");
        assert_eq!(base64("TWE=").unwrap(), b"Ma");
        assert_eq!(base64("TQ==").unwrap(), b"M");
        assert_eq!(base64("").unwrap(), b"");
        assert!(base64("T!Fu").is_none());
    }
}
