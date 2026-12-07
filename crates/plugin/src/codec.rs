//! Cell values as JSON, both ways. What comes back from a plugin is untrusted: anything the
//! protocol doesn't allow, or too large to be a sheet value, becomes `#VALUE!`.

use gridcraft_core::{Array, CellError, Value};
use serde_json::{Value as Json, json};

/// The most cells a plugin's answer may hold (the size of a full column).
pub(crate) const MAX_CELLS: usize = 1_048_576;
/// The longest text a cell holds.
const MAX_TEXT_CHARS: usize = 32_767;

const CODES: [(CellError, &str); 11] = [
    (CellError::Null, "NULL"),
    (CellError::Div0, "DIV0"),
    (CellError::Value, "VALUE"),
    (CellError::Ref, "REF"),
    (CellError::Name, "NAME"),
    (CellError::Num, "NUM"),
    (CellError::NA, "NA"),
    (CellError::GettingData, "GETTING_DATA"),
    (CellError::Spill, "SPILL"),
    (CellError::Calc, "CALC"),
    (CellError::Circ, "CIRC"),
];

fn code(e: CellError) -> &'static str {
    CODES.iter().find(|(x, _)| *x == e).map_or("VALUE", |(_, c)| c)
}

/// The cell error a protocol error code names; an unknown code is `#VALUE!`.
pub(crate) fn error_from_code(c: &str) -> CellError {
    CODES.iter().find(|(_, x)| *x == c).map_or(CellError::Value, |(e, _)| *e)
}

fn cell_to_json(v: &Value) -> Json {
    match v {
        Value::Empty => Json::Null,
        // JSON has no NaN or infinity.
        Value::Number(n) => serde_json::Number::from_f64(*n).map_or_else(|| json!({"e": "NUM"}), Json::Number),
        Value::Text(s) => Json::String(s.to_string()),
        Value::Bool(b) => Json::Bool(*b),
        Value::Error(e) => json!({"e": code(*e)}),
        Value::Array(a) => cell_to_json(&a.data.first().cloned().unwrap_or_default()),
    }
}

/// A scalar is a bare cell; an array is a list of rows.
pub(crate) fn to_json(v: &Value) -> Json {
    match v {
        Value::Array(a) => Json::Array(a.data.chunks(a.cols.max(1)).map(|row| Json::Array(row.iter().map(cell_to_json).collect())).collect()),
        v => cell_to_json(v),
    }
}

fn cell_from_json(j: &Json) -> Option<Value> {
    Some(match j {
        Json::Null => Value::Empty,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => Value::Number(n.as_f64().filter(|f| f.is_finite())?),
        Json::String(s) => {
            if s.chars().nth(MAX_TEXT_CHARS).is_some() {
                return None;
            }
            Value::text(s.as_str())
        }
        Json::Object(o) => Value::Error(error_from_code(o.get("e").and_then(Json::as_str).filter(|_| o.len() == 1)?)),
        Json::Array(_) => return None,
    })
}

fn matrix_from_json(rows: &[Json]) -> Option<Value> {
    let cols = rows.first()?.as_array()?.len();
    if cols == 0 || rows.len().checked_mul(cols)? > MAX_CELLS {
        return None;
    }
    let mut data = Vec::with_capacity(rows.len() * cols);
    for row in rows {
        let row = row.as_array().filter(|r| r.len() == cols)?;
        for cell in row {
            data.push(cell_from_json(cell)?);
        }
    }
    // A 1×1 matrix is a scalar.
    if let [one] = data.as_slice() {
        return Some(one.clone());
    }
    Array::new(rows.len(), cols, data).map(Value::from)
}

/// Reads a plugin's answer: a cell, or a rectangular list of rows of cells.
pub(crate) fn from_json(j: &Json) -> Value {
    let v = match j {
        Json::Array(rows) => matrix_from_json(rows),
        cell => cell_from_json(cell),
    };
    v.unwrap_or(Value::Error(CellError::Value))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    fn matrix(rows: usize, cols: usize, data: Vec<Value>) -> Value {
        Value::from(Array::new(rows, cols, data).unwrap())
    }

    #[test]
    fn values_round_trip() {
        let cells = [
            Value::Empty,
            Value::Number(0.1 + 0.2),
            Value::Number(-1e300),
            Value::Number(46321.0),
            Value::text("curve#0a1b2c3d"),
            Value::text(""),
            Value::Bool(true),
            Value::Error(CellError::NA),
            Value::Error(CellError::Div0),
        ];
        for v in &cells {
            let text = serde_json::to_string(&to_json(v)).unwrap();
            assert_eq!(&from_json(&serde_json::from_str(&text).unwrap()), v, "{text}");
        }
        let m = matrix(3, 3, cells.to_vec());
        let text = serde_json::to_string(&to_json(&m)).unwrap();
        assert_eq!(from_json(&serde_json::from_str(&text).unwrap()), m, "{text}");
        assert_eq!(to_json(&matrix(1, 2, vec![Value::Number(1.0), Value::Empty])), json!([[1.0, null]]));
    }

    #[test]
    fn numbers_json_cannot_hold_are_num_errors() {
        assert_eq!(to_json(&Value::Number(f64::NAN)), json!({"e": "NUM"}));
        assert_eq!(to_json(&Value::Number(f64::INFINITY)), json!({"e": "NUM"}));
    }

    #[test]
    fn a_one_by_one_matrix_is_a_scalar() {
        assert_eq!(from_json(&json!([[7]])), Value::Number(7.0));
    }

    #[test]
    fn hostile_answers_are_value_errors() {
        let long = "x".repeat(MAX_TEXT_CHARS + 1);
        for bad in [
            json!([]),
            json!([[]]),
            json!([1, 2]),
            json!([[1, 2], [3]]),
            json!([[1, [2]]]),
            json!([[[1]]]),
            json!({"e": 1}),
            json!({"x": "NA"}),
            json!({"e": "NA", "extra": 1}),
            json!({}),
            json!(long),
            json!([[long]]),
        ] {
            assert_eq!(from_json(&bad), Value::Error(CellError::Value), "{bad}");
        }
        assert_eq!(from_json(&json!({"e": "NO_SUCH_CODE"})), Value::Error(CellError::Value));
        // 1e400 doesn't fit in a double; serde_json refuses it or reads infinity, and neither is a number here.
        if let Ok(j) = serde_json::from_str::<Json>("1e400") {
            assert_eq!(from_json(&j), Value::Error(CellError::Value));
        }
        let wide = Json::Array(vec![Json::Array(vec![Json::Null; MAX_CELLS + 1])]);
        assert_eq!(from_json(&wide), Value::Error(CellError::Value));
    }
}
