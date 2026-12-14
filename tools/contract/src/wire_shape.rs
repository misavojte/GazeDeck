//! The serialize shape: numbers as `number`, no serde `default`, no `Result`.

use specta::datatype::{DataType, Fields, NamedReferenceType, Primitive, Reference};
use specta::{Type, Types};

/// Numbers as `number` (a NaN emitted as `null` is declared only via
/// `#[specta(type = Option<f64>)]`); no serde `default`, since serde writes those fields.
pub fn wire_shape(types: Types) -> Types {
    let number = <specta_typescript::Number as Type>::definition(&mut Types::default());
    types.map(|mut ndt| {
        // specta registers `Result<T, E>` as a named enum; the wrappers unwrap it
        // and the exporter skips a named type without a body.
        if ndt.name == "Result" && matches!(ndt.module_path.as_ref(), "std::result" | "core::result") {
            ndt.ty = None;
        }
        if let Some(ty) = ndt.ty.as_mut() {
            walk_numbers(ty, &number);
        }
        ndt
    })
}

pub fn walk_numbers(dt: &mut DataType, number: &DataType) {
    match dt {
        DataType::Primitive(p) => {
            if !matches!(p, Primitive::bool | Primitive::str | Primitive::char) {
                *dt = number.clone();
            }
        }
        DataType::List(l) => walk_numbers(&mut l.ty, number),
        DataType::Map(m) => {
            walk_numbers(m.key_ty_mut(), number);
            walk_numbers(m.value_ty_mut(), number);
        }
        DataType::Struct(s) => {
            s.attributes.remove(specta::markers::SERDE_CONTAINER_DEFAULT);
            fields(&mut s.fields, number);
        }
        DataType::Enum(e) => {
            for (_, v) in e.variants.iter_mut() {
                fields(&mut v.fields, number);
            }
        }
        DataType::Tuple(t) => {
            for x in t.elements.iter_mut() {
                walk_numbers(x, number);
            }
        }
        DataType::Nullable(i) => walk_numbers(i, number),
        DataType::Intersection(v) => {
            for x in v.iter_mut() {
                walk_numbers(x, number);
            }
        }
        DataType::Reference(Reference::Named(r)) => match &mut r.inner {
            NamedReferenceType::Inline { dt, .. } => walk_numbers(dt, number),
            NamedReferenceType::Reference { generics, .. } => {
                for g in generics.iter_mut() {
                    walk_numbers(&mut g.1, number);
                }
            }
            _ => {}
        },
        _ => {}
    }
}

fn fields(f: &mut Fields, number: &DataType) {
    match f {
        Fields::Unnamed(u) => {
            for x in u.fields.iter_mut() {
                if let Some(ty) = x.ty.as_mut() {
                    walk_numbers(ty, number);
                }
            }
        }
        Fields::Named(n) => {
            for (_, x) in n.fields.iter_mut() {
                x.attributes.remove(specta::markers::SERDE_FIELD_DEFAULT);
                if let Some(ty) = x.ty.as_mut() {
                    walk_numbers(ty, number);
                }
            }
        }
        Fields::Unit => {}
    }
}
