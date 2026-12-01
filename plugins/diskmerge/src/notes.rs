//! Admin notes (e.g. "mux chapters from MEDIA1 into MEDIA0"): free text, optionally
//! tied to a library title and an episode. Kept in the plugin storage under a single key.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

/// Key of the note list in the plugin storage.
pub const KEY: &str = "notes";
const TEXT_MAX: usize = 10_000;
const TITLE_MAX: usize = 300;
const EPISODE_MAX: usize = 32;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: Uuid,
    /// Library title the note belongs to.
    pub item: Option<Uuid>,
    /// Title name at the time of writing (stays even when the title disappears from the list).
    pub title: Option<String>,
    /// Series episode (`S01E02`).
    pub episode: Option<String>,
    pub text: String,
    pub done: bool,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

/// New note (without `id`) or an edit of an existing one.
#[derive(Debug, Deserialize)]
pub struct NoteInput {
    #[serde(default)]
    pub id: Option<Uuid>,
    #[serde(default)]
    pub item: Option<Uuid>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub episode: Option<String>,
    pub text: String,
    #[serde(default)]
    pub done: bool,
}

/// Input error (code for the UI).
#[derive(Debug, PartialEq, Eq)]
pub enum Invalid {
    Empty,
    TooLong,
    NotFound,
}

impl Invalid {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Empty => "note_empty",
            Self::TooLong => "note_too_long",
            Self::NotFound => "note_not_found",
        }
    }
}

/// Trimmed text; empty = `None`.
fn clean(value: Option<String>, max: usize) -> Result<Option<String>, Invalid> {
    let Some(value) = value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    if value.chars().count() > max {
        return Err(Invalid::TooLong);
    }
    Ok(Some(value))
}

/// Saves a new note (at the top) or edits an existing one; returns the saved one.
pub fn save(notes: &mut Vec<Note>, input: NoteInput, now: OffsetDateTime) -> Result<Note, Invalid> {
    let text = clean(Some(input.text), TEXT_MAX)?.ok_or(Invalid::Empty)?;
    let title = clean(input.title, TITLE_MAX)?;
    let episode = clean(input.episode, EPISODE_MAX)?;
    if let Some(id) = input.id {
        let note = notes
            .iter_mut()
            .find(|n| n.id == id)
            .ok_or(Invalid::NotFound)?;
        // an edit changes only the text and status; title and episode stay from the time of writing
        note.text = text;
        note.done = input.done;
        note.updated_at = now;
        return Ok(note.clone());
    }
    let note = Note {
        id: Uuid::now_v7(),
        item: input.item,
        title,
        episode,
        text,
        done: input.done,
        created_at: now,
        updated_at: now,
    };
    notes.insert(0, note.clone());
    Ok(note)
}

/// Removes a note; `false` = there was none.
pub fn delete(notes: &mut Vec<Note>, id: Uuid) -> bool {
    let before = notes.len();
    notes.retain(|n| n.id != id);
    notes.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(text: &str) -> NoteInput {
        NoteInput {
            id: None,
            item: None,
            title: None,
            episode: None,
            text: text.into(),
            done: false,
        }
    }

    #[test]
    fn new_notes_go_first_and_are_trimmed() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let mut notes = Vec::new();
        save(&mut notes, input("první"), now).unwrap();
        let item = Uuid::now_v7();
        let second = save(
            &mut notes,
            NoteInput {
                item: Some(item),
                title: Some("  Dawn of the Dead ".into()),
                episode: Some(" ".into()),
                ..input("  zmuxovat kapitoly z MEDIA1 \n")
            },
            now,
        )
        .unwrap();
        assert_eq!(notes[0].id, second.id);
        assert_eq!(second.text, "zmuxovat kapitoly z MEDIA1");
        assert_eq!(second.title.as_deref(), Some("Dawn of the Dead"));
        assert_eq!(second.episode, None);
        assert_eq!(second.item, Some(item));
    }

    #[test]
    fn editing_keeps_the_title_and_marks_done() {
        let mut notes = Vec::new();
        let created = OffsetDateTime::UNIX_EPOCH;
        let note = save(
            &mut notes,
            NoteInput {
                item: Some(Uuid::now_v7()),
                title: Some("Film".into()),
                episode: Some("S01E02".into()),
                ..input("a")
            },
            created,
        )
        .unwrap();
        let later = created + time::Duration::hours(1);
        let edited = save(
            &mut notes,
            NoteInput {
                id: Some(note.id),
                done: true,
                ..input("b")
            },
            later,
        )
        .unwrap();
        assert_eq!(edited.text, "b");
        assert!(edited.done);
        assert_eq!(edited.title.as_deref(), Some("Film"));
        assert_eq!(edited.episode.as_deref(), Some("S01E02"));
        assert_eq!(edited.item, note.item);
        assert_eq!(edited.created_at, created);
        assert_eq!(edited.updated_at, later);
        assert_eq!(notes.len(), 1);
    }

    #[test]
    fn rejects_empty_long_and_unknown() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let mut notes = Vec::new();
        assert_eq!(save(&mut notes, input("  "), now), Err(Invalid::Empty));
        assert_eq!(
            save(&mut notes, input(&"x".repeat(TEXT_MAX + 1)), now),
            Err(Invalid::TooLong)
        );
        assert_eq!(
            save(
                &mut notes,
                NoteInput {
                    id: Some(Uuid::now_v7()),
                    ..input("a")
                },
                now
            ),
            Err(Invalid::NotFound)
        );
        assert!(!delete(&mut notes, Uuid::now_v7()));
    }
}
