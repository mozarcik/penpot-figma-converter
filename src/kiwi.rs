//! Minimal schema-driven Kiwi encoder.
//!
//! Figma's `.fig` files embed a binary Kiwi schema. We ship that schema
//! (`assets/figma.kiwi`) and serialise dynamically built [`V`] values against
//! it, so the converter never needs generated structs for the ~670 Figma types.

use anyhow::{anyhow, bail, Result};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Native {
    Bool,
    Byte,
    Int,
    Uint,
    Float,
    Str,
    Int64,
    Uint64,
}

#[derive(Debug, Clone, Copy)]
enum Ty {
    Native(Native),
    Def(usize),
}

#[derive(Debug)]
struct Field {
    name: String,
    ty: Ty,
    array: bool,
    id: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Enum,
    Struct,
    Message,
}

#[derive(Debug)]
struct Def {
    name: String,
    kind: Kind,
    fields: Vec<Field>,
}

pub struct Schema {
    defs: Vec<Def>,
    by_name: HashMap<String, usize>,
}

/// Dynamic value that gets encoded according to the schema.
#[derive(Debug, Clone)]
pub enum V {
    Bool(bool),
    /// Any numeric type (int / uint / float / int64 ...).
    N(f64),
    /// String or enum member name.
    S(String),
    Bytes(Vec<u8>),
    A(Vec<V>),
    O(Vec<(&'static str, V)>),
}

impl V {
    pub fn s(s: impl Into<String>) -> V {
        V::S(s.into())
    }
}

struct Reader<'a> {
    d: &'a [u8],
    p: usize,
}

impl Reader<'_> {
    fn byte(&mut self) -> Result<u8> {
        let b = *self.d.get(self.p).ok_or_else(|| anyhow!("schema truncated"))?;
        self.p += 1;
        Ok(b)
    }
    fn varuint(&mut self) -> Result<u64> {
        let (mut r, mut s) = (0u64, 0);
        loop {
            let b = self.byte()?;
            r |= ((b & 127) as u64) << s;
            s += 7;
            if b < 128 {
                return Ok(r);
            }
        }
    }
    fn cstr(&mut self) -> Result<String> {
        let start = self.p;
        while self.byte()? != 0 {}
        Ok(String::from_utf8(self.d[start..self.p - 1].to_vec())?)
    }
}

impl Schema {
    pub fn parse(data: &[u8]) -> Result<Schema> {
        let mut r = Reader { d: data, p: 0 };
        let n = r.varuint()? as usize;
        let mut defs = Vec::with_capacity(n);
        for _ in 0..n {
            let name = r.cstr()?;
            let kind = match r.byte()? {
                0 => Kind::Enum,
                1 => Kind::Struct,
                2 => Kind::Message,
                k => bail!("bad definition kind {k}"),
            };
            let fc = r.varuint()? as usize;
            let mut fields = Vec::with_capacity(fc);
            for _ in 0..fc {
                let fname = r.cstr()?;
                let raw = r.varuint()?;
                let t = ((raw >> 1) as i64) ^ -((raw & 1) as i64); // zigzag
                let array = r.byte()? != 0;
                let id = r.varuint()? as u32;
                let ty = if t < 0 {
                    Ty::Native(match -t - 1 {
                        0 => Native::Bool,
                        1 => Native::Byte,
                        2 => Native::Int,
                        3 => Native::Uint,
                        4 => Native::Float,
                        5 => Native::Str,
                        6 => Native::Int64,
                        7 => Native::Uint64,
                        x => bail!("bad native type {x}"),
                    })
                } else {
                    Ty::Def(t as usize)
                };
                fields.push(Field { name: fname, ty, array, id });
            }
            defs.push(Def { name, kind, fields });
        }
        let by_name = defs.iter().enumerate().map(|(i, d)| (d.name.clone(), i)).collect();
        Ok(Schema { defs, by_name })
    }

    pub fn encode(&self, root: &str, v: &V) -> Result<Vec<u8>> {
        let idx = *self.by_name.get(root).ok_or_else(|| anyhow!("no type {root}"))?;
        let mut out = Vec::new();
        self.enc_def(idx, v, &mut out).map_err(|e| anyhow!("{root}: {e}"))?;
        Ok(out)
    }

    fn enc_def(&self, idx: usize, v: &V, out: &mut Vec<u8>) -> Result<()> {
        let def = &self.defs[idx];
        match def.kind {
            Kind::Enum => {
                let V::S(name) = v else { bail!("enum {} needs a string", def.name) };
                let f = def
                    .fields
                    .iter()
                    .find(|f| &f.name == name)
                    .ok_or_else(|| anyhow!("unknown member {name} of enum {}", def.name))?;
                varuint(out, f.id as u64);
            }
            Kind::Struct => {
                let V::O(items) = v else { bail!("struct {} needs an object", def.name) };
                for f in &def.fields {
                    let (_, val) = items
                        .iter()
                        .find(|(k, _)| *k == f.name)
                        .ok_or_else(|| anyhow!("struct {} lacks field {}", def.name, f.name))?;
                    self.enc_field(f, val, out).map_err(|e| anyhow!("{}.{}: {e}", def.name, f.name))?;
                }
            }
            Kind::Message => {
                let V::O(items) = v else { bail!("message {} needs an object", def.name) };
                let mut fields: Vec<&Field> = def.fields.iter().collect();
                fields.sort_by_key(|f| f.id);
                for (k, _) in items {
                    if !def.fields.iter().any(|f| f.name == *k) {
                        bail!("message {} has no field {k}", def.name);
                    }
                }
                for f in fields {
                    if let Some((_, val)) = items.iter().find(|(k, _)| *k == f.name) {
                        varuint(out, f.id as u64);
                        self.enc_field(f, val, out)
                            .map_err(|e| anyhow!("{}.{}: {e}", def.name, f.name))?;
                    }
                }
                out.push(0);
            }
        }
        Ok(())
    }

    fn enc_field(&self, f: &Field, v: &V, out: &mut Vec<u8>) -> Result<()> {
        if f.array {
            if let (Ty::Native(Native::Byte), V::Bytes(b)) = (f.ty, v) {
                varuint(out, b.len() as u64);
                out.extend_from_slice(b);
                return Ok(());
            }
            let V::A(items) = v else { bail!("array expected") };
            varuint(out, items.len() as u64);
            for it in items {
                self.enc_one(f.ty, it, out)?;
            }
            Ok(())
        } else {
            self.enc_one(f.ty, v, out)
        }
    }

    fn enc_one(&self, ty: Ty, v: &V, out: &mut Vec<u8>) -> Result<()> {
        match ty {
            Ty::Def(i) => self.enc_def(i, v, out),
            Ty::Native(n) => {
                match (n, v) {
                    (Native::Bool, V::Bool(b)) => out.push(*b as u8),
                    (Native::Byte, V::N(x)) => out.push(*x as u8),
                    (Native::Int, V::N(x)) => varint(out, *x as i64),
                    (Native::Uint, V::N(x)) => varuint(out, *x as u64),
                    (Native::Int64, V::N(x)) => varint(out, *x as i64),
                    (Native::Uint64, V::N(x)) => varuint(out, *x as u64),
                    (Native::Float, V::N(x)) => varfloat(out, *x as f32),
                    (Native::Str, V::S(s)) => {
                        out.extend_from_slice(s.as_bytes());
                        out.push(0);
                    }
                    (n, v) => bail!("type mismatch: {n:?} vs {v:?}"),
                }
                Ok(())
            }
        }
    }
}

fn varuint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 127) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 128);
    }
}

fn varint(out: &mut Vec<u8>, v: i64) {
    varuint(out, ((v << 1) ^ (v >> 63)) as u64);
}

fn varfloat(out: &mut Vec<u8>, v: f32) {
    let bits = v.to_bits();
    let bits = (bits >> 23) | (bits << 9);
    if bits & 255 == 0 {
        out.push(0);
        return;
    }
    out.extend_from_slice(&bits.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_guid_struct_and_floats() {
        let schema = Schema::parse(include_bytes!("../assets/figma.kiwi")).unwrap();
        let v = V::O(vec![("sessionID", V::N(1.0)), ("localID", V::N(300.0))]);
        assert_eq!(schema.encode("GUID", &v).unwrap(), vec![1, 0xAC, 0x02]);
        let c = V::O(vec![("x", V::N(0.0)), ("y", V::N(1.0))]);
        assert_eq!(schema.encode("Vector", &c).unwrap(), vec![0, 0x7F, 0x00, 0x00, 0x00]);
    }

    #[test]
    fn rejects_unknown_fields() {
        let schema = Schema::parse(include_bytes!("../assets/figma.kiwi")).unwrap();
        assert!(schema.encode("Paint", &V::O(vec![("nope", V::N(1.0))])).is_err());
    }
}
