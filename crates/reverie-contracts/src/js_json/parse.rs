//! ECMAScript `JSON.parse` (ECMA-404 grammar) without recursion. Containers deeper than the caller's
//! bound are still checked for syntax, but only their kind is kept, so a deep file can neither
//! overflow the stack nor build a value that would.
use super::{Object, Value};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParseError {
    /// Not JSON; `JSON.parse` would throw.
    Syntax,
    /// Valid JSON nested deeper than the bound.
    Depth,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UniqueParseError {
    Json(ParseError),
    DuplicateKey,
}

/// One open container. Levels past the bound keep no contents.
enum Level {
    Array(Vec<Value>),
    /// The object so far and the key awaiting its value.
    Object(Object, Vec<u16>),
    Deep {
        object: bool,
    },
}

struct Scanner<'a> {
    text: &'a str,
    position: usize,
}

struct Parser<'a> {
    scanner: Scanner<'a>,
    levels: Vec<Level>,
    max_depth: usize,
    too_deep: bool,
    duplicate: Option<bool>,
}

/// What attaching a value to its container left the parser expecting.
enum Attached {
    /// A separator was read; the next value of the same container follows.
    Next,
    /// The container ended.
    Closed,
}

/// Parses `text` as `JSON.parse` does, refusing nesting deeper than `max_depth` containers.
pub fn parse(text: &str, max_depth: usize) -> Result<Value, ParseError> {
    parse_with_policy(text, max_depth, None).0
}

/// Parse a JavaScript string without replacing its unpaired UTF-16 code units.
/// A literal surrogate is valid only inside a JSON string and outside an escape.
pub fn parse_utf16(text: &[u16], max_depth: usize) -> Result<Value, ParseError> {
    let mut wire = String::new();
    let mut quoted = false;
    let mut escaped = false;
    for decoded in char::decode_utf16(text.iter().copied()) {
        match decoded {
            Ok(character) => {
                wire.push(character);
                if escaped {
                    escaped = false;
                } else if character == '"' {
                    quoted = !quoted;
                } else if quoted && character == '\\' {
                    escaped = true;
                }
            }
            Err(error) if quoted && !escaped => {
                super::stringify::push_escape(&mut wire, error.unpaired_surrogate());
            }
            Err(_) => return Err(ParseError::Syntax),
        }
    }
    parse(&wire, max_depth)
}

/// Parses an authority document while refusing duplicate decoded keys.
pub fn parse_unique(text: &str, max_depth: usize) -> Result<Value, UniqueParseError> {
    let (result, duplicate) = parse_with_policy(text, max_depth, Some(false));
    let value = result.map_err(UniqueParseError::Json)?;
    if duplicate {
        super::discard(value);
        Err(UniqueParseError::DuplicateKey)
    } else {
        Ok(value)
    }
}

fn parse_with_policy(
    text: &str,
    max_depth: usize,
    duplicate: Option<bool>,
) -> (Result<Value, ParseError>, bool) {
    let mut parser = Parser {
        scanner: Scanner { text, position: 0 },
        levels: Vec::new(),
        max_depth,
        too_deep: false,
        duplicate,
    };
    let result = parser.read().and_then(|top| parser.finish(top));
    (result, parser.duplicate.unwrap_or_default())
}

/// Borrow one object's value slices. Syntax is checked without building
/// unrelated nested values or imposing a depth bound on their contents.
pub fn raw_members(text: &str) -> Result<Vec<(Vec<u16>, &str)>, ParseError> {
    let mut scanner = Scanner { text, position: 0 };
    scanner.whitespace();
    scanner.expect(b'{')?;
    scanner.whitespace();
    let mut members = Vec::new();
    if !scanner.eat(b'}') {
        loop {
            scanner.whitespace();
            let key = scanner.key()?;
            let value = raw_value(&mut scanner)?;
            members.push((key, value));
            if scanner.eat(b'}') {
                break;
            }
            scanner.expect(b',')?;
        }
    }
    scanner.whitespace();
    scanner.expect_end()?;
    Ok(members)
}

/// Borrow one array's value slices without decoding unrelated nested values.
pub fn raw_items(text: &str) -> Result<Vec<&str>, ParseError> {
    let mut scanner = Scanner { text, position: 0 };
    scanner.whitespace();
    scanner.expect(b'[')?;
    scanner.whitespace();
    let mut items = Vec::new();
    if !scanner.eat(b']') {
        loop {
            items.push(raw_value(&mut scanner)?);
            if scanner.eat(b']') {
                break;
            }
            scanner.expect(b',')?;
        }
    }
    scanner.whitespace();
    scanner.expect_end()?;
    Ok(items)
}

fn raw_value<'a>(scanner: &mut Scanner<'a>) -> Result<&'a str, ParseError> {
    scanner.whitespace();
    let start = scanner.position;
    let mut parser = Parser {
        scanner: Scanner {
            text: scanner.text,
            position: start,
        },
        levels: Vec::new(),
        max_depth: 0,
        too_deep: false,
        duplicate: None,
    };
    parser.read()?;
    scanner.position = parser.scanner.position;
    Ok(scanner.text[start..scanner.position].trim_end_matches([' ', '\t', '\r', '\n']))
}

impl Drop for Parser<'_> {
    fn drop(&mut self) {
        for level in std::mem::take(&mut self.levels) {
            match level {
                Level::Array(values) => super::discard(Value::Array(values)),
                Level::Object(value, _) => super::discard(Value::Object(value)),
                Level::Deep { .. } => {}
            }
        }
    }
}

impl Parser<'_> {
    fn read(&mut self) -> Result<Value, ParseError> {
        loop {
            let Some(value) = self.value()? else {
                continue;
            };
            if let Some(top) = self.close(value)? {
                return Ok(top);
            }
        }
    }

    /// The next value, or `None` after opening a non-empty container.
    fn value(&mut self) -> Result<Option<Value>, ParseError> {
        self.scanner.whitespace();
        match self.scanner.peek().ok_or(ParseError::Syntax)? {
            b'[' => self.open(false),
            b'{' => self.open(true),
            _ => self.scanner.scalar().map(Some),
        }
    }

    fn open(&mut self, object: bool) -> Result<Option<Value>, ParseError> {
        let deep = self.levels.len() >= self.max_depth;
        self.too_deep |= deep;
        self.scanner.position += 1;
        self.scanner.whitespace();
        if self.scanner.eat(if object { b'}' } else { b']' }) {
            return Ok(Some(if object {
                Value::Object(Object::default())
            } else {
                Value::Array(Vec::new())
            }));
        }
        let level = match (deep, object) {
            (true, _) => {
                if object {
                    self.scanner.key()?;
                }
                Level::Deep { object }
            }
            (false, true) => Level::Object(Object::default(), self.scanner.key()?),
            (false, false) => Level::Array(Vec::new()),
        };
        self.levels.push(level);
        Ok(None)
    }

    /// Attaches `value` and closes every container that ends here: `Some` is the finished
    /// top-level value, `None` means another value follows.
    fn close(&mut self, mut value: Value) -> Result<Option<Value>, ParseError> {
        loop {
            self.scanner.whitespace();
            let Some(level) = self.levels.last_mut() else {
                return Ok(Some(value));
            };
            match attach(&mut self.scanner, level, value, self.duplicate.as_mut())? {
                Attached::Next => return Ok(None),
                Attached::Closed => value = self.pop(),
            }
        }
    }

    fn pop(&mut self) -> Value {
        match self.levels.pop() {
            Some(Level::Array(items)) => Value::Array(items),
            Some(Level::Object(object, _)) => Value::Object(object),
            Some(Level::Deep { .. }) | None => Value::Null,
        }
    }

    fn finish(&self, top: Value) -> Result<Value, ParseError> {
        let error = self
            .scanner
            .expect_end()
            .err()
            .or_else(|| self.too_deep.then_some(ParseError::Depth));
        match error {
            Some(error) => {
                super::discard(top);
                Err(error)
            }
            None => Ok(top),
        }
    }
}

fn attach(
    scanner: &mut Scanner<'_>,
    level: &mut Level,
    value: Value,
    duplicate: Option<&mut bool>,
) -> Result<Attached, ParseError> {
    let (object, close) = match level {
        Level::Array(items) => {
            items.push(value);
            (false, b']')
        }
        Level::Object(object, key) => {
            if let Some(duplicate) = duplicate {
                *duplicate |= object.get_units(key).is_some();
            }
            object.insert(std::mem::take(key), value);
            (true, b'}')
        }
        Level::Deep { object } => {
            super::discard(value);
            (*object, if *object { b'}' } else { b']' })
        }
    };
    if !scanner.eat(b',') {
        scanner.expect(close)?;
        return Ok(Attached::Closed);
    }
    if object {
        scanner.whitespace();
        let key = scanner.key()?;
        if let Level::Object(_, pending) = level {
            *pending = key;
        }
    }
    Ok(Attached::Next)
}

impl Scanner<'_> {
    fn expect_end(&self) -> Result<(), ParseError> {
        (self.position == self.text.len())
            .then_some(())
            .ok_or(ParseError::Syntax)
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.position).copied()
    }

    fn eat(&mut self, byte: u8) -> bool {
        let matched = self.peek() == Some(byte);
        if matched {
            self.position += 1;
        }
        matched
    }

    fn expect(&mut self, byte: u8) -> Result<(), ParseError> {
        if self.eat(byte) {
            Ok(())
        } else {
            Err(ParseError::Syntax)
        }
    }

    /// JSON whitespace is exactly space, tab, line feed and carriage return.
    fn whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.position += 1;
        }
    }

    /// A member name and its colon.
    fn key(&mut self) -> Result<Vec<u16>, ParseError> {
        if self.peek() != Some(b'"') {
            return Err(ParseError::Syntax);
        }
        let key = self.string()?;
        self.whitespace();
        self.expect(b':')?;
        Ok(key)
    }

    fn scalar(&mut self) -> Result<Value, ParseError> {
        match self.peek() {
            Some(b'"') => self.string().map(Value::String),
            Some(b't') => self.literal("true", Value::Bool(true)),
            Some(b'f') => self.literal("false", Value::Bool(false)),
            Some(b'n') => self.literal("null", Value::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(ParseError::Syntax),
        }
    }

    fn literal(&mut self, word: &str, value: Value) -> Result<Value, ParseError> {
        if self.text[self.position..].starts_with(word) {
            self.position += word.len();
            Ok(value)
        } else {
            Err(ParseError::Syntax)
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.position;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.position += 1;
        }
        self.position - start
    }

    /// The nearest double to the literal; overflow is infinity and underflow a signed zero, as
    /// `JSON.parse` gives them.
    fn number(&mut self) -> Result<Value, ParseError> {
        let start = self.position;
        self.eat(b'-');
        match self.peek() {
            Some(b'0') => self.position += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return Err(ParseError::Syntax),
        }
        if self.eat(b'.') && self.digits() == 0 {
            return Err(ParseError::Syntax);
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.position += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.position += 1;
            }
            if self.digits() == 0 {
                return Err(ParseError::Syntax);
            }
        }
        // The grammar above is a subset of what `f64::from_str` accepts, which rounds correctly.
        self.text[start..self.position]
            .parse::<f64>()
            .map(Value::Number)
            .map_err(|_| ParseError::Syntax)
    }

    /// The code unit an escape after `\\` names; `\u` may name a lone surrogate.
    fn escape(&mut self) -> Result<u16, ParseError> {
        let escape = self.peek().ok_or(ParseError::Syntax)?;
        self.position += 1;
        Ok(match escape {
            b'"' => 0x22,
            b'\\' => 0x5c,
            b'/' => 0x2f,
            b'b' => 0x08,
            b'f' => 0x0c,
            b'n' => 0x0a,
            b'r' => 0x0d,
            b't' => 0x09,
            b'u' => {
                let hex = self
                    .text
                    .get(self.position..self.position + 4)
                    .filter(|hex| hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
                    .ok_or(ParseError::Syntax)?;
                self.position += 4;
                u16::from_str_radix(hex, 16).map_err(|_| ParseError::Syntax)?
            }
            _ => return Err(ParseError::Syntax),
        })
    }

    /// A string's code units; `\u` escapes may name lone surrogates.
    fn string(&mut self) -> Result<Vec<u16>, ParseError> {
        self.position += 1;
        let mut units = Vec::new();
        loop {
            let byte = self.peek().ok_or(ParseError::Syntax)?;
            match byte {
                b'"' => {
                    self.position += 1;
                    return Ok(units);
                }
                b'\\' => {
                    self.position += 1;
                    units.push(self.escape()?);
                }
                0x00..=0x1f => return Err(ParseError::Syntax),
                _ => {
                    let character = self.text[self.position..]
                        .chars()
                        .next()
                        .ok_or(ParseError::Syntax)?;
                    self.position += character.len_utf8();
                    let mut buffer = [0; 2];
                    units.extend_from_slice(character.encode_utf16(&mut buffer));
                }
            }
        }
    }
}
