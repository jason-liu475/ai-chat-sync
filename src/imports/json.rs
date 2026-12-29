use super::{Input, MAX_RECORD, emit, role, text, timestamp, visible};
use crate::{Message, Session, Sink};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::collections::HashMap;
use std::io::BufRead;

fn string(v: &Value) -> &str {
    v.as_str().unwrap_or("").trim()
}

fn scalar(v: &Value) -> String {
    if v.is_number() {
        v.to_string()
    } else {
        string(v).to_owned()
    }
}

fn first(row: &Value, names: &[&str]) -> String {
    names
        .iter()
        .map(|k| scalar(&row[*k]))
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

fn flag(row: &Value, name: &str) -> bool {
    let v = &row[name];
    !v.is_null() && v != false && v != 0 && v != ""
}

fn append(out: &mut String, s: &str) {
    if !s.is_empty() {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(s);
    }
}

fn allowed_part(part: &Value) -> bool {
    !flag(part, "thought")
        && !flag(part, "synthetic")
        && !flag(part, "hidden")
        && ["type", "content_type"].iter().all(|key| {
            part[*key].is_null()
                || matches!(
                    string(&part[*key]),
                    "text" | "input_text" | "output_text" | "multimodal_text"
                )
        })
}

fn message(m: &Value) -> Option<Message> {
    if !m.is_object()
        || (!m["recipient"].is_null() && m["recipient"] != "all")
        || (!m["channel"].is_null() && m["channel"] != "final")
        || ["hidden", "is_meta", "synthetic", "thought"]
            .iter()
            .any(|key| flag(m, key))
        || matches!(
            string(&m["type"]),
            "thinking"
                | "reasoning"
                | "tool_result"
                | "tool_use"
                | "tool_call"
                | "analysis"
                | "system"
                | "developer"
        )
    {
        return None;
    }
    let meta = &m["metadata"];
    if flag(meta, "is_visually_hidden_from_conversation")
        || (!meta["channel"].is_null() && meta["channel"] != "final")
    {
        return None;
    }
    let label = [&m["author"]["role"], &m["author"], &m["role"], &m["sender"]]
        .into_iter()
        .map(string)
        .find(|v| !v.is_empty());
    let mut who = label.and_then(role);
    if label.is_some() && who.is_none() {
        return None;
    }
    let when = || {
        timestamp(&first(
            m,
            &[
                "create_time",
                "inserted_at",
                "created_at",
                "time",
                "timestamp",
            ],
        ))
    };
    if let Some(parts) = m["fragments"].as_array() {
        let mut out = String::new();
        for part in parts {
            let kind = match string(&part["type"]).to_ascii_uppercase().as_str() {
                "REQUEST" => "user",
                "RESPONSE" => "assistant",
                _ => continue,
            };
            if *who.get_or_insert(kind) == kind && !flag(part, "hidden") && !flag(part, "thought") {
                append(&mut out, string(&part["content"]));
            }
        }
        return visible(who?, &out, when());
    }
    let who = who?;
    let mut body = &m["content"];
    if body.is_null() || (body.as_array().is_some_and(Vec::is_empty) && !m["sender"].is_null()) {
        body = &m["text"];
    }
    if body.is_object() {
        if !allowed_part(body) {
            return None;
        }
        body = body.get("parts").unwrap_or(&body["text"]);
    }
    if let Some(parts) = body.as_array() {
        let mut out = String::new();
        for part in parts {
            if part.is_string() {
                append(&mut out, string(part));
            } else if allowed_part(part) {
                append(&mut out, string(&part["text"]));
            }
        }
        visible(who, &out, when())
    } else {
        visible(who, string(body), when())
    }
}

fn branch<'a>(
    mut id: String,
    parent: &str,
    limit: usize,
    find: impl Fn(&str) -> Option<&'a Value>,
) -> Result<Vec<Message>> {
    let mut messages = Vec::new();
    let mut seen = std::collections::HashSet::new();
    while let Some(node) = find(&id) {
        ensure!(
            seen.len() < limit && seen.insert(id) && node.is_object(),
            "cyclic or invalid conversation"
        );
        if let Some(m) = message(node.get("message").unwrap_or(node)) {
            messages.push(m);
        }
        if node[parent].is_null() {
            break;
        }
        id = scalar(&node[parent]);
    }
    ensure!(!seen.is_empty(), "missing selected branch");
    messages.reverse();
    Ok(messages)
}

fn conversation(row: &Value, mut input: Input<'_>, sink: &mut dyn Sink) -> Result<()> {
    let messages = if let Some(nodes) = row["mapping"].as_object().filter(|m| !m.is_empty()) {
        if input.source == "manual" {
            input.source = if row.get("inserted_at").is_some() {
                "deepseek"
            } else {
                "chatgpt"
            };
        }
        let id = if row["current_node"].is_null() {
            nodes.keys().next_back().unwrap().clone()
        } else {
            scalar(&row["current_node"])
        };
        branch(id, "parent", nodes.len(), |k| nodes.get(k))?
    } else if let Some(rows) = row["chat_messages"]
        .as_array()
        .or_else(|| row["messages"].as_array())
    {
        if !rows.is_empty() && row.get("current_message_id").is_some() {
            if input.source == "manual" {
                input.source = "deepseek";
            }
            let nodes: HashMap<_, _> = rows.iter().map(|m| (scalar(&m["id"]), m)).collect();
            ensure!(
                nodes.len() == rows.len() && !nodes.contains_key(""),
                "invalid message ids"
            );
            let id = if row["current_message_id"].is_null() {
                scalar(&rows.last().unwrap()["id"])
            } else {
                scalar(&row["current_message_id"])
            };
            branch(id, "parent_id", nodes.len(), |k| nodes.get(k).copied())?
        } else {
            if input.source == "manual" && row.get("chat_messages").is_some() {
                input.source = "claude";
            }
            rows.iter().filter_map(message).collect()
        }
    } else {
        return Ok(());
    };
    emit(
        sink,
        input,
        Session {
            messages,
            session_id: first(row, &["conversation_id", "uuid", "id"]),
            title: first(row, &["title", "name"]),
            updated: timestamp(&first(row, &["update_time", "updated_at", "updated"])),
            ..Default::default()
        },
    )
}

// Frame one JSON object at a time from the existing buffer. serde_json checks
// its syntax. A large top-level array never becomes a single in-memory Value.
fn records(input: &mut dyn BufRead, mut accept: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut object = Vec::new();
    let (mut depth, mut quoted, mut escaped) = (0u32, false, false);
    let (mut array, mut started, mut need_object, mut done) = (false, false, false, false);
    loop {
        let block = input.fill_buf()?;
        if block.is_empty() {
            break;
        }
        let mut start = 0;
        for (idx, &b) in block.iter().enumerate() {
            if depth == 0 {
                if b.is_ascii_whitespace() {
                    continue;
                }
                ensure!(!done, "trailing content");
                if !started && !array && b == b'[' {
                    array = true;
                    continue;
                }
                if array && !need_object && b == b']' {
                    done = true;
                    continue;
                }
                if array && started && !need_object && b == b',' {
                    need_object = true;
                    continue;
                }
                ensure!(
                    b == b'{' && (!started || need_object),
                    "expected JSON object"
                );
                start = idx;
                started = true;
                need_object = false;
                depth = 1;
            } else if quoted {
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    quoted = false;
                }
            } else {
                match b {
                    b'"' => quoted = true,
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            let piece = &block[start..=idx];
                            ensure!(piece.len() + object.len() <= MAX_RECORD, "oversized record");
                            if object.is_empty() {
                                accept(piece)?;
                            } else {
                                object.extend_from_slice(piece);
                                accept(&object)?;
                                object.clear();
                            }
                            done = !array;
                        }
                    }
                    _ => (),
                }
            }
        }
        if depth != 0 {
            ensure!(
                object.len() + block.len() - start <= MAX_RECORD,
                "oversized record"
            );
            object.extend_from_slice(&block[start..]);
        }
        let n = block.len();
        input.consume(n);
    }
    ensure!(done, "truncated export");
    Ok(())
}

pub(super) fn parse(stream: &mut dyn BufRead, input: Input<'_>, sink: &mut dyn Sink) -> Result<()> {
    let mut loose = Vec::new();
    let mut size = 0;
    records(stream, |bytes| {
        let entry: Value = serde_json::from_slice(bytes)?;
        let rows = entry["conversations"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(&entry));
        for row in rows {
            if row.get("mapping").is_some()
                || row.get("messages").is_some()
                || row.get("chat_messages").is_some()
            {
                conversation(row, input, sink)?;
            } else if row.get("title").is_some()
                && (input.source == "gemini"
                    || string(&row["header"])
                        .to_ascii_lowercase()
                        .contains("gemini"))
            {
                text::gemini_json(
                    string(&row["title"]),
                    string(&row["description"]),
                    timestamp(&scalar(&row["time"])),
                    input,
                    sink,
                )?;
            } else if let Some(m) = message(row) {
                size += m.text.len();
                ensure!(
                    size <= MAX_RECORD && loose.len() < 100_000,
                    "oversized transcript"
                );
                loose.push(m);
            }
        }
        Ok(())
    })?;
    emit(
        sink,
        input,
        Session {
            messages: loose,
            ..Default::default()
        },
    )
}
