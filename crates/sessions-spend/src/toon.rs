//! A reader for TOON, the compact text format Bitrefill's server answers in
//! (checked against its live answers, December 2026). It looks like this:
//!
//! ```text
//! found: 259
//! categories[2]{count,value}:
//!   70,food
//!   57,restaurants
//! products[1]:
//!   - _id: amazon_ca-canada
//!     countries[1]: CA
//!     name: Amazon.ca Canada
//! range:
//!   min: 5
//! ```
//!
//! Objects are indented `key: value` lines; `key[N]: a,b` is a short list;
//! `key[N]{f1,f2}:` a table with one row per line; `key[N]:` a list of
//! `- ` items. Strings are quoted when they need to be.
//!
//! The reader is forgiving: text it doesn't understand becomes a string or is
//! skipped, never an error, because what comes back is only ever shown or
//! searched for known fields.

use serde_json::{Map, Number, Value};

struct Line<'a> {
    indent: usize,
    text: &'a str,
}

/// Read TOON text into JSON.
pub fn decode(input: &str) -> Value {
    let lines: Vec<Line> = input
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let text = l.trim_start_matches(' ');
            Line {
                indent: l.len() - text.len(),
                text: text.trim_end(),
            }
        })
        .collect();
    let Some(first) = lines.first() else {
        return Value::Null;
    };
    // A bare list at the top: `[2]: a,b`, `[2]{x,y}:` or `[2]:`.
    if first.text.starts_with('[') {
        let mut pos = 1;
        let (_, value) = field(&lines, &mut pos, first.indent, first.text);
        return value;
    }
    // One line that isn't `key: value`: a single value.
    if lines.len() == 1 && split_key(first.text).is_none() {
        return scalar(first.text);
    }
    let mut pos = 0;
    Value::Object(fields(&lines, &mut pos, first.indent))
}

/// The `key: value` lines at exactly `indent`, from `pos` on.
fn fields(lines: &[Line], pos: &mut usize, indent: usize) -> Map<String, Value> {
    let mut out = Map::new();
    while let Some(line) = lines.get(*pos) {
        if line.indent < indent {
            break;
        }
        *pos += 1;
        // Deeper than expected, or a stray list item: not ours, skip it.
        if line.indent > indent || is_item(line.text) {
            continue;
        }
        let (key, value) = field(lines, pos, indent, line.text);
        out.insert(key, value);
    }
    out
}

fn is_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

/// A field's key, its list header if it has one, and what follows the colon.
struct Head<'a> {
    key: String,
    /// `[N]`, with the row separator when one is named (`[N|]`).
    list: Option<char>,
    /// `{a,b}` column names.
    columns: Option<Vec<String>>,
    rest: &'a str,
}

/// Split `key: rest`, `key[N]: rest` or `key[N]{a,b}: rest`. `None` when the
/// text isn't a field.
fn split_key(text: &str) -> Option<Head<'_>> {
    let (key, mut after) = if let Some(body) = text.strip_prefix('"') {
        let end = quote_end(body)?;
        (unquote(&body[..end]), &body[end + 1..])
    } else {
        let end = text.find([':', '['])?;
        let key = &text[..end];
        if key.contains(' ') || key.contains('"') {
            return None;
        }
        (key.to_string(), &text[end..])
    };
    let mut list = None;
    let mut columns = None;
    if let Some(body) = after.strip_prefix('[') {
        let end = body.find(']')?;
        let inside = &body[..end];
        let sep = match inside.chars().last() {
            Some(c) if c == '|' || c == '\t' => c,
            _ => ',',
        };
        if !inside.trim_end_matches(['|', '\t']).chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        list = Some(sep);
        after = &body[end + 1..];
        if let Some(body) = after.strip_prefix('{') {
            let end = body.find('}')?;
            columns = Some(split_row(&body[..end], sep).into_iter().map(|c| text_of(&c)).collect());
            after = &body[end + 1..];
        }
    }
    let rest = after.strip_prefix(':')?;
    if !(rest.is_empty() || rest.starts_with(' ')) {
        return None;
    }
    Some(Head {
        key,
        list,
        columns,
        rest: rest.trim(),
    })
}

/// One field whose first line is `text`; `pos` is at the line after it.
/// Its nested lines are the ones indented deeper than `indent`.
fn field(lines: &[Line], pos: &mut usize, indent: usize, text: &str) -> (String, Value) {
    let Some(head) = split_key(text) else {
        return (text.to_string(), Value::Null);
    };
    let deeper = |pos: usize| lines.get(pos).filter(|l| l.indent > indent).map(|l| l.indent);
    let value = match (head.list, head.columns) {
        // `key[N]{a,b}:` then one row per line.
        (Some(sep), Some(columns)) => {
            let mut rows = Vec::new();
            if let Some(row_indent) = deeper(*pos) {
                while let Some(line) = lines.get(*pos).filter(|l| l.indent >= row_indent) {
                    *pos += 1;
                    if line.indent > row_indent {
                        continue;
                    }
                    let cells = split_row(line.text, sep);
                    let row: Map<String, Value> = columns
                        .iter()
                        .zip(cells.iter())
                        .map(|(c, v)| (c.clone(), scalar(v)))
                        .collect();
                    rows.push(Value::Object(row));
                }
            }
            Value::Array(rows)
        }
        // `key[N]: a,b,c`
        (Some(sep), None) if !head.rest.is_empty() => {
            Value::Array(split_row(head.rest, sep).iter().map(|v| scalar(v)).collect())
        }
        // `key[N]:` then `- ` items (or nothing: an empty list).
        (Some(_), None) => {
            let mut items = Vec::new();
            if let Some(item_indent) = deeper(*pos) {
                while let Some(line) = lines.get(*pos).filter(|l| l.indent >= item_indent) {
                    *pos += 1;
                    if line.indent > item_indent || !is_item(line.text) {
                        continue;
                    }
                    items.push(item(lines, pos, item_indent, line.text));
                }
            }
            Value::Array(items)
        }
        // `key: value`
        (None, _) if !head.rest.is_empty() => scalar(head.rest),
        // `key:` then its own fields, or nothing: an empty object.
        (None, _) => match deeper(*pos) {
            Some(child) => Value::Object(fields(lines, pos, child)),
            None => Value::Object(Map::new()),
        },
    };
    (head.key, value)
}

/// A `- ` list item at `indent`: a value, or an object whose first field is
/// on the same line and whose other fields sit two spaces further in.
fn item(lines: &[Line], pos: &mut usize, indent: usize, text: &str) -> Value {
    let body = text.strip_prefix('-').unwrap_or(text).trim_start();
    if body.is_empty() {
        return Value::Object(Map::new());
    }
    let own = indent + 2;
    if split_key(body).is_none() {
        return scalar(body);
    }
    if body.starts_with('[') {
        return field(lines, pos, own, body).1;
    }
    let mut object = Map::new();
    let (key, value) = field(lines, pos, own, body);
    object.insert(key, value);
    if lines.get(*pos).is_some_and(|l| l.indent == own && !is_item(l.text)) {
        object.extend(fields(lines, pos, own));
    }
    Value::Object(object)
}

/// Index of the closing quote in `body` (the text after an opening quote).
fn quote_end(body: &str) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in body.char_indices() {
        match c {
            '\\' if !escaped => escaped = true,
            '"' if !escaped => return Some(i),
            _ => escaped = false,
        }
    }
    None
}

fn unquote(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Split a row on `sep`, leaving separators inside quotes alone.
fn split_row(row: &str, sep: char) -> Vec<String> {
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut escaped = false;
    for c in row.chars() {
        if quoted {
            cell.push(c);
            match c {
                '\\' if !escaped => escaped = true,
                '"' if !escaped => quoted = false,
                _ => escaped = false,
            }
        } else if c == '"' {
            quoted = true;
            cell.push(c);
        } else if c == sep {
            cells.push(std::mem::take(&mut cell).trim().to_string());
        } else {
            cell.push(c);
        }
    }
    cells.push(cell.trim().to_string());
    cells
}

/// A cell as plain text (quotes removed).
fn text_of(cell: &str) -> String {
    match scalar(cell) {
        Value::String(s) => s,
        other => other.to_string(),
    }
}

fn scalar(raw: &str) -> Value {
    let s = raw.trim();
    if let Some(body) = s.strip_prefix('"') {
        if let Some(end) = quote_end(body) {
            if end + 1 == body.len() {
                return Value::String(unquote(&body[..end]));
            }
        }
        return Value::String(s.to_string());
    }
    match s {
        "true" => return Value::Bool(true),
        "false" => return Value::Bool(false),
        "null" => return Value::Null,
        // Empty lists and objects are written out (seen live: `keywords: []`).
        "[]" => return Value::Array(Vec::new()),
        "{}" => return Value::Object(Map::new()),
        _ => {}
    }
    if looks_numeric(s) {
        if let Ok(n) = s.parse::<i64>() {
            return Value::Number(n.into());
        }
        if let Some(n) = s.parse::<f64>().ok().and_then(Number::from_f64) {
            return Value::Number(n);
        }
    }
    Value::String(s.to_string())
}

/// A JSON-style number (so `007`, `1e` or `+5` stay text).
fn looks_numeric(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    let (whole, rest) = match digits.find(['.', 'e', 'E']) {
        Some(i) => digits.split_at(i),
        None => (digits, ""),
    };
    if whole.is_empty() || !whole.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    if whole.len() > 1 && whole.starts_with('0') {
        return false;
    }
    rest.is_empty() || s.parse::<f64>().is_ok_and(f64::is_finite)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn objects_lists_and_tables() {
        let v = decode(
            "found: 2\npage: 1\ntags[3]: a,b,\"c,d\"\nempty[0]:\nrange:\n  min: 5\n  max: 500\n  step: 0.01\n  note: \"Custom: pass any value, [min, max]\"\nrows[2]{count,value}:\n  70,food\n  57,\"a \\\"b\\\"\"\nurl: \"https://example.com/x/\"\nok: true\nnothing: null\n",
        );
        assert_eq!(
            v,
            json!({
                "found": 2,
                "page": 1,
                "tags": ["a", "b", "c,d"],
                "empty": [],
                "range": { "min": 5, "max": 500, "step": 0.01, "note": "Custom: pass any value, [min, max]" },
                "rows": [{ "count": 70, "value": "food" }, { "count": 57, "value": "a \"b\"" }],
                "url": "https://example.com/x/",
                "ok": true,
                "nothing": null,
            })
        );
    }

    #[test]
    fn list_items_are_objects_with_nested_fields() {
        let v = decode(
            "orders[2]:\n  - id: abc\n    status: delivered\n    redemption_info:\n      code: \"1234 5678\"\n      extraFields:\n        pin: \"0042\"\n    tags[2]: x,y\n  - id: def\n    product:\n      name: Shop\nafter: 1\n",
        );
        assert_eq!(
            v,
            json!({
                "orders": [
                    { "id": "abc", "status": "delivered", "redemption_info": { "code": "1234 5678", "extraFields": { "pin": "0042" } }, "tags": ["x", "y"] },
                    { "id": "def", "product": { "name": "Shop" } },
                ],
                "after": 1,
            })
        );
    }

    #[test]
    fn first_field_of_an_item_can_be_nested() {
        let v = decode("items[1]:\n  - payment:\n      address: lnbc1\n    id: 7\n");
        assert_eq!(v, json!({ "items": [{ "payment": { "address": "lnbc1" }, "id": 7 }] }));
    }

    #[test]
    fn plain_values_and_lists_at_the_top() {
        assert_eq!(decode("hello there"), json!("hello there"));
        assert_eq!(decode("[2]: 1,2"), json!([1, 2]));
        assert_eq!(decode("[2]:\n  - a\n  - b: 1\n"), json!(["a", { "b": 1 }]));
        assert_eq!(decode(""), Value::Null);
    }

    #[test]
    fn text_that_only_looks_like_a_number_stays_text() {
        let v = decode("pin: \"0042\"\ncode: 0042\nzip: 90210\nprice: \"5.22\"\nver: 1.2.3\nneg: -3\n");
        assert_eq!(v, json!({ "pin": "0042", "code": "0042", "zip": 90210, "price": "5.22", "ver": "1.2.3", "neg": -3 }));
    }

    #[test]
    fn odd_input_never_panics() {
        for s in ["- stray", "a:\n      b: 1\n  c: 2", "k[x]: 1", "\"unterminated: 1", "k[2]{a,b}:\nnext: 1", ": :", "k[3]:\n- a"] {
            let _ = decode(s);
        }
        assert_eq!(decode("k[2]{a,b}:\nnext: 1"), json!({ "k": [], "next": 1 }));
    }

    #[test]
    fn real_search_answer() {
        let v = decode(include_str!("../tests/fixtures/search.toon"));
        assert_eq!(v["found"], 259);
        assert_eq!(v["categories"].as_array().unwrap().len(), 37);
        assert_eq!(v["categories"][0], json!({ "count": 70, "highlighted": "food", "value": "food" }));
        let products = v["products"].as_array().unwrap();
        assert_eq!(products.len(), 6);
        assert_eq!(products[0]["_id"], "amazon_ca-canada");
        assert_eq!(products[0]["name"], "Amazon.ca Canada");
        assert_eq!(products[0]["keywords"], json!([]));
        assert_eq!(products[1]["categories"], json!(["food", "food-delivery"]));
        assert_eq!(products[5]["product_url"], "https://www.bitrefill.com/esso-and-mobil-canada/");
        assert_eq!(products[5]["in_stock"], true);
    }

    #[test]
    fn real_product_answers() {
        let v = decode(include_str!("../tests/fixtures/details-cad.toon"));
        assert_eq!(v["id"], "esso-and-mobil-canada");
        assert_eq!(v["ratings"]["score_distribution"], json!([0, 0, 0, 1, 17]));
        assert_eq!(v["reviews"].as_array().unwrap().len(), 3);
        assert_eq!(v["reviews"][0]["score"], 5);
        assert_eq!(v["packages"].as_array().unwrap().len(), 13);
        assert_eq!(v["packages"][0], json!({ "package_value": "5", "package_currency": "CAD", "payment_price": "5.22", "payment_currency": "CAD" }));
        assert_eq!(v["range"]["max"], 500);
        assert!(v["instructions"].as_str().unwrap().contains("<li>"));
        assert_eq!(v["payment_methods"]["address_based"].as_array().unwrap().len(), 24);
        assert_eq!(v["payment_methods"]["balance"], json!(["balance", "cashback"]));

        let v = decode(include_str!("../tests/fixtures/details-btc.toon"));
        assert_eq!(v["packages"][3], json!({ "package_value": "100", "package_currency": "CAD", "payment_price": "0.00125720", "payment_currency": "BTC" }));
        assert!(v.get("range").is_none());
    }
}
