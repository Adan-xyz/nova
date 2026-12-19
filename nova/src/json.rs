use crate::interpreter::Value;
use std::{cell::RefCell, rc::Rc};

// guards against deeply nested input and self-containing arrays
const MAX_DEPTH: usize = 200;

pub fn stringify(value: &Value) -> Result<String, String> {
    let mut out = String::new();
    write(value, &mut out, 0)?;
    Ok(out)
}

fn skipped(v: &Value) -> bool {
    matches!(
        v,
        Value::Function(_) | Value::Builtin(_) | Value::Method(..) | Value::Module(_) | Value::Class(_) | Value::Bound(_)
    )
}

fn write(value: &Value, out: &mut String, depth: usize) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("JSON.stringify: too deep, or a value contains itself".into());
    }
    match value {
        Value::Number(n) if n.is_finite() => *out += &n.to_string(),
        Value::Str(s) => quote(s, out),
        Value::Bool(b) => *out += &b.to_string(),
        Value::Array(items) => {
            out.push('[');
            for (i, v) in items.borrow().iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(v, out, depth + 1)?;
            }
            out.push(']');
        }
        Value::Instance(instance) => write(&Value::Object(instance.props()), out, depth + 1)?,
        Value::Object(props) => {
            out.push('{');
            let props = props.borrow();
            for (i, (k, v)) in props.iter().filter(|(_, v)| !skipped(v)).enumerate() {
                if i > 0 {
                    out.push(',');
                }
                quote(k, out);
                out.push(':');
                write(v, out, depth + 1)?;
            }
            out.push('}');
        }
        // null, NaN, Infinity and functions
        _ => *out += "null",
    }
    Ok(())
}

fn quote(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => *out += "\\\"",
            '\\' => *out += "\\\\",
            '\n' => *out += "\\n",
            '\r' => *out += "\\r",
            '\t' => *out += "\\t",
            c if c < ' ' => *out += &format!("\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn parse(text: &str) -> Result<Value, String> {
    let mut p = Parser { chars: text.chars().collect(), pos: 0 };
    let value = p.value(0)?;
    p.space();
    if p.pos < p.chars.len() {
        return Err(p.error("unexpected text after the value"));
    }
    Ok(value)
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn error(&self, what: &str) -> String {
        format!("JSON.parse: {what} at position {}", self.pos)
    }

    fn space(&mut self) {
        while matches!(self.chars.get(self.pos), Some(' ' | '\t' | '\n' | '\r')) {
            self.pos += 1;
        }
    }

    fn eat(&mut self, c: char) -> bool {
        self.space();
        let found = self.chars.get(self.pos) == Some(&c);
        if found {
            self.pos += 1;
        }
        found
    }

    fn next(&mut self) -> Result<char, String> {
        let c = *self.chars.get(self.pos).ok_or_else(|| self.error("unexpected end"))?;
        self.pos += 1;
        Ok(c)
    }

    fn value(&mut self, depth: usize) -> Result<Value, String> {
        if depth > MAX_DEPTH {
            return Err(self.error("nested too deeply"));
        }
        self.space();
        if self.eat('[') {
            let mut items = Vec::new();
            if !self.eat(']') {
                loop {
                    items.push(self.value(depth + 1)?);
                    if self.eat(']') {
                        break;
                    }
                    if !self.eat(',') {
                        return Err(self.error("expected ',' or ']'"));
                    }
                }
            }
            return Ok(Value::Array(Rc::new(RefCell::new(items))));
        }
        if self.eat('{') {
            let mut props: Vec<(String, Value)> = Vec::new();
            if !self.eat('}') {
                loop {
                    if !self.eat('"') {
                        return Err(self.error("expected a property name"));
                    }
                    let key = self.string()?;
                    if !self.eat(':') {
                        return Err(self.error("expected ':'"));
                    }
                    let value = self.value(depth + 1)?;
                    match props.iter_mut().find(|(k, _)| *k == key) {
                        Some(slot) => slot.1 = value,
                        None => props.push((key, value)),
                    }
                    if self.eat('}') {
                        break;
                    }
                    if !self.eat(',') {
                        return Err(self.error("expected ',' or '}'"));
                    }
                }
            }
            return Ok(Value::Object(Rc::new(RefCell::new(props))));
        }
        if self.eat('"') {
            return Ok(Value::Str(self.string()?));
        }
        let start = self.pos;
        while matches!(self.chars.get(self.pos), Some(c) if c.is_ascii_alphanumeric() || "+-.".contains(*c)) {
            self.pos += 1;
        }
        let word: String = self.chars[start..self.pos].iter().collect();
        match word.as_str() {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            "null" => Ok(Value::Null),
            w if w.starts_with(|c: char| c == '-' || c.is_ascii_digit()) => {
                if valid_number(w) {
                    w.parse().map(Value::Number).map_err(|_| self.error("bad number"))
                } else {
                    Err(self.error("bad number"))
                }
            }
            _ => Err(self.error("unexpected character")),
        }
    }

    // the opening quote is already consumed
    fn string(&mut self) -> Result<String, String> {
        let mut s = String::new();
        loop {
            match self.next()? {
                '"' => return Ok(s),
                '\\' => match self.next()? {
                    'n' => s.push('\n'),
                    't' => s.push('\t'),
                    'r' => s.push('\r'),
                    'b' => s.push('\u{8}'),
                    'f' => s.push('\u{c}'),
                    'u' => {
                        let mut code = self.hex()?;
                        // two escapes make one character outside the basic plane
                        if (0xD800..0xDC00).contains(&code) && self.chars[self.pos..].starts_with(&['\\', 'u']) {
                            self.pos += 2;
                            let low = self.hex()?;
                            code = 0x10000 + ((code - 0xD800) << 10) + (low.wrapping_sub(0xDC00) & 0x3FF);
                        }
                        s.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                    }
                    c @ ('"' | '\\' | '/') => s.push(c),
                    _ => return Err(self.error("bad escape")),
                },
                c => s.push(c),
            }
        }
    }

    fn hex(&mut self) -> Result<u32, String> {
        let mut code = 0;
        for _ in 0..4 {
            let digit = self.next()?.to_digit(16).ok_or_else(|| self.error("bad \\u escape"))?;
            code = code * 16 + digit;
        }
        Ok(code)
    }
}

// -?(0|[1-9][0-9]*)(.[0-9]+)?([eE][+-]?[0-9]+)?  as JSON defines it
fn valid_number(w: &str) -> bool {
    let b = w.as_bytes();
    let digits = |mut i: usize| {
        let start = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        (i > start).then_some(i)
    };
    let mut i = usize::from(b.first() == Some(&b'-'));
    match b.get(i) {
        Some(b'0') => i += 1,
        Some(b'1'..=b'9') => i = digits(i).unwrap_or(i),
        _ => return false,
    }
    if b.get(i) == Some(&b'.') {
        match digits(i + 1) {
            Some(end) => i = end,
            None => return false,
        }
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        match digits(i) {
            Some(end) => i = end,
            None => return false,
        }
    }
    i == b.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let text = r#"{"a":[1,2.5,true,null],"b":"x\n\"y\""}"#;
        assert_eq!(stringify(&parse(text).unwrap()).unwrap(), text);
        assert_eq!(parse(r#""\ud83d\ude00""#).unwrap().to_string(), "😀");
    }

    #[test]
    fn rejects_bad_input() {
        for text in ["", "[1,]", "{a:1}", "1 2", "\"abc", "nope"] {
            assert!(parse(text).is_err(), "{text}");
        }
        assert!(parse(&"[".repeat(100_000)).is_err());
        for text in ["01", "1.", "-.5", "1e", "+1", "--1"] {
            assert!(parse(text).is_err(), "{text}");
        }
        for text in ["0", "-0.5", "10", "1e5", "2.5E-3"] {
            assert!(parse(text).is_ok(), "{text}");
        }
    }
}
