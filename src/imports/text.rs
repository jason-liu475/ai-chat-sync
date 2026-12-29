use super::{Input, MAX_RECORD, emit, role, timestamp, visible};
use crate::{Session, Sink};
use anyhow::{Result, ensure};
use chrono::NaiveDateTime;
use quick_xml::{Reader, escape::resolve_predefined_entity, events::Event};
use regex::Regex;
use std::io::{BufRead, Read};
use std::sync::LazyLock;

static HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
    r"(?i)^(?:#{1,6}\s+)?(?:\*\*)?(user|human|用户|我|提问|assistant|model|ai|助手|cursor|claude|",
    r"chatgpt|豆包|deepseek|gemini|回答|system|developer|tool|thinking|reasoning|系统|工具|思考)(?:\*\*)?",
    r"(?:(?:[:：])(?:\*\*)?\s*(.*)|\s*)$")).unwrap()
});

pub(super) fn transcript(
    reader: &mut dyn BufRead,
    mut input: Input<'_>,
    title: &str,
    sink: &mut dyn Sink,
) -> Result<()> {
    let mut who = None;
    let mut marked = false;
    let mut fence = "";
    let mut doc = Session {
        title: title.to_owned(),
        ..Default::default()
    };
    let mut body = String::new();
    let mut flush = |who: Option<&str>, body: &mut String| {
        let value = body.trim();
        if let Some(m) = who.and_then(|r| {
            visible(
                r,
                value.strip_suffix("\n---").unwrap_or(value),
                String::new(),
            )
        }) {
            doc.messages.push(m);
        }
        body.clear();
    };
    let mut line = String::new();
    let mut limited = reader.take(MAX_RECORD as u64 + 1);
    while limited.read_line(&mut line)? != 0 {
        ensure!(
            limited.limit() > 0 && !line.contains('\0'),
            "invalid transcript"
        );
        let trimmed = line.trim();
        for prefix in ["~~~", "\u{60}\u{60}\u{60}"] {
            if trimmed.starts_with(prefix) {
                if fence == prefix {
                    fence = "";
                } else if fence.is_empty() {
                    fence = prefix;
                }
            }
        }
        if fence.is_empty()
            && let Some(groups) = HEADER.captures(trimmed)
        {
            flush(who, &mut body);
            marked = true;
            who = role(&groups[1]);
            if input.source == "manual" && groups[1].eq_ignore_ascii_case("cursor") {
                input.source = "cursor";
            }
            if let Some(s) = groups.get(2) {
                body.push_str(s.as_str());
                body.push('\n');
            }
        } else if !marked || who.is_some() {
            body.push_str(line.trim_end_matches(['\r', '\n']));
            body.push('\n');
        }
        line.clear();
    }
    flush(if marked { who } else { Some("user") }, &mut body);
    emit(sink, input, doc)
}

static PROMPT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)^(?:Prompted\b|You asked\b|您(?:的提示|提问了|询问了|提示了)|提问|提示词)\s*[:：]?\s*").unwrap()
});
static DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d{4}.+\d{1,2}:\d\d:\d\d").unwrap());

fn gemini(
    prompt: &str,
    reply: &str,
    when: String,
    input: Input<'_>,
    sink: &mut dyn Sink,
) -> Result<()> {
    let Some(prefix) = PROMPT.find(prompt) else {
        return Ok(());
    };
    let Some(msg) = visible("user", &prompt[prefix.end()..], when.clone()) else {
        return Ok(());
    };
    let mut messages = vec![msg];
    if let Some(msg) = visible("assistant", reply, when) {
        messages.push(msg);
    }
    emit(
        sink,
        Input {
            source: "gemini",
            ..input
        },
        Session {
            messages,
            ..Default::default()
        },
    )
}

pub(super) fn gemini_json(
    prompt: &str,
    description: &str,
    when: String,
    input: Input<'_>,
    sink: &mut dyn Sink,
) -> Result<()> {
    if !PROMPT.is_match(prompt) {
        return Ok(());
    }
    let mut html = description.as_bytes();
    let mut reply = String::new();
    html_text(&mut html, false, |s| {
        reply.push_str(s);
        Ok(())
    })?;
    gemini(prompt, &reply, when, input, sink)
}

pub(super) fn takeout(
    reader: &mut dyn BufRead,
    input: Input<'_>,
    sink: &mut dyn Sink,
) -> Result<()> {
    html_text(reader, true, |s| {
        let s = s.trim();
        if !PROMPT.is_match(s) {
            return Ok(());
        }
        let mut start = 0;
        for (i, line) in s.split_inclusive('\n').enumerate() {
            if i > 0 && line.len() <= 100 && DATE.is_match(line) {
                let stamp = line.split_whitespace().collect::<Vec<_>>().join(" ");
                let mut when = timestamp(&stamp);
                if when.is_empty()
                    && let Ok(d) =
                        NaiveDateTime::parse_from_str(&stamp, "%b %e, %Y, %I:%M:%S %p UTC")
                {
                    when = d.and_utc().to_rfc3339();
                }
                return gemini(&s[..start], &s[start + line.len()..], when, input, sink);
            }
            start += line.len();
        }
        gemini(s, "", String::new(), input, sink)
    })
}

// Read only visible text in a Takeout activity cell; the entire HTML file
// need not fit in memory. No external links, scripts or image data are loaded.
fn html_text(
    stream: &mut dyn BufRead,
    cells: bool,
    mut save: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    let mut parser = Reader::from_reader(stream.take(MAX_RECORD as u64 + 1));
    parser.config_mut().allow_dangling_amp = true;
    parser.config_mut().allow_unmatched_ends = true;
    parser.config_mut().check_end_names = false;
    let mut row = String::new();
    let mut buf = Vec::new();
    let mut depth = 0;
    let mut skip: Option<&[u8]> = None;
    loop {
        buf.clear();
        parser.get_mut().set_limit(MAX_RECORD as u64 + 1);
        let event = parser.read_event_into(&mut buf)?;
        ensure!(parser.get_ref().limit() > 0, "HTML token too large");
        if matches!(event, Event::Eof) {
            break;
        }
        let active = !cells || depth > 0;
        if let Some(tag) = skip {
            if let Event::End(end) = event
                && end.name().as_ref().eq_ignore_ascii_case(tag)
            {
                skip = None;
            }
            continue;
        }
        match event {
            Event::Start(ref start) | Event::Empty(ref start) => {
                let name = start.name();
                let tag = name.as_ref();
                if matches!(&event, Event::Start(_)) {
                    if tag.eq_ignore_ascii_case(b"script") {
                        skip = Some(b"script" as &[u8]);
                    }
                    if tag.eq_ignore_ascii_case(b"style") {
                        skip = Some(b"style" as &[u8]);
                    }
                    if cells
                        && tag.eq_ignore_ascii_case(b"div")
                        && (depth > 0
                            || start.html_attributes().flatten().any(|attr| {
                                attr.key.as_ref().eq_ignore_ascii_case(b"class")
                                    && attr
                                        .value
                                        .split(u8::is_ascii_whitespace)
                                        .any(|c| c == b"content-cell")
                            }))
                    {
                        depth += 1;
                    }
                }
                if active
                    && [b"br" as &[u8], b"p", b"li", b"div", b"tr"]
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(tag))
                {
                    row.push('\n');
                }
            }
            Event::End(end) if end.name().as_ref().eq_ignore_ascii_case(b"div") && depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    save(row.trim())?;
                    row.clear();
                }
            }
            Event::Text(data) if active => row.push_str(&data.decode()?),
            Event::GeneralRef(reference) if active => {
                if let Some(c) = reference.resolve_char_ref()? {
                    row.push(c);
                } else if let Some(s) = resolve_predefined_entity(&reference.decode()?) {
                    row.push_str(s);
                }
            }
            _ => (),
        }
        ensure!(row.len() <= MAX_RECORD, "HTML conversation too large");
    }
    if !cells {
        save(row.trim())?;
    }
    Ok(())
}
