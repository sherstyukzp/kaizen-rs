use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::entity::{Entity, EntityKind, Id, Reference, opt_ref, refs};
use crate::error::{ValidationError, check};

/// A Markdown note.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Note {
    pub title: String,
    /// Markdown.
    pub content: String,
    pub is_pinned: bool,
    pub is_favorite: bool,
    pub life_area_id: Option<Id>,
    pub goal_id: Option<Id>,
    pub tag_ids: Vec<Id>,
    pub person_ids: Vec<Id>,
    pub archived_at: Option<DateTime<Utc>>,
}

impl Note {
    /// The title, or the first non-empty line of the content.
    pub fn display_title(&self) -> &str {
        if !self.title.trim().is_empty() {
            return self.title.trim();
        }
        self.content
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(|l| l.trim_start_matches('#').trim())
            .unwrap_or("Untitled")
    }

    pub fn matches_query(&self, query: &str) -> bool {
        let q = query.to_lowercase();
        self.title.to_lowercase().contains(&q) || self.content.to_lowercase().contains(&q)
    }
}

impl Entity for Note {
    const KIND: EntityKind = EntityKind::Note;

    fn normalize(&mut self) {
        self.tag_ids.sort();
        self.tag_ids.dedup();
        self.person_ids.sort();
        self.person_ids.dedup();
    }

    fn validate(&self) -> Result<(), ValidationError> {
        check::max_len("title", &self.title, 500)?;
        check::max_len("content", &self.content, 1_000_000)
    }

    fn references(&self) -> Vec<Reference> {
        opt_ref(EntityKind::LifeArea, self.life_area_id)
            .into_iter()
            .chain(opt_ref(EntityKind::Goal, self.goal_id))
            .chain(refs(EntityKind::Tag, &self.tag_ids))
            .chain(refs(EntityKind::Person, &self.person_ids))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_title_falls_back_to_first_line() {
        let note = Note {
            content: "\n# Shopping\n- milk".into(),
            ..Default::default()
        };
        assert_eq!(note.display_title(), "Shopping");
        assert_eq!(Note::default().display_title(), "Untitled");
    }
}
