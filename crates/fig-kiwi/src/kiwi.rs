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
    name: &'static str,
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
    pub fn get(&self, key: &str) -> Option<&V> {
        match self {
            V::O(items) => items.iter().find(|(k, _)| *k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn str(&self) -> Option<&str> {
        match self {
            V::S(s) => Some(s),
            _ => None,
        }
    }
    pub fn num(&self) -> Option<f64> {
        match self {
            V::N(n) => Some(*n),
            _ => None,
        }
    }
    pub fn arr(&self) -> &[V] {
        match self {
            V::A(a) => a,
            _ => &[],
        }
    }
    pub fn bytes(&self) -> Option<&[u8]> {
        match self {
            V::Bytes(b) => Some(b),
            _ => None,
        }
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        match self {
            V::O(items) => items.iter_mut().find(|(k, _)| *k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn remove(&mut self, key: &str) {
        if let V::O(items) = self {
            items.retain(|(k, _)| *k != key);
        }
    }
    pub fn set(&mut self, key: &'static str, val: V) {
        if let V::O(items) = self {
            match items.iter_mut().find(|(k, _)| *k == key) {
                Some(slot) => slot.1 = val,
                None => items.push((key, val)),
            }
        }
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
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        let end = self.p.checked_add(n).filter(|e| *e <= self.d.len()).ok_or_else(|| anyhow!("data truncated"))?;
        let s = &self.d[self.p..end];
        self.p = end;
        Ok(s)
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
                let fname: &'static str = Box::leak(r.cstr()?.into_boxed_str());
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

    /// Decodes a message/struct of type `root` from `data`.
    pub fn decode(&self, root: &str, data: &[u8]) -> Result<V> {
        let idx = *self.by_name.get(root).ok_or_else(|| anyhow!("no type {root}"))?;
        let mut r = Reader { d: data, p: 0 };
        self.dec_def(idx, &mut r)
    }

    fn dec_def(&self, idx: usize, r: &mut Reader) -> Result<V> {
        let def = &self.defs[idx];
        match def.kind {
            Kind::Enum => {
                let id = r.varuint()? as u32;
                let f = def.fields.iter().find(|f| f.id == id).ok_or_else(|| anyhow!("bad enum value {id} for {}", def.name))?;
                Ok(V::S(f.name.to_string()))
            }
            Kind::Struct => {
                let mut items = Vec::new();
                for f in &def.fields {
                    items.push((f.name, self.dec_field(f, r)?));
                }
                Ok(V::O(items))
            }
            Kind::Message => {
                let mut items = Vec::new();
                loop {
                    let id = r.varuint()? as u32;
                    if id == 0 {
                        break;
                    }
                    let f = def
                        .fields
                        .iter()
                        .find(|f| f.id == id)
                        .ok_or_else(|| anyhow!("unknown field id {id} in {}", def.name))?;
                    items.push((f.name, self.dec_field(f, r)?));
                }
                Ok(V::O(items))
            }
        }
    }

    fn dec_field(&self, f: &Field, r: &mut Reader) -> Result<V> {
        if f.array {
            let n = r.varuint()? as usize;
            if let Ty::Native(Native::Byte) = f.ty {
                let b = r.take(n)?.to_vec();
                return Ok(V::Bytes(b));
            }
            let mut v = Vec::with_capacity(n.min(1 << 20));
            for _ in 0..n {
                v.push(self.dec_one(f.ty, r)?);
            }
            Ok(V::A(v))
        } else {
            self.dec_one(f.ty, r)
        }
    }

    fn dec_one(&self, ty: Ty, r: &mut Reader) -> Result<V> {
        Ok(match ty {
            Ty::Def(i) => self.dec_def(i, r)?,
            Ty::Native(Native::Bool) => V::Bool(r.byte()? != 0),
            Ty::Native(Native::Byte) => V::N(r.byte()? as f64),
            Ty::Native(Native::Int) | Ty::Native(Native::Int64) => {
                let raw = r.varuint()?;
                V::N((((raw >> 1) as i64) ^ -((raw & 1) as i64)) as f64)
            }
            Ty::Native(Native::Uint) | Ty::Native(Native::Uint64) => V::N(r.varuint()? as f64),
            Ty::Native(Native::Float) => {
                let b0 = r.byte()?;
                if b0 == 0 {
                    V::N(0.0)
                } else {
                    let bits = u32::from_le_bytes([b0, r.byte()?, r.byte()?, r.byte()?]);
                    V::N(f32::from_bits((bits << 23) | (bits >> 9)) as f64)
                }
            }
            Ty::Native(Native::Str) => V::S(r.cstr()?),
        })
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
                    .find(|f| f.name == name.as_str())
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
        let schema = Schema::parse(crate::SCHEMA).unwrap();
        let v = V::O(vec![("sessionID", V::N(1.0)), ("localID", V::N(300.0))]);
        assert_eq!(schema.encode("GUID", &v).unwrap(), vec![1, 0xAC, 0x02]);
        let c = V::O(vec![("x", V::N(0.0)), ("y", V::N(1.0))]);
        assert_eq!(schema.encode("Vector", &c).unwrap(), vec![0, 0x7F, 0x00, 0x00, 0x00]);
    }

    #[test]
    fn rejects_unknown_fields() {
        let schema = Schema::parse(crate::SCHEMA).unwrap();
        assert!(schema.encode("Paint", &V::O(vec![("nope", V::N(1.0))])).is_err());
    }
}
