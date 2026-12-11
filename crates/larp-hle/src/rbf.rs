//! [nvfix] The title's binary layout files (`RBF0`): the UI screens, prefabs, flows and
//! animations it opens from memory (`memory:$<address>,<length>,0:`). Read into a tree and
//! written back byte for byte (every one of the 318 captured from build 1.0.2.1 comes back
//! the same), so a screen can be changed before the title reads it (`crate::pauselayout`).
//!
//! The stream after `RBF0` is little-endian `u16` tags:
//! * `0xFFFB` + `u16`: the format's version, at the start.
//! * `0xFFFD` + `u32` length + bytes: text inside the open element (with its NUL).
//! * `0xFFFF`: closes the open element.
//! * otherwise an element: `index | type << 12`, where an index one past the names seen so far
//!   brings a new name (`u16` length + bytes). Type 0 opens a structure: `u16`, `u16` (kept as
//!   read), `u16` attribute count and the attributes (keyed the same way, their value by type),
//!   then its children until `0xFFFF`. Any other type is a value and nothing more: 1 an
//!   integer, 4 a double (8 bytes each), 2 true, 3 false (no bytes), 6 a string (`u16`
//!   length + bytes).

/// A value's bytes by type; `None` for a type not seen.
fn fixed_size(kind: u8) -> Option<usize> {
    match kind {
        1 | 4 => Some(8),
        2 | 3 => Some(0),
        _ => None,
    }
}

const STRING: u8 = 6;
const HEADER: u16 = 0xFFFB;
const TEXT: u16 = 0xFFFD;
const CLOSE: u16 = 0xFFFF;
/// The most names a file can have (12 bits of index).
const NAMES_LIMIT: usize = 0xFFF;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attr {
    pub name: Vec<u8>,
    pub kind: u8,
    pub value: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    pub name: Vec<u8>,
    /// 0 a structure; otherwise the type of [`Self::value`].
    pub kind: u8,
    pub value: Vec<u8>,
    pub a: u16,
    pub b: u16,
    pub attrs: Vec<Attr>,
    pub kids: Vec<Node>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Text(Vec<u8>),
    Element(Element),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doc {
    pub version: Option<u16>,
    pub kids: Vec<Node>,
}

impl Element {
    /// The text directly inside, without its NUL.
    pub fn text(&self) -> Option<&[u8]> {
        self.kids.iter().find_map(|k| match k {
            Node::Text(t) => Some(t.strip_suffix(&[0]).unwrap_or(t)),
            Node::Element(_) => None,
        })
    }

    /// The first child element named `name`.
    pub fn child(&self, name: &[u8]) -> Option<&Element> {
        self.kids.iter().find_map(|k| match k {
            Node::Element(e) if e.name == name => Some(e),
            _ => None,
        })
    }
}

struct Reader<'a> {
    d: &'a [u8],
    p: usize,
    names: Vec<Vec<u8>>,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let s = self.d.get(self.p..self.p.checked_add(n)?)?;
        self.p += n;
        Some(s)
    }

    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn name(&mut self, index: usize) -> Option<Vec<u8>> {
        if index == self.names.len() {
            let n = self.u16()? as usize;
            let name = self.take(n)?.to_vec();
            self.names.push(name);
        }
        self.names.get(index).cloned()
    }

    fn value(&mut self, kind: u8) -> Option<Vec<u8>> {
        let n = if kind == STRING { self.u16()? as usize } else { fixed_size(kind)? };
        self.take(n).map(<[u8]>::to_vec)
    }
}

/// `bytes` as a tree; `None` for anything not as described above.
pub fn parse(bytes: &[u8]) -> Option<Doc> {
    let mut r = Reader { d: bytes.strip_prefix(b"RBF0")?, p: 0, names: Vec::new() };
    let mut doc = Doc { version: None, kids: Vec::new() };
    // The open structures; the document's own children when empty.
    let mut open: Vec<Element> = Vec::new();
    fn push(doc: &mut Doc, open: &mut [Element], node: Node) {
        match open.last_mut() {
            Some(e) => e.kids.push(node),
            None => doc.kids.push(node),
        }
    }
    while r.p < r.d.len() {
        match r.u16()? {
            CLOSE => {
                let e = open.pop()?;
                push(&mut doc, &mut open, Node::Element(e));
            }
            TEXT => {
                let n = r.u32()? as usize;
                let t = r.take(n)?.to_vec();
                push(&mut doc, &mut open, Node::Text(t));
            }
            HEADER if r.p == 2 => doc.version = Some(r.u16()?),
            tag if tag >= 0xF000 => return None,
            tag => {
                let kind = (tag >> 12) as u8;
                let name = r.name((tag & 0xFFF) as usize)?;
                if kind != 0 {
                    let value = r.value(kind)?;
                    let e = Element { name, kind, value, a: 0, b: 0, attrs: Vec::new(), kids: Vec::new() };
                    push(&mut doc, &mut open, Node::Element(e));
                    continue;
                }
                let (a, b, count) = (r.u16()?, r.u16()?, r.u16()?);
                let mut attrs = Vec::with_capacity(count as usize);
                for _ in 0..count {
                    let key = r.u16()?;
                    let kind = (key >> 12) as u8;
                    let name = r.name((key & 0xFFF) as usize)?;
                    attrs.push(Attr { name, kind, value: r.value(kind)? });
                }
                open.push(Element { name, kind: 0, value: Vec::new(), a, b, attrs, kids: Vec::new() });
            }
        }
    }
    open.is_empty().then_some(doc)
}

struct Writer {
    out: Vec<u8>,
    names: std::collections::HashMap<Vec<u8>, u16>,
}

impl Writer {
    fn u16(&mut self, v: u16) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }

    fn key(&mut self, name: &[u8], kind: u8) -> Option<()> {
        if let Some(&i) = self.names.get(name) {
            self.u16(i | u16::from(kind) << 12);
            return Some(());
        }
        let i = self.names.len();
        if i >= NAMES_LIMIT || kind > 0xF {
            return None;
        }
        self.names.insert(name.to_vec(), i as u16);
        self.u16(i as u16 | u16::from(kind) << 12);
        self.u16(u16::try_from(name.len()).ok()?);
        self.out.extend_from_slice(name);
        Some(())
    }

    fn value(&mut self, kind: u8, v: &[u8]) -> Option<()> {
        if kind == STRING {
            self.u16(u16::try_from(v.len()).ok()?);
        } else if fixed_size(kind)? != v.len() {
            return None;
        }
        self.out.extend_from_slice(v);
        Some(())
    }

    fn node(&mut self, n: &Node) -> Option<()> {
        match n {
            Node::Text(t) => {
                self.u16(TEXT);
                self.out.extend_from_slice(&u32::try_from(t.len()).ok()?.to_le_bytes());
                self.out.extend_from_slice(t);
            }
            Node::Element(e) => {
                self.key(&e.name, e.kind)?;
                if e.kind != 0 {
                    return self.value(e.kind, &e.value);
                }
                self.u16(e.a);
                self.u16(e.b);
                self.u16(u16::try_from(e.attrs.len()).ok()?);
                for a in &e.attrs {
                    self.key(&a.name, a.kind)?;
                    self.value(a.kind, &a.value)?;
                }
                for k in &e.kids {
                    self.node(k)?;
                }
                self.u16(CLOSE);
            }
        }
        Some(())
    }
}

/// `doc` as bytes; `None` where it cannot be written (too many names, a value of the wrong size).
pub fn write(doc: &Doc) -> Option<Vec<u8>> {
    let mut w = Writer { out: b"RBF0".to_vec(), names: std::collections::HashMap::new() };
    if let Some(v) = doc.version {
        w.u16(HEADER);
        w.u16(v);
    }
    for k in &doc.kids {
        w.node(k)?;
    }
    Some(w.out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small file in the title's form: a screen with a name, a list of two items (the second
    /// reusing names), an attribute, every value type and text.
    fn sample() -> Vec<u8> {
        let mut d = b"RBF0".to_vec();
        let u16 = |d: &mut Vec<u8>, v: u16| d.extend_from_slice(&v.to_le_bytes());
        u16(&mut d, HEADER);
        u16(&mut d, 1);
        // <UIScreen> (index 0)
        u16(&mut d, 0);
        u16(&mut d, 8);
        d.extend_from_slice(b"UIScreen");
        d.extend_from_slice(&[0; 6]);
        // <Item type="Panel"> (index 1, attribute type: index 2, string)
        u16(&mut d, 1);
        u16(&mut d, 4);
        d.extend_from_slice(b"Item");
        d.extend_from_slice(&[0, 0, 0, 0, 1, 0]);
        u16(&mut d, 2 | 6 << 12);
        u16(&mut d, 4);
        d.extend_from_slice(b"type");
        u16(&mut d, 5);
        d.extend_from_slice(b"Panel");
        // height = 128 (index 3, integer), Visible = false (index 4), x = -100.0 (index 5)
        u16(&mut d, 3 | 1 << 12);
        u16(&mut d, 6);
        d.extend_from_slice(b"height");
        d.extend_from_slice(&128i64.to_le_bytes());
        u16(&mut d, 4 | 3 << 12);
        u16(&mut d, 7);
        d.extend_from_slice(b"Visible");
        u16(&mut d, 5 | 4 << 12);
        u16(&mut d, 1);
        d.extend_from_slice(b"x");
        d.extend_from_slice(&(-100f64).to_le_bytes());
        // <Name>#"ROW"</Name> (index 6)
        u16(&mut d, 6);
        u16(&mut d, 4);
        d.extend_from_slice(b"Name");
        d.extend_from_slice(&[0; 6]);
        u16(&mut d, TEXT);
        d.extend_from_slice(&4u32.to_le_bytes());
        d.extend_from_slice(b"ROW\0");
        u16(&mut d, CLOSE);
        u16(&mut d, CLOSE);
        // a second <Item> reusing its name, Visible = true
        u16(&mut d, 1);
        d.extend_from_slice(&[0; 6]);
        u16(&mut d, 4 | 2 << 12);
        u16(&mut d, CLOSE);
        u16(&mut d, CLOSE);
        d
    }

    #[test]
    fn a_file_reads_and_writes_back_the_same() {
        let d = sample();
        let doc = parse(&d).unwrap();
        assert_eq!(doc.version, Some(1));
        let Node::Element(screen) = &doc.kids[0] else { panic!() };
        assert_eq!(screen.name, b"UIScreen");
        let Node::Element(item) = &screen.kids[0] else { panic!() };
        assert_eq!(item.attrs[0].value, b"Panel");
        assert_eq!(item.child(b"Name").and_then(Element::text), Some(&b"ROW"[..]));
        assert_eq!(item.child(b"height").unwrap().value, 128i64.to_le_bytes());
        assert_eq!(write(&doc).unwrap(), d);
    }

    #[test]
    fn a_changed_tree_writes_new_names_in_order() {
        let mut doc = parse(&sample()).unwrap();
        let Node::Element(screen) = &mut doc.kids[0] else { panic!() };
        let Node::Element(mut copy) = screen.kids[0].clone() else { panic!() };
        copy.name = b"Extra".to_vec();
        screen.kids.push(Node::Element(copy.clone()));
        let again = parse(&write(&doc).unwrap()).unwrap();
        let Node::Element(screen) = &again.kids[0] else { panic!() };
        assert_eq!(screen.kids.last(), Some(&Node::Element(copy)));
    }

    #[test]
    fn broken_files_are_refused() {
        let d = sample();
        assert_eq!(parse(&d[..d.len() - 2]), None, "an element left open");
        assert_eq!(parse(&d[..d.len() - 5]), None, "cut inside");
        assert_eq!(parse(b"RBF1"), None);
        let mut unknown = d.clone();
        // The first element's tag as a type never seen.
        unknown[8..10].copy_from_slice(&(7u16 << 12).to_le_bytes());
        assert_eq!(parse(&unknown), None);
    }
}
