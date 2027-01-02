//! The inputs of the tools. The type that is read and the schema that is shown come from one
//! declaration.

use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

/// A value that can stand in the input of a tool.
pub trait Field: DeserializeOwned {
    const OPTIONAL: bool = false;

    fn schema() -> Value;
}

macro_rules! plain_fields {
    ($($kind:ty => $name:literal),+ $(,)?) => {
        $(impl Field for $kind {
            fn schema() -> Value {
                json!({ "type": $name })
            }
        })+
    };
}

plain_fields! {
    String => "string",
    PathBuf => "string",
    bool => "boolean",
    i32 => "integer",
    i64 => "integer",
    Map<String, Value> => "object",
}

macro_rules! count_fields {
    ($($kind:ty),+) => {
        $(impl Field for $kind {
            fn schema() -> Value {
                json!({ "type": "integer", "minimum": 0 })
            }
        })+
    };
}

count_fields!(u16, u32, u64, usize);

impl<T: Field> Field for Vec<T> {
    fn schema() -> Value {
        json!({ "type": "array", "items": T::schema() })
    }
}

impl<T: Field> Field for Option<T> {
    const OPTIONAL: bool = true;

    fn schema() -> Value {
        T::schema()
    }
}

/// A field of an input, as the schema shows it and as it is checked.
pub struct FieldSpec {
    pub name: &'static str,
    pub about: &'static str,
    pub optional: bool,
    pub schema: fn() -> Value,
    pub check: fn(&Value) -> Result<(), String>,
}

pub trait Input: DeserializeOwned {
    fn fields() -> Vec<FieldSpec>;
}

pub fn check<T: Field>(value: &Value) -> Result<(), String> {
    T::deserialize(value)
        .map(drop)
        .map_err(|error| error.to_string())
}

pub fn schema_of<T: Input>() -> Value {
    schema(&T::fields())
}

/// Not for each input on its own, which would compile all of it a hundred times.
fn schema(fields: &[FieldSpec]) -> Value {
    let required = fields
        .iter()
        .filter(|field| !field.optional)
        .map(|field| field.name)
        .collect::<Vec<_>>();
    let properties = fields
        .iter()
        .map(|field| {
            let mut schema = (field.schema)();
            schema["description"] = field.about.trim().into();
            (field.name.to_owned(), schema)
        })
        .collect::<Map<_, _>>();
    let mut schema = json!({
        "type": "object",
        "properties": properties,
        "additionalProperties": false,
    });
    if !required.is_empty() {
        schema["required"] = required.into();
    }
    schema
}

/// Reads an input. An error names the field it is about.
pub fn read<T: Input>(input: &Value) -> Result<T, String> {
    check_fields(&T::fields(), input)?;
    T::deserialize(input).map_err(|error| error.to_string())
}

fn check_fields(fields: &[FieldSpec], input: &Value) -> Result<(), String> {
    let given = input
        .as_object()
        .ok_or_else(|| "tool input must be a JSON object".to_owned())?;
    for field in fields {
        if let Some(value) = given.get(field.name) {
            (field.check)(value).map_err(|error| format!("field '{}': {error}", field.name))?;
        }
    }
    Ok(())
}

/// Declares an input. The comment above a field is its description in the schema.
macro_rules! input {
    ($name:ident { $($(#[doc = $about:literal])+ $field:ident: $kind:ty,)* }) => {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            $(pub $field: $kind,)*
        }

        impl $crate::agent::input::Input for $name {
            fn fields() -> Vec<$crate::agent::input::FieldSpec> {
                vec![$($crate::agent::input::FieldSpec {
                    name: stringify!($field),
                    about: concat!($($about),+),
                    optional: <$kind as $crate::agent::input::Field>::OPTIONAL,
                    schema: <$kind as $crate::agent::input::Field>::schema,
                    check: $crate::agent::input::check::<$kind>,
                },)*]
            }
        }
    };
}

/// Declares a choice between words.
macro_rules! choice {
    ($name:ident { $($variant:ident = $word:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
        pub enum $name {
            $(#[serde(rename = $word)] $variant,)+
        }

        impl $crate::agent::input::Field for $name {
            fn schema() -> serde_json::Value {
                serde_json::json!({ "type": "string", "enum": [$($word),+] })
            }
        }
    };
}

/// Takes the values of an enumeration of the app as a choice.
macro_rules! app_choice {
    ($($kind:ty),+ $(,)?) => {
        $(impl $crate::agent::input::Field for $kind {
            fn schema() -> serde_json::Value {
                serde_json::json!({ "type": "string", "enum": <$kind>::ALL })
            }
        })+
    };
}

macro_rules! tool {
    ($name:literal, $input:ty, $work:path, $about:expr $(,)?) => {
        $crate::agent::Tool {
            name: $name,
            about: $about,
            schema: $crate::agent::input::schema_of::<$input>,
            run: |value| $work($crate::agent::input::read::<$input>(value)?),
        }
    };
}

pub(super) use {app_choice, choice, input, tool};

input!(Nothing {});
