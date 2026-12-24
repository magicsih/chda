//! Read one completed reply, never a sliding window of old text blocks.
use crate::{AgentId, SessionId, sharing::conversation_files};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

pub struct LastReply {
    pub text: String,
    pub cwd: Option<PathBuf>,
    pub revision: ReplyRevision,
}

/// Kept by the chooser instead of the agent's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyRevision {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
}

impl ReplyRevision {
    pub fn current(&self) -> bool {
        self.path.symlink_metadata().is_ok_and(|m| {
            m.is_file() && m.len() == self.size && m.modified().ok() == Some(self.modified)
        })
    }
}

#[derive(Default)]
struct Reader {
    confirmed: bool,
    turn: Option<String>,
    cwd: Option<PathBuf>,
    message: Option<String>,
    text: String,
    complete: bool,
}

impl Reader {
    fn reset(&mut self) {
        self.complete = false;
        self.text.clear();
        self.message = None;
    }

    fn append(&mut self, content: &Value) -> Option<()> {
        for block in content.as_array()? {
            if matches!(block["type"].as_str(), Some("text" | "output_text")) {
                let part = block["text"].as_str()?;
                if self.text.len() + part.len() >= 1_048_576 {
                    return None;
                }
                self.text.push_str(part);
                self.text.push('\n');
            }
        }
        Some(())
    }

    fn claude(&mut self, row: &Value, id: &str) -> Option<()> {
        let ty = row["type"].as_str()?;
        if row["isSidechain"] == true || !matches!(ty, "user" | "assistant") {
            return Some(());
        }
        if row["sessionId"].as_str() != Some(id) {
            return None;
        }
        let message = &row["message"];
        if ty == "user" || message["role"] != "assistant" {
            self.reset();
            return Some(());
        }
        let next = message["id"].as_str().map(str::to_owned);
        if next.is_none() || next != self.message {
            self.reset();
        }
        self.message = next;
        self.cwd = row["cwd"].as_str().map(PathBuf::from);
        self.append(&message["content"])?;
        self.complete = message["stop_reason"] == "end_turn";
        Some(())
    }

    fn codex(&mut self, row: &Value, id: &str) -> Option<()> {
        let data = &row["payload"];
        let kind = row["type"].as_str()?;
        if kind == "session_meta" {
            if self.confirmed || data["id"].as_str() != Some(id) {
                return None;
            }
            self.confirmed = true;
            self.cwd = data["cwd"].as_str().map(PathBuf::from);
            return Some(());
        }
        if !self.confirmed {
            return None;
        }
        match (kind, data["type"].as_str()) {
            ("event_msg", Some("task_started")) => {
                self.reset();
                self.turn = Some(data["turn_id"].as_str()?.into());
            }
            ("turn_context", _) => {
                self.reset();
                self.cwd = data["cwd"].as_str().map(PathBuf::from);
            }
            ("event_msg", Some("user_message")) => self.reset(),
            ("event_msg", Some("turn_aborted" | "error")) => {
                self.turn = None;
                self.reset();
            }
            ("response_item", Some("message")) => {
                if data["role"] == "assistant" && data["phase"] == "final_answer" {
                    if self.complete {
                        self.reset();
                        self.turn = None;
                    }
                    self.append(&data["content"])?;
                } else {
                    self.reset();
                }
            }
            ("event_msg", Some("task_complete")) => {
                self.complete =
                    self.turn.is_some() && self.turn.as_deref() == data["turn_id"].as_str();
            }
            _ => {}
        }
        Some(())
    }
}

/// The complete transcript must be readable and unchanged during the read.
pub fn last_reply(agent: AgentId, session: &SessionId, roots: &[PathBuf]) -> Option<LastReply> {
    const LIMIT: u64 = 33_554_432;
    let deadline = Instant::now() + Duration::from_secs(2);
    let files = conversation_files(agent, session, roots, deadline);
    let [path] = files.as_slice() else {
        return None;
    };
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return None;
    }
    let revision = ReplyRevision {
        path: path.clone(),
        size: meta.len(),
        modified: meta.modified().ok()?,
    };
    let mut reader = Reader::default();
    for line in BufReader::new(file.take(LIMIT + 1)).lines() {
        if Instant::now() >= deadline {
            return None;
        }
        let row = serde_json::from_str(&line.ok()?).ok()?;
        match agent {
            AgentId::Claude => reader.claude(&row, &session.0)?,
            AgentId::Codex => reader.codex(&row, &session.0)?,
            _ => return None,
        }
    }
    if !reader.complete
        || reader.text.is_empty()
        || !revision.current()
        || Instant::now() >= deadline
    {
        return None;
    }
    Some(LastReply {
        text: reader.text,
        cwd: reader.cwd.filter(|p| p.is_absolute()),
        revision,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn codex_requires_final_text_and_matching_completion_in_the_latest_turn() {
        let mut r = Reader::default();
        for row in [
            json!({"type":"session_meta","payload":{"id":"a"}}),
            json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"1"}}),
            json!({"type":"turn_context","payload":{"cwd":"/work"}}),
            json!({"type":"response_item","payload":{"type":"message","role":"assistant","phase":"commentary","content":[{"type":"output_text","text":"./old.html"}]}}),
            json!({"type":"response_item","payload":{"type":"message","role":"assistant","phase":"final_answer","content":[{"type":"output_text","text":"./a.html"},{"type":"output_text","text":"./b.html"}]}}),
        ] {
            r.codex(&row, "a").unwrap();
        }
        assert!(!r.complete);
        r.codex(&json!({"type":"response_item","payload":{"type":"message","role":"assistant","phase":"final_answer","content":[{"type":"output_text","text":"done"}]}}),"a").unwrap();
        assert_eq!(r.text, "./a.html\n./b.html\ndone\n");
        let complete =
            |id: &str| json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":id}});
        r.codex(&complete("other"), "a").unwrap();
        assert!(!r.complete);
        r.codex(&complete("1"), "a").unwrap();
        assert!(r.complete);
        r.codex(
            &json!({"type":"event_msg","payload":{"type":"turn_aborted"}}),
            "a",
        )
        .unwrap();
        assert!(!r.complete && r.text.is_empty());
    }

    #[test]
    fn claude_joins_only_same_message_blocks_and_discards_interrupted_turns() {
        let mut r = Reader::default();
        for (id, txt, end) in [
            ("prev", "old", true),
            ("next", "one", false),
            ("next", "two", true),
        ] {
            let row = json!({"type":"assistant","sessionId":"s","message":{"id":id,"role":"assistant","stop_reason":end.then_some("end_turn"),"content":[{"type":"text","text":txt}]}});
            r.claude(&row, "s").unwrap();
            assert_eq!(r.complete, end);
        }
        r.claude(&json!({"type":"assistant","sessionId":"child","isSidechain":true,"message":{"role":"assistant","content":[{"type":"text","text":"./child.html"}]}}),"s").unwrap();
        assert!(r.complete);
        assert_eq!(r.text, "one\ntwo\n");
        r.claude(&json!({"type":"user","sessionId":"s"}), "s")
            .unwrap();
        assert!(!r.complete && r.text.is_empty());
    }
}
