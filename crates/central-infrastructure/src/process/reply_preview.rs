//! Memory-only preview of one provider's current assistant turn
//! (streaming visible reply text, reasoning/thinking summary, and tool calls).

use central_application::contracts::LeaderPreviewSnapshot;
use central_domain::LeaderActivity;

const MAX_PREVIEW_BYTES: usize = 24 * 1024;
const MAX_THINKING_BYTES: usize = 32 * 1024;
const MAX_ACTIVITIES: usize = 64;

#[derive(Default)]
pub(crate) struct ReplyPreview {
    item: Option<String>,
    visible: bool,
    text: String,
    thinking: String,
    activities: Vec<LeaderActivity>,
}

impl ReplyPreview {
    pub(crate) fn begin(&mut self, item: &str, visible: bool) {
        if self.item.as_deref() != Some(item) {
            self.item = Some(item.to_owned());
            self.text.clear();
        }
        self.visible = visible;
        if !visible {
            self.text.clear();
        }
    }

    pub(crate) fn append(&mut self, item: &str, delta: &str, implicit_item: bool) {
        if self.item.as_deref() != Some(item) {
            if !implicit_item {
                return;
            }
            self.begin(item, true);
        }
        if !self.visible {
            return;
        }
        let remaining = MAX_PREVIEW_BYTES.saturating_sub(self.text.len());
        let end = delta.floor_char_boundary(remaining.min(delta.len()));
        self.text.push_str(&delta[..end]);
    }

    pub(crate) fn replace(&mut self, item: &str, text: &str) {
        self.begin(item, true);
        self.text.clear();
        self.append(item, text, false);
    }

    pub(crate) fn append_thinking(&mut self, delta: &str) {
        let remaining = MAX_THINKING_BYTES.saturating_sub(self.thinking.len());
        if remaining == 0 || delta.is_empty() {
            return;
        }
        let end = delta.floor_char_boundary(remaining.min(delta.len()));
        self.thinking.push_str(&delta[..end]);
    }

    pub(crate) fn upsert_activity(&mut self, incoming: LeaderActivity) {
        if let Some(existing) = self.activities.iter_mut().find(|a| a.id == incoming.id) {
            if !incoming.title.trim().is_empty() {
                existing.title = incoming.title;
            }
            if incoming.kind.is_some() {
                existing.kind = incoming.kind;
            }
            if !incoming.status.trim().is_empty() {
                existing.status = incoming.status;
            }
            return;
        }
        if self.activities.len() < MAX_ACTIVITIES {
            self.activities.push(incoming);
        }
    }

    pub(crate) fn display(&self) -> Option<String> {
        let text = self.text.trim_start();
        // Plans only appear once the final structured reply has validated.
        if !self.visible || text.is_empty() || text.starts_with('{') || text.starts_with('`') {
            return None;
        }
        Some(crate::codex::wire::sanitize_text(text).into_owned())
    }

    pub(crate) fn display_thinking(&self) -> Option<String> {
        let trimmed = self.thinking.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(crate::codex::wire::sanitize_text(trimmed).into_owned())
    }

    pub(crate) fn snapshot(&self) -> Option<LeaderPreviewSnapshot> {
        let text = self.display();
        let thinking = self.display_thinking();
        if text.is_none() && thinking.is_none() && self.activities.is_empty() {
            return None;
        }
        let activities = self
            .activities
            .iter()
            .map(|a| LeaderActivity {
                id: a.id.clone(),
                title: crate::codex::wire::sanitize_text(&a.title).into_owned(),
                kind: a.kind.clone(),
                status: a.status.clone(),
            })
            .collect();
        Some(LeaderPreviewSnapshot {
            text: text.unwrap_or_default(),
            thinking,
            activities,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_appends_visible_text_and_hides_commentary_and_plans() {
        let mut preview = ReplyPreview::default();
        preview.begin("comment", false);
        preview.append("comment", "Thinking", true);
        assert_eq!(preview.display(), None);
        preview.append("reply", "Xin ", true);
        preview.append("reply", "chào", true);
        assert_eq!(preview.display().as_deref(), Some("Xin chào"));
        preview.replace("plan", "{\"version\":1");
        assert_eq!(preview.display(), None);
    }

    #[test]
    fn preview_accumulates_thinking_and_upserts_tool_activities() {
        let mut preview = ReplyPreview::default();
        preview.append_thinking("Step 1: ");
        preview.append_thinking("inspect files.");
        preview.upsert_activity(LeaderActivity {
            id: "tc-1".into(),
            title: "read_file Cargo.toml".into(),
            kind: Some("read".into()),
            status: "in_progress".into(),
        });
        preview.upsert_activity(LeaderActivity {
            id: "tc-1".into(),
            title: "".into(),
            kind: None,
            status: "completed".into(),
        });
        preview.append("reply", "Done.", true);

        let snap = preview.snapshot().expect("snapshot present");
        assert_eq!(snap.text, "Done.");
        assert_eq!(snap.thinking.as_deref(), Some("Step 1: inspect files."));
        assert_eq!(snap.activities.len(), 1);
        assert_eq!(snap.activities[0].title, "read_file Cargo.toml");
        assert_eq!(snap.activities[0].kind.as_deref(), Some("read"));
        assert_eq!(snap.activities[0].status, "completed");
    }
}
