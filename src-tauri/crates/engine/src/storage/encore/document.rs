//! A bounded JSONC syntax tree for editing individual fields without losing
//! comments, trailing commas, unknown settings, a BOM, or the source EOL.
use super::{Result, Value, config_error};
use anyhow::ensure;
use std::{collections::HashMap, ops::Range};

pub const MAX_BYTES: usize = 2 * 1024 * 1024;
const INVALID: &str = "Encore 配置格式无效，已保留原文件。";
const BAD_TYPE: &str = "Encore 配置字段类型不兼容，已保留原文件。";
struct Span {
    range: Range<usize>,
    fields: HashMap<String, Span>,
    trailing_comma: bool,
}
struct Parser<'a> {
    source: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.source.get(self.pos).copied()
    }
    fn take(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn skip(&mut self) -> Result<()> {
        loop {
            while matches!(self.peek(), Some(b'\t' | b' ' | b'\r' | b'\n')) {
                self.pos += 1
            }
            if !self.take(b'/') {
                return Ok(());
            }
            if self.take(b'/') {
                while !matches!(self.peek(), None | Some(b'\r' | b'\n')) {
                    self.pos += 1
                }
            } else if self.take(b'*') {
                let len = self.source[self.pos..]
                    .windows(2)
                    .position(|bytes| bytes == b"*/")
                    .ok_or_else(|| config_error(INVALID))?;
                self.pos += len + 2;
            } else {
                return Err(config_error(INVALID));
            }
        }
    }
    fn scalar(&mut self) -> Result<Value> {
        let mut stream =
            serde_json::Deserializer::from_slice(&self.source[self.pos..]).into_iter::<Value>();
        let item = stream
            .next()
            .and_then(Result::ok)
            .ok_or_else(|| config_error(INVALID))?;
        self.pos += stream.byte_offset();
        Ok(item)
    }
    fn value(&mut self, depth: u32) -> Result<(Value, Span)> {
        ensure!(depth <= 32, config_error("Encore 配置层级过深。"));
        self.skip()?;
        let start = self.pos;
        let mut fields = HashMap::new();
        let mut trailing_comma = false;
        let item = if self.take(b'{') {
            let mut dict = serde_json::Map::new();
            self.skip()?;
            while !self.take(b'}') {
                ensure!(self.peek() == Some(b'"'), config_error(INVALID));
                let Value::String(key) = self.scalar()? else {
                    return Err(config_error(INVALID));
                };
                ensure!(
                    !dict.contains_key(&key),
                    config_error("Encore 配置包含重复字段，已保留原文件。")
                );
                self.skip()?;
                ensure!(self.take(b':'), config_error(INVALID));
                let (item, span) = self.value(depth + 2)?;
                fields.insert(key.clone(), span);
                dict.insert(key, item);
                self.skip()?;
                trailing_comma = self.take(b',');
                if !trailing_comma {
                    ensure!(self.take(b'}'), config_error(INVALID));
                    break;
                }
                self.skip()?;
            }
            Value::Object(dict)
        } else if self.take(b'[') {
            let mut list = Vec::new();
            self.skip()?;
            while !self.take(b']') {
                list.push(self.value(depth + 1)?.0);
                self.skip()?;
                if !self.take(b',') {
                    ensure!(self.take(b']'), config_error(INVALID));
                    break;
                }
                self.skip()?;
            }
            Value::Array(list)
        } else {
            self.scalar()?
        };
        Ok((
            item,
            Span {
                range: start..self.pos,
                fields,
                trailing_comma,
            },
        ))
    }
}

pub struct Document<'a> {
    source: &'a str,
    pub data: Value,
    root: Span,
}

impl<'a> Document<'a> {
    pub fn parse(source: &'a str) -> Result<Self> {
        ensure!(
            source.len() <= MAX_BYTES,
            config_error("Encore 配置超过读取上限。")
        );
        let mut reader = Parser {
            source: source.as_bytes(),
            pos: if source.starts_with('\u{feff}') { 3 } else { 0 },
        };
        let (data, root) = reader.value(0)?;
        reader.skip()?;
        ensure!(
            data.is_object() && reader.peek().is_none(),
            config_error(INVALID)
        );
        ensure!(
            data["configVersion"].is_null() || data["configVersion"].as_f64() == Some(4.0),
            config_error("此 Encore 配置协议尚未适配，请保留原配置。")
        );
        Ok(Self { source, data, root })
    }
    pub fn update(&self, patch: &Value) -> Result<String> {
        let eol = if self.source.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let mut edits = Vec::new();
        self.root.diff(&self.data, patch, 0, eol, &mut edits)?;
        edits.sort_by_key(|(range, _)| range.start);
        let mut out = String::with_capacity(self.source.len() + 512);
        let mut pos = 0;
        for (span, value) in edits {
            out.push_str(&self.source[pos..span.start]);
            out.push_str(&value);
            pos = span.end;
        }
        out.push_str(&self.source[pos..]);
        Document::parse(&out)?;
        Ok(out)
    }
}

impl Span {
    fn diff(
        &self,
        original: &Value,
        patch: &Value,
        level: usize,
        eol: &str,
        edits: &mut Vec<(Range<usize>, String)>,
    ) -> Result<()> {
        let Some(changes) = patch.as_object() else {
            if original != patch {
                edits.push((self.range.clone(), serde_json::to_string(patch)?))
            }
            return Ok(());
        };
        ensure!(original.is_object(), config_error(BAD_TYPE));
        let mut added = serde_json::Map::new();
        for (key, value) in changes {
            if let Some(span) = self.fields.get(key) {
                span.diff(&original[key], value, level + 1, eol, edits)?;
            } else {
                added.insert(key.clone(), value.clone());
            }
        }
        if !added.is_empty() {
            if let Some(end) = self.fields.values().map(|s| s.range.end).max()
                && !self.trailing_comma
            {
                edits.push((end..end, ",".to_owned()));
            }
            let pos = self.range.end - 1;
            let indent = "  ".repeat(level);
            let formatted = serde_json::to_string_pretty(&added)?;
            let extra = formatted[1..formatted.len() - 1].replace('\n', &format!("{eol}{indent}"));
            edits.push((pos..pos, extra));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn comments_unknown_values_and_trailing_commas_survive() {
        let text = "\u{feff}{\r\n  // User settings\r\n  \"private\": [\"/*foo */\", 1,],\r\n  \"section\": { \"old\": true /*keep*/ },\r\n}";
        let doc = Document::parse(text).unwrap();
        let out = doc
            .update(&json!({"section":{"old":false,"added":3},"new":true}))
            .unwrap();
        assert!(out.starts_with("\u{feff}{\r\n  // User settings"));
        assert!(out.contains("[\"/*foo */\", 1,]"));
        assert!(out.contains("/*keep*/"));
        assert_eq!(Document::parse(&out).unwrap().data["section"]["added"], 3);
        assert!(!out.replace("\r\n", "").contains('\n'));
    }
    #[test]
    fn rejects_ambiguous_or_unsupported_settings() {
        for text in [
            r#"{"x":1,"\u0078":2}"#,
            r#"{"x":[{"y":1,"y":2}]}"#,
            r#"{"configVersion":3}"#,
            "[]",
            "{ /* */",
            "{}{}",
        ] {
            assert!(Document::parse(text).is_err(), "{text}");
        }
    }
}
