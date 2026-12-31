//! Typed settings keys (SET-112).

use serde::{Deserialize, Serialize};

/// A key's value. As text (on D-Bus and in the window) it is `true` or `false`, a decimal number,
/// or the string itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Str(String),
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bool(b) => write!(f, "{b}"),
            Self::Int(i) => write!(f, "{i}"),
            Self::Str(s) => f.write_str(s),
        }
    }
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}

impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Self::Int(v)
    }
}

impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Self::Str(v.to_owned())
    }
}

/// The values a key can have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Bool,
    /// `min` to `max`, in steps of `step` in the window; a file may have those between.
    Int {
        min: i64,
        max: i64,
        step: i64,
    },
    Choice(Vec<String>),
    Str,
}

/// One setting of a page, from its manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// Dotted, such as `wifi.auto-join`.
    pub id: String,
    pub kind: Kind,
    pub default: Value,
    pub description: String,
}

impl Key {
    /// Whether the key can have `value`.
    pub fn accepts(&self, value: &Value) -> bool {
        match (&self.kind, value) {
            (Kind::Bool, Value::Bool(_)) | (Kind::Str, Value::Str(_)) => true,
            (Kind::Int { min, max, .. }, Value::Int(i)) => (*min..=*max).contains(i),
            (Kind::Choice(all), Value::Str(s)) => all.contains(s),
            _ => false,
        }
    }

    /// The value written as `text`, if the key can have it.
    pub fn parse(&self, text: &str) -> Option<Value> {
        let value = match self.kind {
            Kind::Bool => Value::Bool(text.parse().ok()?),
            Kind::Int { .. } => Value::Int(text.trim().parse().ok()?),
            Kind::Choice(_) | Kind::Str => Value::Str(text.to_owned()),
        };
        self.accepts(&value).then_some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(kind: Kind, default: impl Into<Value>) -> Key {
        Key {
            id: "a.b".into(),
            kind,
            default: default.into(),
            description: String::new(),
        }
    }

    #[test]
    fn set_112_kinds_take_only_their_values() {
        let int = key(
            Kind::Int {
                min: 1,
                max: 9,
                step: 1,
            },
            5i64,
        );
        assert_eq!(int.parse("9"), Some(Value::Int(9)));
        assert_eq!(int.parse("10"), None);
        assert_eq!(int.parse("x"), None);
        assert!(!int.accepts(&true.into()));
        let choice = key(Kind::Choice(vec!["a".into(), "b".into()]), "a");
        assert_eq!(choice.parse("b"), Some("b".into()));
        assert_eq!(choice.parse("c"), None);
        assert_eq!(key(Kind::Bool, false).parse("true"), Some(true.into()));
        assert_eq!(key(Kind::Str, "").parse("5"), Some("5".into()));
    }

    #[test]
    fn values_are_plain_in_json() {
        let all: Vec<Value> = serde_json::from_str("[true, 5, \"x\"]").unwrap();
        assert_eq!(all, [true.into(), 5i64.into(), "x".into()]);
    }
}
