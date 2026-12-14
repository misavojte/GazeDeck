//! The zero value of a serialised type, read from its serde-shaped specta definition: a sample
//! starts from it, so a field added in Rust reaches every sample without an edit.
//!
//! Zero: `""`, `0`, `false`, `null` for an `Option`, `[]`, `{}`; an enum is its first variant;
//! a field serde may omit is left out.

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use specta::datatype::{DataType, Fields, Generic, NamedReferenceType, Primitive, Reference};
use specta::{Format, Type, Types};

use crate::wire_shape::wire_shape;

/// The zero value of `T` as serde writes it.
pub fn blank_of<T: Type>() -> Value {
    let mut types = Types::default();
    let dt = T::definition(&mut types);
    let shaped = serialised(types);
    let dt = specta_serde::Format.map_type(&shaped, &dt).expect("serde shape").into_owned();
    blank(&shaped, &dt)
}

/// The name `T` is exported under (a reference in a generated file).
pub fn type_name_of<T: Type>() -> String {
    let mut types = Types::default();
    match T::definition(&mut types) {
        DataType::Reference(Reference::Named(r)) => types.get(&r).expect("registered").name.to_string(),
        other => panic!("{other:?} is not a named type"),
    }
}

/// `types` as serde writes them: renames, tags, flattening applied; a `default` field is
/// written, so required (serde's unified shape would make it optional).
pub fn serialised(types: Types) -> Types {
    specta_serde::Format.map_types(&wire_shape(types)).expect("serde shape").into_owned()
}

/// The zero value of every named type in `types`, by exported name.
pub fn blanks(types: Types) -> BTreeMap<String, Value> {
    let types = serialised(types);
    types
        .into_sorted_iter()
        .filter(|n| n.generics.is_empty())
        .filter_map(|n| n.ty.as_ref().map(|ty| (n.name.to_string(), blank(&types, ty))))
        .collect()
}

/// The zero value of `dt`, named references resolved in `types`.
pub fn blank(types: &Types, dt: &DataType) -> Value {
    Walk { types, depth: 0 }.value(dt, &[])
}

struct Walk<'a> {
    types: &'a Types,
    depth: usize,
}

/// Recursive types end in `null` here: no DTO nests deeper.
const MAX_DEPTH: usize = 64;

impl Walk<'_> {
    fn value(&mut self, dt: &DataType, generics: &[(Generic, DataType)]) -> Value {
        if self.depth > MAX_DEPTH {
            return Value::Null;
        }
        self.depth += 1;
        let v = self.inner(dt, generics);
        self.depth -= 1;
        v
    }

    fn inner(&mut self, dt: &DataType, generics: &[(Generic, DataType)]) -> Value {
        match dt {
            DataType::Primitive(p) => primitive(p),
            DataType::List(l) => match l.length {
                Some(n) => Value::Array((0..n).map(|_| self.value(&l.ty, generics)).collect()),
                None => Value::Array(vec![]),
            },
            DataType::Map(_) => Value::Object(Map::new()),
            DataType::Struct(s) => self.fields(&s.fields, generics),
            DataType::Enum(e) => match e.variants.iter().find(|(_, v)| !v.skip) {
                Some((name, v)) => match &v.fields {
                    Fields::Unit => Value::String(name.to_string()),
                    f => self.fields(f, generics),
                },
                None => Value::Null,
            },
            DataType::Tuple(t) if t.elements.is_empty() => Value::Null,
            DataType::Tuple(t) => Value::Array(t.elements.iter().map(|x| self.value(x, generics)).collect()),
            DataType::Nullable(_) => Value::Null,
            DataType::Intersection(parts) => {
                let mut out = Map::new();
                for p in parts {
                    if let Value::Object(o) = self.value(p, generics) {
                        out.extend(o);
                    }
                }
                Value::Object(out)
            }
            DataType::Generic(g) => match generics.iter().find(|(name, _)| name == g) {
                Some((_, bound)) => self.value(bound, &[]),
                None => Value::Null,
            },
            DataType::Reference(Reference::Named(r)) => match &r.inner {
                NamedReferenceType::Inline { dt, .. } => self.value(dt, generics),
                NamedReferenceType::Reference { generics: args, .. } => {
                    let args: Vec<(Generic, DataType)> = args.clone();
                    match self.types.get(r).and_then(|n| n.ty.as_ref()) {
                        Some(ty) => self.value(ty, &args),
                        None => Value::Null,
                    }
                }
                NamedReferenceType::Recursive(_) => Value::Null,
            },
            // `wire_shape` writes every number as the exporter's `Number`; no DTO holds another opaque type.
            DataType::Reference(Reference::Opaque(o)) if o.type_name().ends_with("Number") => Value::from(0),
            DataType::Reference(Reference::Opaque(_)) => Value::Null,
        }
    }

    fn fields(&mut self, fields: &Fields, generics: &[(Generic, DataType)]) -> Value {
        match fields {
            Fields::Unit => Value::Null,
            Fields::Unnamed(u) => {
                let present: Vec<&DataType> = u.fields.iter().filter_map(|f| f.ty.as_ref()).collect();
                match present.as_slice() {
                    [one] => self.value(one, generics),
                    many => Value::Array(many.iter().map(|x| self.value(x, generics)).collect()),
                }
            }
            Fields::Named(n) => {
                let mut out = Map::new();
                for (name, f) in &n.fields {
                    if f.optional {
                        continue;
                    }
                    if let Some(ty) = &f.ty {
                        out.insert(name.to_string(), self.value(ty, generics));
                    }
                }
                Value::Object(out)
            }
        }
    }
}

fn primitive(p: &Primitive) -> Value {
    match p {
        Primitive::bool => Value::Bool(false),
        Primitive::str | Primitive::char => Value::String(String::new()),
        _ => Value::from(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(serde::Serialize, specta::Type)]
    #[serde(rename_all = "snake_case")]
    #[allow(dead_code)]
    enum Band {
        Ok,
        Low,
    }

    #[derive(serde::Serialize, specta::Type)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    #[allow(dead_code)]
    enum Link {
        Silent { seconds: u32 },
        Failed { error: String },
    }

    #[derive(serde::Serialize, specta::Type)]
    #[allow(dead_code)]
    struct Inner {
        n: f64,
    }

    #[derive(serde::Serialize, specta::Type)]
    #[allow(dead_code)]
    struct Outer {
        #[serde(default)]
        written: u8,
        name: String,
        on: bool,
        count: u64,
        maybe: Option<Inner>,
        list: Vec<Inner>,
        pair: [f64; 2],
        band: Band,
        link: Link,
        #[serde(skip_serializing_if = "Option::is_none")]
        absent: Option<u8>,
        #[serde(flatten)]
        inner: Inner,
        #[serde(rename = "renamed")]
        was: u8,
    }

    #[test]
    fn every_field_at_zero_with_serde_applied() {
        assert_eq!(
            blank_of::<Outer>(),
            json!({
                "written": 0, "name": "", "on": false, "count": 0, "maybe": null, "list": [], "pair": [0, 0],
                "band": "ok", "link": {"kind": "silent", "seconds": 0}, "n": 0, "renamed": 0,
            })
        );
    }
}
