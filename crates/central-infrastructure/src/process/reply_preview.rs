//! Memory-only preview of one provider's current assistant text.

const MAX_PREVIEW_BYTES: usize = 24 * 1024;

#[derive(Default)]
pub(crate) struct ReplyPreview {
    item: Option<String>,
    visible: bool,
    text: String,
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

    pub(crate) fn display(&self) -> Option<String> {
        let text = self.text.trim_start();
        // Plans only appear once the final structured reply has validated.
        if !self.visible || text.is_empty() || text.starts_with('{') || text.starts_with('`') {
            return None;
        }
        Some(crate::codex::wire::sanitize_text(text).into_owned())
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
}
