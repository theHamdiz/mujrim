//! What holds for every tool.

use std::collections::BTreeSet;

use super::*;

pub fn call(name: &str, input: Value) -> Value {
    (tool(name).expect("a tool").run)(&input).unwrap_or_else(|error| panic!("{name}: {error}"))
}

pub fn refused(name: &str, input: Value) -> String {
    match (tool(name).expect("a tool").run)(&input) {
        Ok(answer) => panic!("{name} took {input}: {answer}"),
        Err(error) => error,
    }
}

fn arguments(words: &[&str]) -> impl Iterator<Item = OsString> {
    words
        .iter()
        .map(OsString::from)
        .collect::<Vec<_>>()
        .into_iter()
}

#[test]
fn every_schema_names_the_fields_its_tool_accepts() {
    for tool in tools() {
        let error = refused(tool.name, json!({ "no such field": 1 }));
        let (_, expected) = error
            .split_once("unknown field `no such field`")
            .unwrap_or_else(|| panic!("{}: {error}", tool.name));
        let accepted = expected
            .split('`')
            .skip(1)
            .step_by(2)
            .collect::<BTreeSet<_>>();
        let schema = (tool.schema)();
        let shown = schema["properties"].as_object().expect("properties");
        let shown = shown.keys().map(String::as_str).collect::<BTreeSet<_>>();
        assert_eq!(shown, accepted, "{}", tool.name);
        assert_eq!(schema["additionalProperties"], false);
    }
}

#[test]
fn required_fields_are_the_ones_a_tool_misses() {
    for tool in tools() {
        let schema = (tool.schema)();
        let Some(first) = schema["required"][0].as_str() else {
            continue;
        };
        let error = refused(tool.name, json!({}));
        assert!(
            error.contains(&format!("missing field `{first}`")),
            "{}: {error}",
            tool.name
        );
    }
}

#[test]
fn every_tool_is_described_once_and_in_words() {
    let mut names = BTreeSet::new();
    for tool in tools() {
        assert!(names.insert(tool.name), "{} is there twice", tool.name);
        assert!(tool.name.starts_with("app."));
        let described = answer(&Request::Describe(tool.name.to_owned())).expect("a description");
        let spec = &described["tool"];
        assert_eq!(spec["name"], tool.name);
        assert!(
            spec["description"]
                .as_str()
                .is_some_and(|text| text.ends_with('.'))
        );
        for (name, field) in spec["input_schema"]["properties"]
            .as_object()
            .expect("fields")
        {
            let about = field["description"].as_str().unwrap_or_default();
            assert!(about.ends_with('.'), "{} {name}: {about}", tool.name);
            assert!(field["type"].is_string(), "{} {name}", tool.name);
        }
    }
    let list = answer(&Request::List).expect("a list");
    assert_eq!(list["tools"].as_array().map(Vec::len), Some(names.len()));
}

#[test]
fn a_wrong_value_names_its_field() {
    let error = refused("app.library.list", json!({ "limit": "ten" }));
    assert!(error.starts_with("field 'limit': invalid type"), "{error}");
    let error = refused("app.review.run", json!({ "pace": "slow" }));
    assert!(
        error.contains("'pace'") && error.contains("thorough"),
        "{error}"
    );
}

#[test]
fn arguments_are_read_in_any_order() {
    let words = ["call", "--pretty", "app.settings.read", "--input", "{}"];
    let wanted = Request::Call {
        tool: "app.settings.read".to_owned(),
        input: "{}".to_owned(),
    };
    assert_eq!(parse(arguments(&words)), Ok((wanted, true)));
    assert_eq!(parse(arguments(&["list"])), Ok((Request::List, false)));
    for wrong in [
        &["list", "app"][..],
        &["call"],
        &["fly"],
        &["list", "--loud"],
        &[],
    ] {
        assert!(parse(arguments(wrong)).is_err_and(|error| error.contains("usage")));
    }
}

#[test]
fn errors_are_those_of_the_other_tools() {
    let call = |tool: &str, input: &str| {
        answer(&Request::Call {
            tool: tool.to_owned(),
            input: input.to_owned(),
        })
        .expect_err("an error")
    };
    assert_eq!(call("app.none", "{}"), "unknown tool 'app.none'");
    assert!(call("app.settings.read", "{").starts_with("invalid JSON in --input"));
    assert_eq!(
        call("app.settings.read", "[1]"),
        "tool input must be a JSON object"
    );
}
