//! Codex can rotate a single thread across several dated, compressed or archived rollouts.
//! Index just the directory entries until we know which threads need to be re-read.
use super::*;

pub(super) struct Rollout {
    pub id: [u8; 36],
    pub path: PathBuf,
    pub st: Metadata,
}

fn uuid(s: &str) -> Option<[u8; 36]> {
    let mut buf: [u8; 36] = s.as_bytes().try_into().ok()?;
    for (i, b) in buf.iter().enumerate() {
        if !match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        } {
            return None;
        }
    }
    buf.make_ascii_lowercase();
    Some(buf)
}

pub(super) fn thread_id(filename: &str) -> Option<[u8; 36]> {
    let raw = filename
        .strip_suffix(".zst")
        .unwrap_or(filename)
        .strip_suffix(".jsonl")?
        .strip_prefix("rollout-")?;
    let (date, tail) = raw.split_at_checked(20)?;
    for (i, b) in date.bytes().enumerate() {
        if !match i {
            4 | 7 | 13 | 16 | 19 => b == b'-',
            10 => b == b'T',
            _ => b.is_ascii_digit(),
        } {
            return None;
        }
    }
    if let Some((id, seg)) = tail.split_once('_') {
        uuid(seg)?;
        uuid(id)
    } else {
        uuid(tail)
    }
}

impl Scan<'_> {
    pub(super) fn finish_rollouts(&mut self) -> Result<()> {
        let mut entries = std::mem::take(&mut self.rollouts);
        entries.sort_unstable_by(|a, b| {
            a.id.cmp(&b.id)
                .then_with(|| name(&a.path).cmp(name(&b.path)))
                .then_with(|| a.path.cmp(&b.path))
        });
        for group in entries.chunk_by(|a, b| a.id == b.id) {
            if let [one] = group {
                self.single(&one.path, &one.st)?;
                continue;
            }
            let id = std::str::from_utf8(&group[0].id)?;
            let members: Vec<_> = group.iter().map(|e| (e.path.as_path(), &e.st)).collect();
            if self.sink.unchanged_group(id, &members)? {
                continue;
            }
            let result = merge(id, group).and_then(|doc| self.save(doc));
            self.report(result)?;
        }
        Ok(())
    }
}

fn merge(id: &str, group: &[Rollout]) -> Result<Session> {
    let mut doc = Session {
        source: "codex".to_owned(),
        session_id: id.to_owned(),
        ..Default::default()
    };
    let mut size = 0usize;
    for entry in group {
        let mut part = text::codex(&entry.path)?;
        if part.messages.is_empty() {
            continue;
        }
        ensure!(
            part.session_id.eq_ignore_ascii_case(id),
            "inconsistent thread identity"
        );
        if doc.project.is_empty() {
            doc.project = part.project;
        }
        if !part.updated.is_empty() {
            doc.updated = part.updated;
        }
        size += part
            .messages
            .iter()
            .map(|m| m.text.len() + 128)
            .sum::<usize>();
        ensure!(size <= MAX_DOCUMENT, "oversized session");
        doc.messages.append(&mut part.messages);
    }
    // Filenames already sort chronologically. Only reorder out-of-order timed
    // snapshots, e.g. copied history or multiple segments created in one second.
    let at = |m: &Message| DateTime::parse_from_rfc3339(&m.time).ok();
    if doc.messages.iter().all(|m| !m.time.is_empty()) && !doc.messages.is_sorted_by_key(at) {
        doc.messages.sort_by_cached_key(at);
    }
    // Hash borrowed tuples, avoiding another copy of the message text.
    let mut unique = HashSet::with_capacity(doc.messages.len());
    let keep: Vec<bool> = doc
        .messages
        .iter()
        .map(|m| unique.insert((&m.time, &m.role, &m.text)))
        .collect();
    drop(unique);
    let mut keep = keep.into_iter();
    doc.messages.retain(|_| keep.next().unwrap());
    if let Some(last) = doc.messages.last()
        && !last.time.is_empty()
    {
        doc.updated.clone_from(&last.time);
    }
    Ok(doc)
}
