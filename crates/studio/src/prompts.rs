//! Saved prompts and prompt lists (`/api/prompts`), and agent skills
//! (`/api/skills`).
//!
//! Prompts are text the user keeps for reuse; FlintTrade can keep its
//! review prompts there. Skills are instruction folders Studio's own tools
//! read in chats with tools on, which FlintTrade's chats never turn on, so
//! the desk only lists them. Every route goes with the user's full key.

use serde::{Deserialize, Serialize};

use crate::client::{BuildRefused, Client, Query, Request, Route};
use crate::key::ApiKey;
use crate::wire::Form;

/// The largest skill zip Studio imports (20 MB).
pub const SKILL_ARCHIVE_LIMIT_BYTES: usize = 20 * 1024 * 1024;

/// A saved prompt. Times are milliseconds since 1970.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptEntry {
    /// Its id (128 characters at most).
    pub id: String,
    /// Its name (500 at most).
    pub name: String,
    /// Its text (100,000 at most).
    pub text: String,
    /// Made.
    pub created_at: i64,
    /// Changed.
    pub updated_at: i64,
}

/// A list of prompt ids.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptList {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its prompts (10,000 at most).
    pub items: Vec<String>,
    /// Made.
    pub created_at: i64,
    /// Changed.
    pub updated_at: i64,
}

/// `GET /api/prompts/entries`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PromptEntries {
    /// The prompts.
    pub entries: Vec<PromptEntry>,
}

/// `GET /api/prompts/lists`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PromptLists {
    /// The lists.
    pub lists: Vec<PromptList>,
}

/// A bulk save's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Saved {
    /// How many.
    pub count: u64,
}

/// An agent skill.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Skill {
    /// Its name.
    pub name: String,
    /// What it is for.
    pub description: String,
    /// `agents`, `claude` or `bundled`.
    pub source: String,
    /// On.
    pub enabled: bool,
    /// Readable.
    pub valid: bool,
    /// Another skill of the same name wins.
    pub shadowed: bool,
    /// Why it is not valid.
    #[serde(default)]
    pub error: Option<String>,
    /// Its instructions (one skill's read only).
    #[serde(default)]
    pub instructions: Option<String>,
}

/// `POST /api/skills/import`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SkillImport {
    /// Imported.
    pub imported: Vec<Skill>,
    /// Not imported, with why.
    pub failed: Vec<SkillFailure>,
}

/// A skill that did not import.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SkillFailure {
    /// Its name.
    pub name: String,
    /// Why.
    pub error: String,
}

fn entry_ok(entry: &PromptEntry) -> Result<(), BuildRefused> {
    if entry.id.is_empty()
        || entry.id.chars().count() > 128
        || entry.name.chars().count() > 500
        || entry.text.chars().count() > 100_000
    {
        Err(BuildRefused::BadData(
            "a prompt's id, name or text is longer than Studio keeps",
        ))
    } else {
        Ok(())
    }
}

fn list_ok(list: &PromptList) -> Result<(), BuildRefused> {
    if list.id.is_empty()
        || list.id.chars().count() > 128
        || list.name.chars().count() > 500
        || list.items.len() > 10_000
    {
        Err(BuildRefused::BadData(
            "a list's id, name or items are more than Studio keeps",
        ))
    } else {
        Ok(())
    }
}

fn skill_name(name: &str) -> Result<(), BuildRefused> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(BuildRefused::BadPart)
    }
}

impl Client {
    /// `GET /api/prompts/entries`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key.
    pub fn prompt_entries(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::PromptEntries, key, &[], Query::new())
    }

    /// `PUT /api/prompts/entries/{entry_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::prompt_entries`], and [`BuildRefused::BadData`] for
    /// more than Studio keeps.
    pub fn prompt_entry_save(
        &self,
        key: &ApiKey,
        entry: &PromptEntry,
    ) -> Result<Request, BuildRefused> {
        entry_ok(entry)?;
        self.send_json(
            Route::PromptEntrySave,
            key,
            &[("entry_id", &entry.id)],
            entry,
        )
    }

    /// `DELETE /api/prompts/entries/{entry_id}`: 204.
    ///
    /// # Errors
    ///
    /// As [`Client::prompt_entries`], and [`BuildRefused::BadPart`] for an
    /// id that cannot be a path part.
    pub fn prompt_entry_delete(&self, key: &ApiKey, entry: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::PromptEntryDelete,
            key,
            &[("entry_id", entry)],
            Query::new(),
        )
    }

    /// `POST /api/prompts/entries/bulk`.
    ///
    /// # Errors
    ///
    /// As [`Client::prompt_entry_save`].
    pub fn prompt_entries_bulk(
        &self,
        key: &ApiKey,
        entries: &[PromptEntry],
    ) -> Result<Request, BuildRefused> {
        entries.iter().try_for_each(entry_ok)?;
        let body = serde_json::json!({ "entries": entries });
        self.send_json(Route::PromptEntriesBulk, key, &[], &body)
    }

    /// `GET /api/prompts/lists`.
    ///
    /// # Errors
    ///
    /// As [`Client::prompt_entries`].
    pub fn prompt_lists(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::PromptLists, key, &[], Query::new())
    }

    /// `PUT /api/prompts/lists/{list_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::prompt_entry_save`].
    pub fn prompt_list_save(
        &self,
        key: &ApiKey,
        list: &PromptList,
    ) -> Result<Request, BuildRefused> {
        list_ok(list)?;
        self.send_json(Route::PromptListSave, key, &[("list_id", &list.id)], list)
    }

    /// `DELETE /api/prompts/lists/{list_id}`: 204.
    ///
    /// # Errors
    ///
    /// As [`Client::prompt_entry_delete`].
    pub fn prompt_list_delete(&self, key: &ApiKey, list: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::PromptListDelete,
            key,
            &[("list_id", list)],
            Query::new(),
        )
    }

    /// `POST /api/prompts/lists/bulk`.
    ///
    /// # Errors
    ///
    /// As [`Client::prompt_entry_save`].
    pub fn prompt_lists_bulk(
        &self,
        key: &ApiKey,
        lists: &[PromptList],
    ) -> Result<Request, BuildRefused> {
        lists.iter().try_for_each(list_ok)?;
        let body = serde_json::json!({ "lists": lists });
        self.send_json(Route::PromptListsBulk, key, &[], &body)
    }

    /// `GET /api/skills`.
    ///
    /// # Errors
    ///
    /// As [`Client::prompt_entries`].
    pub fn skills(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::Skills, key, &[], Query::new())
    }

    /// `GET /api/skills/{name}`: with its instructions.
    ///
    /// # Errors
    ///
    /// As [`Client::prompt_entries`], and [`BuildRefused::BadPart`] for a
    /// name that is not lower-case letters, digits and `-`.
    pub fn skill(&self, key: &ApiKey, name: &str) -> Result<Request, BuildRefused> {
        skill_name(name)?;
        self.read_at(Route::Skill, key, &[("name", name)], Query::new())
    }

    /// `POST /api/skills`: 201 with the new skill.
    ///
    /// # Errors
    ///
    /// As [`Client::skill`].
    pub fn skill_create(
        &self,
        key: &ApiKey,
        name: &str,
        description: &str,
        instructions: &str,
    ) -> Result<Request, BuildRefused> {
        skill_name(name)?;
        let body = serde_json::json!({
            "name": name,
            "description": description,
            "instructions": instructions,
        });
        self.send_json(Route::SkillCreate, key, &[], &body)
    }

    /// `PUT /api/skills/{name}`.
    ///
    /// # Errors
    ///
    /// As [`Client::skill`].
    pub fn skill_update(
        &self,
        key: &ApiKey,
        name: &str,
        description: &str,
        instructions: &str,
    ) -> Result<Request, BuildRefused> {
        skill_name(name)?;
        let body = serde_json::json!({ "description": description, "instructions": instructions });
        self.send_json(Route::SkillUpdate, key, &[("name", name)], &body)
    }

    /// `DELETE /api/skills/{name}`: 204.
    ///
    /// # Errors
    ///
    /// As [`Client::skill`].
    pub fn skill_delete(&self, key: &ApiKey, name: &str) -> Result<Request, BuildRefused> {
        skill_name(name)?;
        self.read_at(Route::SkillDelete, key, &[("name", name)], Query::new())
    }

    /// `PUT /api/skills/{name}/enabled`.
    ///
    /// # Errors
    ///
    /// As [`Client::skill`].
    pub fn skill_enabled(
        &self,
        key: &ApiKey,
        name: &str,
        on: bool,
    ) -> Result<Request, BuildRefused> {
        skill_name(name)?;
        self.send_json(
            Route::SkillEnabled,
            key,
            &[("name", name)],
            &serde_json::json!({ "enabled": on }),
        )
    }

    /// `PUT /api/skills`: every skill on or off, or back to a fresh
    /// install's defaults with `None`.
    ///
    /// # Errors
    ///
    /// As [`Client::prompt_entries`].
    pub fn skills_enable_all(
        &self,
        key: &ApiKey,
        on: Option<bool>,
    ) -> Result<Request, BuildRefused> {
        self.send_json(
            Route::SkillsEnableAll,
            key,
            &[],
            &serde_json::json!({ "enabled": on }),
        )
    }

    /// `GET /api/skills/{name}/export`: the skill as a zip.
    ///
    /// # Errors
    ///
    /// As [`Client::skill`].
    pub fn skill_export(&self, key: &ApiKey, name: &str) -> Result<Request, BuildRefused> {
        skill_name(name)?;
        Ok(self
            .read_at(Route::SkillExport, key, &[("name", name)], Query::new())?
            .accepting("application/zip"))
    }

    /// `POST /api/skills/import`: skills from a zip.
    ///
    /// # Errors
    ///
    /// As [`Client::prompt_entries`], and [`BuildRefused::BadData`] for an
    /// empty file, one over 20 MB, or one that is not a zip.
    pub fn skill_import(
        &self,
        key: &ApiKey,
        file_name: &str,
        bytes: &[u8],
    ) -> Result<Request, BuildRefused> {
        if bytes.is_empty() || bytes.len() > SKILL_ARCHIVE_LIMIT_BYTES || !bytes.starts_with(b"PK")
        {
            return Err(BuildRefused::BadData("a zip of up to 20 MB"));
        }
        let form = Form::new().file("file", file_name, bytes).finish();
        self.call(Route::SkillImport, Some(key), &[], Query::new(), Some(form))
    }
}
