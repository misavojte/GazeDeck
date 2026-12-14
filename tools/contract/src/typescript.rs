//! One flat TypeScript file of named types, as serde writes them.

use specta::Types;

use crate::wire_shape::wire_shape;

/// `types` exported serde-shaped (numbers as `number`) under `header`, declarations in name order.
pub fn render_types(types: Types, header: &str) -> String {
    specta_typescript::Typescript::default()
        .layout(specta_typescript::Layout::FlatFile)
        .header(header.to_string())
        .export(&wire_shape(types), specta_serde::Format)
        .expect("specta export: a serde with/serialize_with/deserialize_with field needs #[specta(type = ..)]")
}
