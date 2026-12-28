//! Words for the fields whose own comment speaks to the programmer or that
//! have none, and what a type cannot say: the values a text can have, and that
//! an unknown number is sent as null. A comment in the code is the better
//! place where it can say the same. The form of words.txt:
//!
//! ```text
//! [Type] What it is.
//! field: What it is.
//! field?: What it is; it can be null.
//! field = one | two: What it is, one of these values.
//! 'value': What this value of an enum means.
//! ```
//!
//! Without words after the colon the comment stays.

use serde_json::{json, Map, Value};

const WORDS: &str = include_str!("words.txt");

/// Put the words into the schemas. An entry for a type, field or value that is
/// not there stops the build: it was renamed or removed, and so were its words.
pub fn correct(schemas: &mut Map<String, Value>) {
    let mut names = Vec::new();
    let mut gone = Vec::new();
    for line in WORDS.lines().filter(|l| !l.is_empty()) {
        if let Some((name, words)) = line.strip_prefix('[').and_then(|l| l.split_once(']')) {
            names = vec![name.to_string(), format!("{name}Request")];
            names.retain(|name| schemas.contains_key(name));
            if names.is_empty() {
                gone.push(format!("[{name}]"));
            }
            for name in names.iter().filter(|_| !words.is_empty()) {
                schemas[name]["description"] = words.trim().into();
            }
            continue;
        }
        let (field, words) = line.split_once(':').expect(line);
        for name in &names {
            let found = match field.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
                Some(value) => value_of(&mut schemas[name], value, words.trim()),
                None => {
                    let (field, change) = change_of(field, words.trim());
                    field_of(&mut schemas[name], field, &change)
                }
            };
            if !found {
                gone.push(format!("[{name}] {field}"));
            }
        }
    }
    assert!(gone.is_empty(), "words.txt has words for {gone:#?}");
}

/// Describe one value of an enum.
fn value_of(schema: &mut Value, value: &str, words: &str) -> bool {
    apart(schema);
    let cases = schema.get_mut("oneOf").and_then(Value::as_array_mut);
    let mut cases = cases.into_iter().flatten();
    let case = cases.find(|case| case["const"] == value);
    case.map(|case| case["description"] = words.into())
        .is_some()
}

/// Give each value of an enum a form of its own. Those without a comment come
/// as one list.
fn apart(schema: &mut Value) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    let forms = match (object.remove("enum"), object.remove("oneOf")) {
        (Some(values), _) => {
            object.remove("type");
            vec![json!({ "enum": values })]
        }
        (None, Some(Value::Array(forms))) => forms,
        _ => return,
    };
    let forms = forms.into_iter().flat_map(|mut form| {
        let values = form.get_mut("enum").map(Value::take);
        match values {
            Some(Value::Array(values)) => values
                .into_iter()
                .map(|value| json!({ "type": "string", "const": value }))
                .collect(),
            _ => vec![form],
        }
    });
    object.insert("oneOf".into(), forms.collect());
}

/// The name of the field in an entry, and what the entry changes.
fn change_of<'a>(entry: &'a str, words: &'a str) -> (&'a str, impl Fn(&mut Value) + 'a) {
    let (field, values) = entry.split_once(" = ").unwrap_or((entry, ""));
    let nullable = field.ends_with('?');
    let values: Vec<Value> = values
        .split(" | ")
        .filter(|v| !v.is_empty())
        .map(|v| v.parse::<i64>().map_or_else(|_| v.into(), Value::from))
        .collect();
    let change = move |schema: &mut Value| {
        // Any value at all is `true`, which has no room for words.
        if schema.is_boolean() {
            *schema = Value::Object(Map::new());
        }
        if !words.is_empty() {
            schema["description"] = words.into();
        }
        if nullable {
            assert!(schema["type"].is_string(), "{entry}: {schema}");
            let one = schema["type"].take();
            schema["type"] = vec![one, "null".into()].into();
        }
        if !values.is_empty() {
            let mut values = values.clone();
            if schema["type"].is_array() {
                values.push(Value::Null);
            }
            schema["enum"] = values.into();
        }
    };
    (field.trim_end_matches('?'), change)
}

/// Change one field, also where a type has a form for each case.
fn field_of(schema: &mut Value, field: &str, change: &impl Fn(&mut Value)) -> bool {
    let mut found = false;
    if let Some(field) = schema.pointer_mut(&format!("/properties/{field}")) {
        found = true;
        change(field);
    }
    for cases in ["oneOf", "anyOf", "allOf"] {
        let cases = schema.get_mut(cases).and_then(Value::as_array_mut);
        for case in cases.into_iter().flatten() {
            found |= field_of(case, field, change);
        }
    }
    found
}
