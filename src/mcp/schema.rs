//! Checks tool arguments against the JSON Schema a service published.
//!
//! Supports the keywords tool definitions use. References are resolved inside
//! the document only; nothing is ever fetched.

use regex::Regex;
use serde_json::Value;

/// `None` when the schema itself cannot be used.
pub fn valid(schema: &Value, value: &Value) -> Option<bool> {
    check(schema, schema, value, 0)
}

fn check(root: &Value, schema: &Value, value: &Value, depth: usize) -> Option<bool> {
    if depth > 48 {
        return None;
    }
    let rules = match schema {
        Value::Bool(any) => return Some(*any),
        Value::Object(rules) => rules,
        _ => return None,
    };
    let all = |schemas: &Value| -> Option<Vec<bool>> {
        schemas.as_array()?.iter().map(|s| check(root, s, value, depth + 1)).collect()
    };
    for (word, rule) in rules {
        let ok = match word.as_str() {
            "$ref" => {
                let pointer = rule.as_str()?.strip_prefix('#')?;
                check(root, root.pointer(pointer)?, value, depth + 1)?
            }
            "type" => match rule {
                Value::String(name) => is_type(name, value),
                Value::Array(names) => names.iter().filter_map(Value::as_str).any(|n| is_type(n, value)),
                _ => return None,
            },
            "enum" => rule.as_array()?.iter().any(|v| same(v, value)),
            "const" => same(rule, value),
            "allOf" => all(rule)?.into_iter().all(|x| x),
            "anyOf" => all(rule)?.into_iter().any(|x| x),
            "oneOf" => all(rule)?.into_iter().filter(|x| *x).count() == 1,
            "not" => !check(root, rule, value, depth + 1)?,
            "if" => {
                let branch = if check(root, rule, value, depth + 1)? { "then" } else { "else" };
                match rules.get(branch) {
                    Some(next) => check(root, next, value, depth + 1)?,
                    None => true,
                }
            }
            _ => match value {
                Value::Object(_) => object(root, rules, word, rule, value, depth)?,
                Value::Array(items) => match word.as_str() {
                    "items" => {
                        let skip = rules.get("prefixItems").and_then(Value::as_array).map_or(0, Vec::len);
                        items
                            .iter()
                            .skip(skip)
                            .map(|v| check(root, rule, v, depth + 1))
                            .collect::<Option<Vec<_>>>()?
                            .into_iter()
                            .all(|x| x)
                    }
                    "prefixItems" => {
                        let pairs = rule.as_array()?.iter().zip(items);
                        pairs
                            .map(|(s, v)| check(root, s, v, depth + 1))
                            .collect::<Option<Vec<_>>>()?
                            .into_iter()
                            .all(|x| x)
                    }
                    "contains" => items
                        .iter()
                        .map(|v| check(root, rule, v, depth + 1))
                        .collect::<Option<Vec<_>>>()?
                        .into_iter()
                        .any(|x| x),
                    "minItems" => items.len() as f64 >= rule.as_f64()?,
                    "maxItems" => items.len() as f64 <= rule.as_f64()?,
                    "uniqueItems" => {
                        rule != &Value::Bool(true)
                            || items.iter().enumerate().all(|(i, a)| !items[..i].iter().any(|b| same(a, b)))
                    }
                    _ => true,
                },
                Value::String(text) => match word.as_str() {
                    "minLength" => text.chars().count() as f64 >= rule.as_f64()?,
                    "maxLength" => text.chars().count() as f64 <= rule.as_f64()?,
                    // Patterns this engine cannot express are left to the service.
                    "pattern" => Regex::new(rule.as_str()?).map_or(true, |p| p.is_match(text)),
                    _ => true,
                },
                Value::Number(number) => {
                    let n = number.as_f64()?;
                    match word.as_str() {
                        "minimum" => n >= rule.as_f64()?,
                        "maximum" => n <= rule.as_f64()?,
                        "exclusiveMinimum" => n > rule.as_f64()?,
                        "exclusiveMaximum" => n < rule.as_f64()?,
                        "multipleOf" => {
                            let parts = n / rule.as_f64()?;
                            (parts - parts.round()).abs() < 1e-9
                        }
                        _ => true,
                    }
                }
                _ => true,
            },
        };
        if !ok {
            return Some(false);
        }
    }
    Some(true)
}

fn object(
    root: &Value, rules: &serde_json::Map<String, Value>, word: &str, rule: &Value, value: &Value, depth: usize,
) -> Option<bool> {
    let map = value.as_object()?;
    let patterns = || -> Vec<(Regex, &Value)> {
        let list = rules.get("patternProperties").and_then(Value::as_object);
        list.map(|m| m.iter().filter_map(|(k, v)| Some((Regex::new(k).ok()?, v))).collect()).unwrap_or_default()
    };
    Some(match word {
        "properties" => {
            for (name, schema) in rule.as_object()? {
                if let Some(v) = map.get(name)
                    && !check(root, schema, v, depth + 1)?
                {
                    return Some(false);
                }
            }
            true
        }
        "patternProperties" => {
            for (pattern, schema) in patterns() {
                for (_, v) in map.iter().filter(|(k, _)| pattern.is_match(k)) {
                    if !check(root, schema, v, depth + 1)? {
                        return Some(false);
                    }
                }
            }
            true
        }
        "additionalProperties" => {
            let known = rules.get("properties").and_then(Value::as_object);
            let patterns = patterns();
            for (name, v) in map {
                let listed =
                    known.is_some_and(|k| k.contains_key(name)) || patterns.iter().any(|(p, _)| p.is_match(name));
                if !listed && !check(root, rule, v, depth + 1)? {
                    return Some(false);
                }
            }
            true
        }
        "required" => rule.as_array()?.iter().filter_map(Value::as_str).all(|name| map.contains_key(name)),
        "minProperties" => map.len() as f64 >= rule.as_f64()?,
        "maxProperties" => map.len() as f64 <= rule.as_f64()?,
        "propertyNames" => {
            for name in map.keys() {
                if !check(root, rule, &Value::String(name.clone()), depth + 1)? {
                    return Some(false);
                }
            }
            true
        }
        _ => true,
    })
}

fn is_type(name: &str, value: &Value) -> bool {
    match name {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.as_f64().is_some_and(|n| value.is_i64() || value.is_u64() || n.fract() == 0.0),
        _ => false,
    }
}

/// 1 and 1.0 are equal in JSON Schema.
fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn common_tool_schemas() {
        let schema = json!({"type": "object", "required": ["city"], "additionalProperties": false,
            "properties": {"city": {"type": "string", "minLength": 1, "maxLength": 5},
                "days": {"type": "integer", "minimum": 1, "maximum": 7}, "unit": {"enum": ["c", "f"]},
                "tags": {"type": "array", "items": {"$ref": "#/$defs/tag"}, "maxItems": 2},
                "when": {"anyOf": [{"type": "null"}, {"type": "string", "pattern": "^\\d{4}$"}]}},
            "$defs": {"tag": {"type": "string"}}});
        let ok = |v: Value| valid(&schema, &v);
        assert_eq!(ok(json!({"city": "上海", "days": 3.0, "unit": "c", "tags": ["a"], "when": null})), Some(true));
        for bad in [
            json!({}),
            json!({"city": ""}),
            json!({"city": "上海市浦东新区"}),
            json!({"city": "x", "days": 1.5}),
            json!({"city": "x", "days": 9}),
            json!({"city": "x", "unit": "k"}),
            json!({"city": "x", "more": 1}),
            json!({"city": "x", "tags": [1]}),
            json!({"city": "x", "tags": ["a", "b", "c"]}),
            json!({"city": "x", "when": "20"}),
            json!([]),
        ] {
            assert_eq!(ok(bad.clone()), Some(false), "{bad}");
        }
    }

    #[test]
    fn outside_references_are_refused() {
        assert_eq!(valid(&json!({"$ref": "https://example.org/x.json"}), &json!({})), None);
        assert_eq!(valid(&json!({"$ref": "#"}), &json!({})), None);
        assert_eq!(valid(&json!("x"), &json!({})), None);
    }

    #[test]
    fn combinations() {
        let one = json!({"oneOf": [{"type": "integer"}, {"minimum": 5}]});
        assert_eq!(
            (valid(&one, &json!(3)), valid(&one, &json!(7)), valid(&one, &json!(7.5))),
            (Some(true), Some(false), Some(true))
        );
        let cond = json!({"if": {"properties": {"a": {"const": 1}}, "required": ["a"]}, "then": {"required": ["b"]}});
        assert_eq!((valid(&cond, &json!({"a": 1})), valid(&cond, &json!({"a": 2}))), (Some(false), Some(true)));
    }
}
