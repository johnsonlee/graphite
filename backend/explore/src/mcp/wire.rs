//! Stdio request IDs must survive the round trip even when two JSON numbers
//! would become the same f64. Keep the original token separate from its key.
use serde_json::{value::RawValue, Value};

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Key {
    Text(String),
    Number(String),
}

impl Key {
    pub(super) fn new(id: &Value, raw: Option<&RawValue>) -> Option<Self> {
        match id {
            Value::String(s) => Some(Self::Text(s.clone())),
            Value::Number(n) => Some(Self::Number(match raw {
                Some(token) => decimal(token.get()),
                None => decimal(&n.to_string()),
            })),
            _ => None,
        }
    }
}

// Canonical nonzero coefficient and decimal exponent. Never expand a power
// of ten or bound the exponent by the machine's integer range.
fn decimal(token: &str) -> String {
    let (base, exp) = token.split_once(['e', 'E']).unwrap_or((token, "0"));
    let fraction = base.split_once('.').map_or(0, |(_, f)| f.len());
    let digits = base.trim_start_matches('-').replace('.', "");
    let significant = digits.trim_end_matches('0');
    if significant.is_empty() {
        return "0".into();
    }
    let shift = (digits.len() - significant.len()) as i64 - fraction as i64;
    let sign = if base.starts_with('-') { "-" } else { "" };
    format!(
        "{sign}{}e{}",
        significant.trim_start_matches('0'),
        shifted(exp, shift)
    )
}

fn shifted(exp: &str, shift: i64) -> String {
    if let Ok(small) = exp.parse::<i64>() {
        return (i128::from(small) + i128::from(shift)).to_string();
    }
    // The exponent magnitude exceeds any possible shift by a string length,
    // so its sign cannot change. Carry the shift through its digits once.
    let negative = exp.starts_with('-');
    let mut carry = if negative { -shift } else { shift };
    let mut digits = Vec::new();
    for digit in exp.trim_start_matches(['+', '-']).bytes().rev() {
        let sum = i128::from(digit - b'0') + i128::from(carry);
        digits.push(b'0' + sum.rem_euclid(10) as u8);
        carry = sum.div_euclid(10) as i64;
    }
    if carry > 0 {
        digits.push(b'1');
    }
    while digits.last() == Some(&b'0') {
        digits.pop();
    }
    if negative {
        digits.push(b'-');
    }
    digits.into_iter().rev().map(char::from).collect()
}

type Fields<'a> = std::collections::HashMap<String, &'a RawValue>;

pub(super) enum Message {
    Single(Value, Option<Box<RawValue>>),
    Batch(Vec<Message>),
}

pub(super) fn parse(line: &str) -> Result<Message, Value> {
    // Parse the complete line first. This preserves quota validation and
    // exact error locations, and ordinary calls need no second parse.
    match super::parse_line(line) {
        Ok(message) if !needs_digits(&message) => Ok(ordinary(message)),
        Ok(_) => parse_item(line, 0),
        Err(error) => parse_item(line, 0).map_err(|_| error),
    }
}

fn needs_digits(message: &Value) -> bool {
    match message {
        Value::Array(batch) => batch.iter().any(needs_digits),
        _ => message
            .get("id")
            .or_else(|| message.pointer("/params/requestId"))
            .is_some_and(Value::is_f64),
    }
}

fn ordinary(value: Value) -> Message {
    match value {
        Value::Array(items) if !items.is_empty() => {
            Message::Batch(items.into_iter().map(ordinary).collect())
        }
        _ => Message::Single(value, None),
    }
}

fn parse_item(line: &str, depth: usize) -> Result<Message, Value> {
    if depth >= 127 {
        return Err(super::error_response(
            Value::Null,
            super::PARSE_ERROR,
            "Parse error: recursion limit exceeded",
        ));
    }
    // Only inspect the prefix here. The decoder must validate the original line.
    if line
        .trim_start_matches([' ', '\t', '\r', '\n'])
        .starts_with('[')
    {
        if let Ok(items) = serde_json::from_str::<Vec<&RawValue>>(line) {
            if !items.is_empty() {
                return items
                    .into_iter()
                    .map(|item| parse_item(item.get(), depth + 1))
                    .collect::<Result<_, _>>()
                    .map(Message::Batch);
            }
        }
    }
    let parsed = super::parse_line(line);
    let Some(token) = number_id(line) else {
        return Ok(Message::Single(parsed?, None));
    };
    let value = match parsed {
        Ok(value) => value,
        Err(_) => {
            // An exponent beyond f64 can fail parsing altogether. Substitute
            // only this validated number, leaving quota and payload bytes intact.
            let start = token.get().as_ptr() as usize - line.as_ptr() as usize;
            let mut copy = line.to_owned();
            copy.replace_range(start..start + token.get().len(), "0");
            super::parse_line(&copy)?
        }
    };
    Ok(Message::Single(value, Some(token.to_owned())))
}

fn number_id(line: &str) -> Option<&RawValue> {
    let fields: Fields = serde_json::from_str(line).ok()?;
    let token = match fields.get("id") {
        Some(id) => *id,
        None => {
            let params: Fields = serde_json::from_str(fields.get("params")?.get()).ok()?;
            *params.get("requestId")?
        }
    };
    matches!(token.get().as_bytes().first(), Some(b'-' | b'0'..=b'9')).then_some(token)
}

#[derive(serde::Serialize)]
#[serde(untagged)]
pub(super) enum Response {
    Plain(Value),
    WithId {
        id: Box<RawValue>,
        #[serde(flatten)]
        fields: serde_json::Map<String, Value>,
    },
    Batch(Vec<Response>),
}

impl Response {
    pub(super) fn new(value: Value, token: Option<Box<RawValue>>) -> Self {
        if let Some(id) = token {
            if value.get("id").is_some_and(Value::is_number) {
                let Value::Object(mut fields) = value else {
                    unreachable!()
                };
                fields.remove("id");
                return Self::WithId { id, fields };
            }
        }
        Self::Plain(value)
    }
}
