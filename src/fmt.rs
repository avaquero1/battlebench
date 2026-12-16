//! Fixed decimal text for the record: integers in, the same bytes on every machine out. No floating point.

/// Thousandths as a decimal: 15890 -> "15.890", -50 -> "-0.050".
pub fn milli(v: i64) -> String {
    let sign = if v < 0 { "-" } else { "" };
    let a = v.unsigned_abs();
    format!("{sign}{}.{:03}", a / 1000, a % 1000)
}

/// Tenths as a decimal: 2439 -> "243.9".
pub fn deci(v: i64) -> String {
    let sign = if v < 0 { "-" } else { "" };
    let a = v.unsigned_abs();
    format!("{sign}{}.{}", a / 10, a % 10)
}

/// A JSON string literal.
pub fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A CSV field: quoted when it holds a comma, a quote or a line break.
pub fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Ticks as m:ss.t (20 ticks per second): 1012 -> "0:50.6".
pub fn clock(tick: u32) -> String {
    let tenths = tick as u64 * 10 / 20;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

#[cfg(test)]
mod tests {
    #[test]
    fn decimals() {
        assert_eq!(super::milli(15890), "15.890");
        assert_eq!(super::milli(-50), "-0.050");
        assert_eq!(super::deci(2439), "243.9");
        assert_eq!(super::clock(1012), "0:50.6");
    }
}
