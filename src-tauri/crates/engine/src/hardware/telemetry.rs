use serde_json::Value;

// Older telemetry includes numeric flags as well as booleans. Preserve
// JavaScript's distinction between truthy flags and explicit success (===true).
pub(super) fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
fn decimal(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str()?.trim().parse().ok())
        .filter(|n| n.is_finite())
}
pub(super) fn number(v: &Value) -> Option<f64> {
    if let Some(n) = decimal(v) {
        return Some(n);
    }
    if let Some(on) = v.as_bool() {
        return Some(u8::from(on) as f64);
    }
    let s = v.as_str()?.trim();
    let radix = match s.as_bytes().get(..2)? {
        b"0x" | b"0X" => 16,
        b"0o" | b"0O" => 8,
        b"0b" | b"0B" => 2,
        _ => return None,
    };
    u64::from_str_radix(&s[2..], radix).ok().map(|n| n as f64)
}
pub(super) fn display(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) if n.is_f64() => n.as_f64().unwrap().to_string(),
        Some(value) => value.to_string(),
        None => "undefined".to_owned(),
    }
}
