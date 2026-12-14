//! A sample is a blank plus the fields that matter to it.

use serde_json::Value;

/// `over` written onto `base`, objects merged key by key. A key `base` lacks panics (a renamed
/// or removed field), unless `base` is an empty object (a map, or a type with no fixed keys).
pub fn overlay(base: Value, over: Value) -> Value {
    merge(base, over, "")
}

fn merge(base: Value, over: Value, at: &str) -> Value {
    match (base, over) {
        (Value::Object(mut b), Value::Object(o)) => {
            let open = b.is_empty();
            for (k, v) in o {
                let path = format!("{at}/{k}");
                match b.remove(&k) {
                    Some(old) => {
                        b.insert(k, merge(old, v, &path));
                    }
                    None if open => {
                        b.insert(k, v);
                    }
                    None => panic!("overlay sets {path}, which the type does not have"),
                }
            }
            Value::Object(b)
        }
        (_, over) => over,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn merges_nested_objects_and_replaces_the_rest() {
        let base = json!({"a": 0, "b": {"c": "", "d": false}, "e": null, "m": {}});
        let got = overlay(base, json!({"b": {"d": true}, "e": {"x": 1}, "m": {"k": 2}}));
        assert_eq!(got, json!({"a": 0, "b": {"c": "", "d": true}, "e": {"x": 1}, "m": {"k": 2}}));
    }

    #[test]
    #[should_panic(expected = "overlay sets /b/zz")]
    fn an_unknown_key_panics() {
        overlay(json!({"b": {"c": 1}}), json!({"b": {"zz": 1}}));
    }
}
