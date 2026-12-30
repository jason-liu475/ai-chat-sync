//! Keep one result page and one decrypted reading page. Only cursors survive
//! navigation, so reading a long conversation does not accumulate old pages.
use super::state::AppState;
use crate::i18n::tr;
use eframe::egui::{self, Align, TextEdit};
use serde_json::{Value, json};

const PAGE_SIZE: usize = 30;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Cursor {
    offset: u64,
    char_offset: u64,
}

impl Cursor {
    fn hit(item: &Value) -> Self {
        Self {
            offset: item["message_index"].as_u64().unwrap_or(0),
            char_offset: item["match_char_offset"].as_u64().unwrap_or(0),
        }
    }

    fn next(doc: &Value) -> Option<Self> {
        let next = &doc["next"];
        Some(Self {
            offset: next["offset"].as_u64()?,
            char_offset: next["char_offset"].as_u64()?,
        })
    }
}

#[derive(Default)]
pub(super) struct Search {
    input: String,
    query: String,
    pub(super) results: Vec<Value>,
    offset: usize,
    has_more: bool,
    selected: Option<usize>,
    page: Option<Value>,
    position: Cursor,
    previous: Vec<Cursor>,
    scroll_top: bool,
}

impl Search {
    pub(super) fn start(&mut self) -> Value {
        self.query.clone_from(&self.input);
        self.list(0)
    }

    fn list(&mut self, offset: usize) -> Value {
        self.close_page();
        self.results.clear();
        self.has_more = false;
        self.offset = offset;
        json!({
            "query": self.query, "offset": offset, "limit": PAGE_SIZE + 1,
            "include_match_offset": true
        })
    }

    pub(super) fn receive_results(&mut self, data: Value) {
        if let Value::Array(mut items) = data {
            self.has_more = items.len() > PAGE_SIZE;
            items.truncate(PAGE_SIZE);
            self.results = items;
        }
    }

    fn close_page(&mut self) {
        self.selected = None;
        self.page = None;
        self.previous.clear();
        self.scroll_top = true;
    }

    fn read(&mut self, index: usize, cursor: Cursor) -> Value {
        // Drop the old plaintext before dispatch. A failed request must not
        // leave the previous chat or its navigation controls on screen.
        self.page = None;
        self.selected = Some(index);
        self.position = cursor;
        self.scroll_top = true;
        json!({
            "session_id": self.results[index]["id"],
            "offset": cursor.offset, "char_offset": cursor.char_offset, "limit": 20
        })
    }

    pub(super) fn receive_page(&mut self, data: Value) {
        self.page = Some(data);
        self.scroll_top = true;
    }
}

pub(super) fn render(app: &mut AppState, ui: &mut egui::Ui) {
    let search = &mut app.search;
    if std::mem::take(&mut search.scroll_top) {
        ui.scroll_to_cursor(Some(Align::Min));
    }
    if let (Some(index), Some(doc)) = (search.selected, search.page.as_ref()) {
        let next = Cursor::next(doc);
        let mut target = None;
        let mut back = false;
        ui.horizontal_wrapped(|ui| {
            back = ui.button(tr("返回结果", "Back to results")).clicked();
            if search.position != Cursor::default()
                && ui.button(tr("从头阅读", "Read from start")).clicked()
            {
                search.previous.clear();
                target = Some(Cursor::default());
            }
            if !search.previous.is_empty() && ui.button(tr("上一页", "Previous page")).clicked()
            {
                target = search.previous.pop();
            }
            if let Some(cursor) = next
                && ui.button(tr("下一页", "Next page")).clicked()
            {
                search.previous.push(search.position);
                target = Some(cursor);
            }
        });
        if back {
            search.close_page();
            return;
        }
        if let Some(cursor) = target {
            let params = search.read(index, cursor);
            app.submit_read("read_session", params);
            return;
        }
        ui.heading(doc["title"].as_str().unwrap_or_default());
        if search.position == Cursor::hit(&search.results[index])
            && search.results[index]["message_index"].is_number()
        {
            ui.weak(tr("已定位到匹配的消息", "Showing the matching message"));
        }
        if let Some(messages) = doc["messages"].as_array() {
            for message in messages {
                ui.separator();
                let n = message["index"].as_u64().unwrap_or_default() + 1;
                let role = message["role"].as_str().unwrap_or_default();
                ui.strong(format!("#{n}  {role}"));
                ui.label(message["text"].as_str().unwrap_or_default());
            }
        }
        if let Some(cursor) = next
            && ui.button(tr("继续阅读", "Continue reading")).clicked()
        {
            search.previous.push(search.position);
            let params = search.read(index, cursor);
            app.submit_read("read_session", params);
        }
        return;
    }

    ui.heading(tr("搜索历史会话", "Search archived chats"));
    let submit = ui
        .horizontal_wrapped(|ui| {
            let response = ui.add(
                TextEdit::singleline(&mut search.input)
                    .hint_text(tr(
                        "输入关键词，留空列出最新会话",
                        "Keyword (leave empty for latest)",
                    ))
                    .desired_width(340.0),
            );
            let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.button(tr("搜索", "Search")).clicked() || enter
        })
        .inner;
    if submit {
        app.submit_search();
        return;
    }
    if app.busy {
        return;
    }
    ui.separator();
    if search.results.is_empty() && app.error.is_empty() {
        ui.weak(tr("没有找到会话", "No chats found"));
    }
    let mut offset = None;
    ui.horizontal_wrapped(|ui| {
        if search.offset > 0 && ui.button(tr("上一页", "Previous page")).clicked() {
            offset = Some(search.offset.saturating_sub(PAGE_SIZE));
        }
        if !search.results.is_empty() {
            ui.label(format!(
                "{}–{}",
                search.offset + 1,
                search.offset + search.results.len()
            ));
        }
        if search.has_more && ui.button(tr("下一页", "Next page")).clicked() {
            offset = Some(search.offset + PAGE_SIZE);
        }
    });
    if let Some(offset) = offset {
        let params = search.list(offset);
        app.submit_read("search_sessions", params);
        return;
    }
    for (index, item) in search.results.iter().enumerate() {
        let title = item["title"].as_str().unwrap_or_default();
        let project = item["project"].as_str().unwrap_or_default();
        let source = item["source"].as_str().unwrap_or_default();
        let date = item["updated"]
            .as_str()
            .and_then(|s| s.get(..10))
            .unwrap_or_default();
        if ui
            .selectable_label(false, format!("[{source} / {project}] {title}  {date}"))
            .clicked()
        {
            let cursor = Cursor::hit(item);
            search.previous.clear();
            let params = search.read(index, cursor);
            app.submit_read("read_session", params);
            return;
        }
        if let Some(snippet) = item["match"].as_str() {
            ui.weak(snippet);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{archive, config::Config, reader};
    use std::fs;

    #[test]
    fn list_requests_use_lookahead_and_the_submitted_query() {
        let mut search = Search {
            input: "archive".into(),
            ..Default::default()
        };
        let args = search.start();
        assert_eq!(args["limit"], PAGE_SIZE + 1);
        search.receive_results(Value::Array(vec![json!({}); PAGE_SIZE + 1]));
        assert!(search.has_more);
        assert_eq!(search.results.len(), PAGE_SIZE);
        search.input = "new text".into();
        let args = search.list(PAGE_SIZE);
        assert_eq!(args["offset"], PAGE_SIZE);
        assert_eq!(args["query"], "archive");
        assert!(search.results.is_empty());
        search.receive_results(Value::Array(vec![json!({}); PAGE_SIZE]));
        assert!(!search.has_more);
        assert_eq!(search.start()["offset"], 0);
    }

    #[test]
    fn long_match_and_page_cursors_read_original_unicode_text() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("archive");
        Config::new(String::new(), vec!["*".into()], vec![], 300)?.init(&root, None)?;
        let inbox = root.join("inbox/manual/demo");
        fs::create_dir_all(&inbox)?;
        let mut messages: Vec<_> = (0..21)
            .map(|i| json!({"role":"user","text": format!("Intro {i}")}))
            .collect();
        let prefix = "İ中".repeat(12500);
        messages.push(
            json!({"role":"assistant","text":format!("{prefix}FiNdMe{}tail", "图".repeat(25000))}),
        );
        let chat = json!([{"id":"demo","title":"Example","messages":messages}]);
        fs::write(inbox.join("chat.json"), serde_json::to_vec(&chat)?)?;
        archive::sync(&root, dir.path(), true, false)?;
        let mut search = Search {
            input: "findme".into(),
            ..Default::default()
        };
        let args = search.start();
        let original = reader::call(&root, None, "search_sessions", &json!({"query":"findme"}))?;
        assert!(original[0].get("match_char_offset").is_none());
        search.receive_results(reader::call(&root, None, "search_sessions", &args)?);
        let hit = Cursor::hit(&search.results[0]);
        assert_eq!(hit.offset, 21);
        assert_eq!(hit.char_offset, 25000 - 64);
        let read = |args: Value| reader::call(&root, None, "read_session", &args);
        let first = read(search.read(0, hit))?;
        assert!(
            first["messages"][0]["text"]
                .as_str()
                .unwrap()
                .contains("FiNdMe")
        );
        let next = Cursor::next(&first).unwrap();
        assert_eq!(next.offset, 21);
        assert_eq!(next.char_offset, hit.char_offset + 24000);
        search.receive_page(first);
        let args = search.read(0, next);
        assert!(search.page.is_none());
        let last = read(args)?;
        assert!(
            last["messages"][0]["text"]
                .as_str()
                .unwrap()
                .ends_with("tail")
        );
        assert!(Cursor::next(&last).is_none());
        let start = read(search.read(0, Cursor::default()))?;
        assert_eq!(Cursor::next(&start).unwrap().offset, 20);
        Ok(())
    }
}
