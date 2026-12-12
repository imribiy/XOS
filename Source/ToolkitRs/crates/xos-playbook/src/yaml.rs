use crate::model::{build_action, Action, ParseError};
use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser, Tag};
use yaml_rust2::scanner::Marker;

#[derive(Debug, Clone, Default)]
pub struct ParsedYaml {
    pub actions: Vec<Action>,
    pub warnings: Vec<String>,
}

#[derive(Default)]
struct Collector {
    events: Vec<(Event, Marker)>,
}

impl MarkedEventReceiver for Collector {
    fn on_event(&mut self, ev: Event, mark: Marker) {
        self.events.push((ev, mark));
    }
}

pub fn normalize_text(bytes: &[u8]) -> Result<String, std::str::Utf8Error> {
    let text = std::str::from_utf8(bytes)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    Ok(text.replace("\r\n", "\n"))
}

pub fn parse_bytes(file: &str, bytes: &[u8]) -> Result<ParsedYaml, ParseError> {
    let text = normalize_text(bytes).map_err(|e| ParseError {
        file: file.to_string(),
        line: 1,
        message: format!("not valid UTF-8: {}", e),
    })?;
    parse_str(file, &text)
}

pub fn parse_str(file: &str, text: &str) -> Result<ParsedYaml, ParseError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let normalized;
    let text = if text.contains('\r') {
        normalized = text.replace("\r\n", "\n");
        normalized.as_str()
    } else {
        text
    };
    let mut collector = Collector::default();
    let mut parser = Parser::new_from_str(text);
    parser.load(&mut collector, true).map_err(|e| ParseError {
        file: file.to_string(),
        line: e.marker().line(),
        message: format!("YAML syntax error: {}", e.info()),
    })?;
    Walker {
        file,
        events: &collector.events,
        lines: text.lines().collect(),
        pos: 0,
    }
    .document()
}

fn tag_name(tag: &Tag) -> String {
    let full = format!("{}{}", tag.handle, tag.suffix);
    let name = full.strip_prefix('!').unwrap_or(&full);
    name.strip_suffix(':').unwrap_or(name).to_string()
}

struct Walker<'a> {
    file: &'a str,
    events: &'a [(Event, Marker)],
    lines: Vec<&'a str>,
    pos: usize,
}

impl<'a> Walker<'a> {
    fn item_line(&self, mark_line: usize) -> usize {
        let mut line = mark_line.min(self.lines.len()).max(1);
        while line > 1 && !self.lines[line - 1].trim_start().starts_with('-') {
            line -= 1;
        }
        line
    }

    fn err(&self, line: usize, message: String) -> ParseError {
        ParseError {
            file: self.file.to_string(),
            line,
            message,
        }
    }

    fn peek(&self) -> Option<&'a (Event, Marker)> {
        self.events.get(self.pos)
    }

    fn next(&mut self) -> Option<&'a (Event, Marker)> {
        let e = self.events.get(self.pos);
        self.pos += 1;
        e
    }

    fn skip_node(&mut self) {
        let mut depth = 0usize;
        while let Some((ev, _)) = self.next() {
            match ev {
                Event::MappingStart(..) | Event::SequenceStart(..) => depth += 1,
                Event::MappingEnd | Event::SequenceEnd => {
                    depth = depth.saturating_sub(1);
                }
                _ => {}
            }
            if depth == 0 && !matches!(ev, Event::Nothing) {
                return;
            }
        }
    }

    fn document(&mut self) -> Result<ParsedYaml, ParseError> {
        let mut out = ParsedYaml::default();
        loop {
            match self.peek() {
                Some((Event::StreamStart, _)) | Some((Event::DocumentStart, _)) => {
                    self.pos += 1;
                }
                _ => break,
            }
        }
        match self.next() {
            Some((Event::MappingStart(..), _)) => {}
            Some((_, m)) => {
                return Err(self.err(m.line(), "top level must be a mapping with key 'actions'".into()))
            }
            None => return Ok(out),
        }
        let mut seen_actions = false;
        loop {
            match self.next() {
                Some((Event::MappingEnd, _)) | None => break,
                Some((Event::Scalar(key, ..), m)) => {
                    if key == "actions" {
                        seen_actions = true;
                        self.actions(&mut out)?;
                    } else {
                        out.warnings.push(format!(
                            "{}:{}: unknown top-level key '{}' ignored",
                            self.file,
                            m.line(),
                            key
                        ));
                        self.skip_node();
                    }
                }
                Some((_, m)) => {
                    return Err(self.err(m.line(), "top level keys must be plain scalars".into()))
                }
            }
        }
        if !seen_actions {
            return Err(self.err(1, "missing top-level key 'actions'".into()));
        }
        Ok(out)
    }

    fn actions(&mut self, out: &mut ParsedYaml) -> Result<(), ParseError> {
        match self.next() {
            Some((Event::SequenceStart(..), _)) => {}
            Some((Event::Scalar(v, ..), m)) if v.is_empty() => {
                let _ = m;
                return Ok(());
            }
            Some((_, m)) => return Err(self.err(m.line(), "'actions' must be a sequence".into())),
            None => return Ok(()),
        }
        loop {
            let Some((ev, mark)) = self.next() else {
                return Ok(());
            };
            match ev {
                Event::SequenceEnd => return Ok(()),
                Event::MappingStart(_, tag) => {
                    let line = self.item_line(mark.line());
                    let Some(tag) = tag else {
                        return Err(self.err(line, "action item has no !tag".into()));
                    };
                    let fields = self.fields()?;
                    let parsed = build_action(self.file, line, &tag_name(tag), fields)?;
                    out.warnings.extend(parsed.warnings);
                    out.actions.push(parsed.action);
                }
                Event::Scalar(_, _, _, Some(tag)) => {
                    let parsed = build_action(self.file, self.item_line(mark.line()), &tag_name(tag), Vec::new())?;
                    out.warnings.extend(parsed.warnings);
                    out.actions.push(parsed.action);
                }
                _ => {
                    return Err(self.err(mark.line(), "action item must be a tagged mapping".into()));
                }
            }
        }
    }

    fn fields(&mut self) -> Result<Vec<(String, String)>, ParseError> {
        let mut fields = Vec::new();
        loop {
            let Some((ev, mark)) = self.next() else {
                return Ok(fields);
            };
            let key = match ev {
                Event::MappingEnd => return Ok(fields),
                Event::Scalar(k, ..) => k.clone(),
                _ => return Err(self.err(mark.line(), "action keys must be scalars".into())),
            };
            let Some((vev, vmark)) = self.next() else {
                return Ok(fields);
            };
            let value = match vev {
                Event::Scalar(v, ..) => v.clone(),
                Event::SequenceStart(..) => {
                    if !matches!(key.as_str(), "option" | "options" | "builds") {
                        return Err(self.err(
                            vmark.line(),
                            format!("key '{}' holds a list; only option, options and builds take a list", key),
                        ));
                    }
                    let mut items = Vec::new();
                    loop {
                        match self.next() {
                            Some((Event::SequenceEnd, _)) | None => break,
                            Some((Event::Scalar(v, ..), _)) => items.push(v.clone()),
                            Some((_, m)) => {
                                return Err(self.err(
                                    m.line(),
                                    format!("key '{}' holds a nested structure", key),
                                ))
                            }
                        }
                    }
                    items.join(",")
                }
                _ => {
                    return Err(self.err(
                        vmark.line(),
                        format!("key '{}' must hold a scalar or a list of scalars", key),
                    ))
                }
            };
            fields.push((key, value));
        }
    }
}
