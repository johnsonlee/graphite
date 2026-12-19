//! Resolve Cypher quotas from the original JSON digits before a rounded f64 can
//! turn a fraction into an integer. Ordinary integer requests take one parse.
use serde_json::{value::RawValue, Map, Value};
use std::collections::HashMap;

use crate::guard::MAX_CYPHER_ROW_LIMIT;

type Fields<'a> = HashMap<String, &'a RawValue>;

/// Input is a syntactically valid JSON number. Shift the decimal point only
/// after removing trailing zeroes. Never allocate or loop by the exponent.
fn exact_limit(raw: &str) -> Option<i64> {
    if !matches!(raw.as_bytes().first(), Some(b'-' | b'0'..=b'9')) {
        return None;
    }
    let (mantissa, exponent) = raw.split_once(['e', 'E']).unwrap_or((raw, "0"));
    let fraction = mantissa.split_once('.').map_or(0, |(_, f)| f.len());
    let digits = mantissa.trim_start_matches('-').replace('.', "");
    let significant = digits.trim_end_matches('0');
    if significant.is_empty() {
        return Some(0);
    }
    if mantissa.starts_with('-') {
        return None;
    }
    let scale = exponent
        .parse::<i64>()
        .ok()?
        .checked_sub(fraction as i64)?
        .checked_add((digits.len() - significant.len()) as i64)?;
    let factor = 10_i64.checked_pow(u32::try_from(scale).ok()?)?;
    significant
        .parse::<i64>()
        .ok()?
        .checked_mul(factor)
        .filter(|&v| v <= MAX_CYPHER_ROW_LIMIT)
}

fn needs_digits(fields: &Map<String, Value>, per_graph: &str) -> bool {
    ["limit", per_graph]
        .iter()
        .any(|key| fields.get(*key).is_some_and(Value::is_f64))
}

fn parse_field(raw: &RawValue) -> Value {
    let literal = raw.get();
    if literal == "null" {
        return Value::Null;
    }
    // Keep invalid literals as non-numbers for the normal field-specific error.
    // In particular, never turn an invalid quota into an omitted one.
    exact_limit(literal).map_or_else(|| Value::from(literal), Value::from)
}

pub(crate) fn http(text: &str) -> serde_json::Result<Option<Map<String, Value>>> {
    match serde_json::from_str(text) {
        Ok(Value::Object(fields)) if !needs_digits(&fields, "perGraphLimit") => {
            return Ok(Some(fields))
        }
        Ok(Value::Object(_)) | Err(_) => {}
        _ => return Ok(None),
    }
    // RawValue can still read a valid object containing 1e400. Do not discard
    // its explicit limit when a query is also present in the URL.
    let Ok(raw) = serde_json::from_str::<Fields>(text) else {
        return Ok(None);
    };
    // A valid object with an out-of-range sibling is still a request body.
    // Reject it instead of falling back to potentially unbounded URL options.
    let mut fields = Map::new();
    for (key, value) in raw {
        let parsed = match key.as_str() {
            "limit" | "perGraphLimit" => parse_field(value),
            _ => serde_json::from_str(value.get())?,
        };
        fields.insert(key, parsed);
    }
    Ok(Some(fields))
}

fn needs_rpc_digits(message: &Value) -> bool {
    match message {
        Value::Array(batch) => batch.iter().any(needs_rpc_digits),
        _ => {
            message["method"] == "tools/call"
                && message["params"]["name"] == "cypher"
                && message["params"]["arguments"]
                    .as_object()
                    .is_some_and(|a| needs_digits(a, "per_graph_limit"))
        }
    }
}

pub(crate) fn rpc(bytes: &[u8]) -> serde_json::Result<Value> {
    let mut message: Value = serde_json::from_slice(bytes)?;
    if needs_rpc_digits(&message) {
        restore_rpc(&mut message, bytes)?;
    }
    Ok(message)
}

fn restore_rpc(message: &mut Value, bytes: &[u8]) -> serde_json::Result<()> {
    if let Value::Array(batch) = message {
        let raw: Vec<&RawValue> = serde_json::from_slice(bytes)?;
        for (call, literal) in batch.iter_mut().zip(raw) {
            if needs_rpc_digits(call) {
                restore_rpc(call, literal.get().as_bytes())?;
            }
        }
    } else {
        let fields: Fields = serde_json::from_slice(bytes)?;
        let params: Fields = serde_json::from_str(fields["params"].get())?;
        let args: Fields = serde_json::from_str(params["arguments"].get())?;
        for key in ["limit", "per_graph_limit"] {
            if let Some(raw) = args.get(key) {
                message["params"]["arguments"][key] = parse_field(raw);
            }
        }
    }
    Ok(())
}
