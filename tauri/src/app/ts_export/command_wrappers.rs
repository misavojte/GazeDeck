#![cfg(test)]
//! `app/lib/api.ts`: one typed `invoke` wrapper per registered command.

use std::collections::BTreeSet;

use specta::datatype::{DataType, NamedReference, NamedReferenceType, Reference};
use specta::{Format as _, Types};
use specta_typescript::Typescript;

use super::roots::collected;
use super::staleness::{normalise, BLESS};
use gazedeck_contract::{walk_numbers as walk, wire_shape};

/// `snake_case` to `lowerCamelCase`.
pub(super) fn lower_camel(s: &str) -> String {
    let mut out = String::new();
    for (i, part) in s.split('_').enumerate() {
        if i == 0 {
            out.push_str(part);
        } else {
            let mut c = part.chars();
            if let Some(f) = c.next() {
                out.extend(f.to_uppercase());
                out.push_str(c.as_str());
            }
        }
    }
    out
}

/// The key Tauri reads for a Rust argument identifier.
fn invoke_key(ident: &str) -> String {
    lower_camel(ident)
}

/// What a signature is rendered against.
struct Ctx<'a> {
    wired: &'a Types,
    mapped: &'a Types,
    number: DataType,
}

fn is_result(r: &NamedReference, types: &Types) -> bool {
    types
        .get(r)
        .is_some_and(|n| n.name == "Result" && matches!(n.module_path.as_ref(), "std::result" | "core::result"))
}

fn ts(dt: &DataType, cx: &Ctx) -> String {
    let mut dt = dt.clone();
    walk(&mut dt, &cx.number);
    let format = specta_serde::Format;
    let dt = format.map_type(cx.wired, &dt).expect("serde format maps the type");
    specta_typescript::primitives::reference(&Typescript::default(), cx.mapped, &dt)
        .expect("a wrapper type renders")
}

/// The success type of a command's result.
fn ts_ret(res: Option<&DataType>, cx: &Ctx) -> String {
    let Some(dt) = res else {
        return "void".to_string();
    };
    let ok = match dt {
        DataType::Reference(Reference::Named(r)) if is_result(r, cx.wired) => match &r.inner {
            NamedReferenceType::Reference { generics, .. } => generics[0].1.clone(),
            other => panic!("a Result return is a plain reference, not {other:?}"),
        },
        _ => dt.clone(),
    };
    if matches!(&ok, DataType::Tuple(t) if t.elements.is_empty()) {
        return ts_ret(None, cx);
    }
    ts(&ok, cx)
}

fn jsdoc(docs: &str) -> String {
    let lines: Vec<&str> = docs.lines().map(str::trim_end).collect();
    if lines.iter().all(|l| l.trim().is_empty()) {
        return String::new();
    }
    let mut out = String::from("/**\n");
    for l in lines {
        let l = l.strip_prefix(' ').unwrap_or(l);
        if l.is_empty() {
            out.push_str(" *\n");
        } else {
            out.push_str(&format!(" * {l}\n"));
        }
    }
    out.push_str(" */\n");
    out
}

/// One registered command as TypeScript sees it.
struct Command {
    name: String,
    docs: String,
    /// (invoke key, type).
    params: Vec<(String, String)>,
    ret: String,
}

/// Wire types the wrappers' signatures name; docs left out, so a doc mention imports nothing.
fn used_types(commands: &[Command], known: &BTreeSet<String>) -> BTreeSet<String> {
    commands
        .iter()
        .flat_map(|c| c.params.iter().map(|(_, t)| t.as_str()).chain([c.ret.as_str()]))
        .flat_map(|s| s.split(|c: char| !(c.is_alphanumeric() || c == '_')))
        .filter(|t| known.contains(*t))
        .map(str::to_string)
        .collect()
}

#[test]
fn a_doc_comment_type_name_adds_no_import() {
    let known: BTreeSet<String> = ["DeviceStatus", "StudyProfile"].map(String::from).into();
    let c = Command {
        name: "probe".into(),
        docs: "Answers no DeviceStatus.".into(),
        params: vec![("id".into(), "number".into())],
        ret: "StudyProfile[]".into(),
    };
    assert_eq!(used_types(&[c], &known), BTreeSet::from(["StudyProfile".to_string()]));
}

/// The registered commands, and every wire type name.
fn commands() -> (Vec<Command>, BTreeSet<String>) {
    let (types, functions) = collected();
    let wired = wire_shape(types);
    let format = specta_serde::Format;
    let mapped = format.map_types(&wired).expect("serde format maps the types");
    let cx = Ctx {
        wired: &wired,
        mapped: &mapped,
        number: <specta_typescript::Number as specta::Type>::definition(&mut Types::default()),
    };
    let commands = functions
        .iter()
        .map(|f| Command {
            name: f.name.to_string(),
            docs: f.docs.to_string(),
            params: f.args.iter().map(|(name, dt)| (invoke_key(name), ts(dt, &cx))).collect(),
            ret: ts_ret(f.result.as_ref(), &cx),
        })
        .collect();
    let known = wired.into_unsorted_iter().filter(|n| n.name != "Result").map(|n| n.name.to_string()).collect();
    (commands, known)
}

/// `AppCommandMap` in types.ts: each command's invoke arguments and answer; the mock backend is typed by it.
pub(super) fn render_command_map() -> String {
    let mut out = String::from("\nexport type AppCommandMap = {\n");
    for c in commands().0 {
        let args: Vec<String> = c.params.iter().map(|(k, t)| format!("{k}: {t}")).collect();
        let args = if args.is_empty() { "Record<string, never>".to_string() } else { format!("{{ {} }}", args.join("; ")) };
        out.push_str(&format!("\t\"{}\": {{ args: {args}; ret: {} }};\n", c.name, c.ret));
    }
    out.push_str("};\n");
    out
}

pub(super) fn render_api() -> String {
    let (commands, known) = commands();
    let mut body = String::new();
    for c in &commands {
        let params: Vec<String> = c.params.iter().map(|(k, t)| format!("{k}: {t}")).collect();
        let keys: Vec<&str> = c.params.iter().map(|(k, _)| k.as_str()).collect();
        body.push_str(&jsdoc(&c.docs));
        let args = if keys.is_empty() { String::new() } else { format!(", {{ {} }}", keys.join(", ")) };
        body.push_str(&format!(
            "export const {} = ({}) =>\n  invoke<{}>(\"{}\"{args});\n\n",
            lower_camel(&c.name),
            params.join(", "),
            c.ret,
            c.name
        ));
    }
    let mut used = used_types(&commands, &known);
    used.insert("AppEventMap".to_string());
    let names = used.into_iter().collect::<Vec<_>>().join(", ");
    normalise(&format!(
        "// Generated by tauri/src/app/ts_export/ from the #[tauri::command] signatures. Do not edit. Bless: {BLESS}\n\
         import {{ invoke }} from \"@tauri-apps/api/core\";\n\
         import {{ listen, type UnlistenFn }} from \"@tauri-apps/api/event\";\n\
         import type {{ {names} }} from \"./types\";\n\n\
         {body}\
         export const listenEvent = <K extends keyof AppEventMap>(\n  name: K,\n  cb: (payload: AppEventMap[K]) => void,\n): Promise<UnlistenFn> =>\n  listen<AppEventMap[K]>(name, (ev) => cb(ev.payload));\n"
    ))
}
