//! The Library (`/api/library`): every file Studio holds (uploads, chat
//! attachments, generated pictures and audio, tool files, exported
//! datasets), with folders, favourites and where each kind is stored.
//!
//! A key sees model folders as `ref:` handles and storage paths emptied;
//! the handles stop working when Studio restarts, so FlintTrade keeps
//! item ids only while a list is on screen. Audio and video play through a
//! six-hour link ([`Client::library_item_stream_url`], then
//! [`Client::library_item_stream`]) that takes no key. Moving a storage
//! folder and opening the file manager act on Studio's own computer and
//! need the installation's owner; the desk offers neither. Every other
//! route goes with the user's full key.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::client::{BuildRefused, Client, Query, Request, Route};
use crate::key::ApiKey;
use crate::wire::{Form, SignedLink};

/// The largest note text Studio saves (5,000,000 characters).
pub const NOTE_LIMIT_CHARS: usize = 5_000_000;

/// A Library item.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    /// Its id: `upload:...`, `attachment:...`, `ref:...` and the like.
    pub id: String,
    /// Its name, as the user named it.
    pub name: String,
    /// Where it comes from: `upload`, `chat`, `sandbox`, `image`, `audio`
    /// and others.
    pub source: String,
    /// Its media type.
    #[serde(default)]
    pub content_type: Option<String>,
    /// Its size.
    #[serde(default)]
    pub size_bytes: Option<u64>,
    /// Made, milliseconds since 1970.
    #[serde(default)]
    pub created_at: Option<i64>,
    /// The chat it belongs to.
    #[serde(default)]
    pub thread_id: Option<String>,
    /// The project it belongs to.
    #[serde(default)]
    pub project_id: Option<String>,
    /// Text only, no file.
    #[serde(default)]
    pub text_only: bool,
    /// A favourite.
    #[serde(default)]
    pub favorite: bool,
    /// Its Library folder.
    #[serde(default)]
    pub folder_id: Option<String>,
    /// Archived with its chat.
    #[serde(default)]
    pub archived: bool,
}

/// A Library folder.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its parent.
    #[serde(default)]
    pub parent_id: Option<String>,
}

/// A disk's space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Disk {
    /// Its size.
    pub total_bytes: u64,
    /// Free.
    pub free_bytes: u64,
}

/// `GET /api/library`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Library {
    /// Every item.
    pub items: Vec<Item>,
    /// Every folder.
    pub folders: Vec<Folder>,
    /// The disk the Library is on, with each source's place.
    #[serde(default)]
    pub disk: Option<Value>,
    /// Bytes Studio holds that no item lists.
    #[serde(default)]
    pub unlisted_bytes: Option<u64>,
}

/// `GET /api/library/favorites`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Favorites {
    /// Favourite item ids.
    pub ids: Vec<String>,
}

/// Where one kind of file is stored.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Location {
    /// Its key: `uploads`, `outputs`, `models` and the like.
    pub key: String,
    /// Its path; empty for a key.
    #[serde(default)]
    pub path: String,
    /// Can be moved.
    #[serde(default)]
    pub movable: bool,
    /// Moved from the default.
    #[serde(default)]
    pub custom: bool,
    /// Its drive is there.
    #[serde(default)]
    pub available: bool,
    /// Its disk's space.
    #[serde(default)]
    pub disk: Option<Disk>,
}

/// `GET /api/library/locations`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Locations {
    /// Each kind.
    pub locations: Vec<Location>,
}

/// `POST /api/library/locations/move`'s answer.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocationsMoved {
    /// Each kind now.
    pub locations: Vec<Location>,
    /// A folder whose files stayed on an unplugged drive.
    #[serde(default)]
    pub left_behind: Option<String>,
}

/// `PATCH /api/library/items`: only the fields set change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemChange {
    /// The item.
    pub id: String,
    /// A new name (1 to 255 characters).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Favourite or not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub favorite: Option<bool>,
    /// Into a folder, or out of one with `Some(None)`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<Option<String>>,
}

/// `POST /api/library/uploads`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UploadIds {
    /// The new items' ids, `upload:...`.
    pub ids: Vec<String>,
}

/// `POST /api/library/items/project`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct CopiedToProject {
    /// The project already had it.
    pub already: bool,
}

/// `GET /api/library/items/stream-url`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StreamUrl {
    /// The signed path; take it with [`StreamUrl::link`].
    pub url: String,
}

impl StreamUrl {
    /// The link, if it is one to the Library's stream.
    #[must_use]
    pub fn link(&self) -> Option<SignedLink> {
        SignedLink::new(&self.url, "/api/library/items/stream")
            .filter(|link| link.path() == "/api/library/items/stream")
    }
}

fn item_id(id: &str) -> Result<(), BuildRefused> {
    if id.is_empty() || id.len() > 4096 {
        Err(BuildRefused::BadPart)
    } else {
        Ok(())
    }
}

fn folder_name(name: &str) -> Result<(), BuildRefused> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 255 {
        Err(BuildRefused::BadData("a name of 1 to 255 characters"))
    } else {
        Ok(())
    }
}

impl Client {
    /// `GET /api/library`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key.
    pub fn library(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::Library, key, &[], Query::new())
    }

    /// `GET /api/library/favorites`.
    ///
    /// # Errors
    ///
    /// As [`Client::library`].
    pub fn library_favorites(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::LibraryFavorites, key, &[], Query::new())
    }

    /// `POST /api/library/folders`.
    ///
    /// # Errors
    ///
    /// As [`Client::library`], and [`BuildRefused::BadData`] for a name
    /// Studio refuses.
    pub fn library_folder_create(
        &self,
        key: &ApiKey,
        name: &str,
        parent: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        folder_name(name)?;
        let body = serde_json::json!({ "name": name.trim(), "parentId": parent });
        self.send_json(Route::LibraryFolderCreate, key, &[], &body)
    }

    /// `PATCH /api/library/folders/{folder_id}`: rename it, or move it
    /// under `parent` (`Some(None)` for the top).
    ///
    /// # Errors
    ///
    /// As [`Client::library_folder_create`], and [`BuildRefused::BadPart`]
    /// for an id that cannot be a path part.
    pub fn library_folder_update(
        &self,
        key: &ApiKey,
        folder: &str,
        name: Option<&str>,
        parent: Option<Option<&str>>,
    ) -> Result<Request, BuildRefused> {
        let mut body = serde_json::Map::new();
        if let Some(name) = name {
            folder_name(name)?;
            body.insert("name".to_owned(), Value::String(name.trim().to_owned()));
        }
        if let Some(parent) = parent {
            body.insert(
                "parentId".to_owned(),
                parent.map_or(Value::Null, |p| Value::String(p.to_owned())),
            );
        }
        self.send_json(
            Route::LibraryFolderUpdate,
            key,
            &[("folder_id", folder)],
            &body,
        )
    }

    /// `DELETE /api/library/folders/{folder_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::library_folder_update`].
    pub fn library_folder_delete(
        &self,
        key: &ApiKey,
        folder: &str,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::LibraryFolderDelete,
            key,
            &[("folder_id", folder)],
            Query::new(),
        )
    }

    /// `PATCH /api/library/items`.
    ///
    /// # Errors
    ///
    /// As [`Client::library`], [`BuildRefused::BadPart`] for an empty id,
    /// and [`BuildRefused::BadData`] for a name Studio refuses.
    pub fn library_item_update(
        &self,
        key: &ApiKey,
        change: &ItemChange,
    ) -> Result<Request, BuildRefused> {
        item_id(&change.id)?;
        if let Some(name) = &change.name {
            folder_name(name)?;
        }
        self.send_json(Route::LibraryItemUpdate, key, &[], change)
    }

    /// `POST /api/library/items/delete`: delete the item's file. With the
    /// `fingerprint` a list gave, Studio refuses (409) when another file
    /// has taken its place.
    ///
    /// # Errors
    ///
    /// As [`Client::library`], and [`BuildRefused::BadPart`] for an empty
    /// id.
    pub fn library_item_delete(
        &self,
        key: &ApiKey,
        item: &str,
        fingerprint: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        item_id(item)?;
        let body = serde_json::json!({ "id": item, "fingerprint": fingerprint });
        self.send_json(Route::LibraryItemDelete, key, &[], &body)
    }

    /// `POST /api/library/items/opened`.
    ///
    /// # Errors
    ///
    /// As [`Client::library_item_delete`].
    pub fn library_item_opened(&self, key: &ApiKey, item: &str) -> Result<Request, BuildRefused> {
        item_id(item)?;
        self.send_json(
            Route::LibraryItemOpened,
            key,
            &[],
            &serde_json::json!({ "id": item }),
        )
    }

    /// `POST /api/library/items/project`: copy into a chat project's
    /// folder; the Library keeps its item.
    ///
    /// # Errors
    ///
    /// As [`Client::library_item_delete`].
    pub fn library_item_to_project(
        &self,
        key: &ApiKey,
        item: &str,
        project: &str,
    ) -> Result<Request, BuildRefused> {
        item_id(item)?;
        if project.is_empty() || project.len() > 256 {
            return Err(BuildRefused::BadPart);
        }
        let body = serde_json::json!({ "id": item, "projectId": project });
        self.send_json(Route::LibraryItemToProject, key, &[], &body)
    }

    /// `POST /api/library/items/reveal`: open the file manager at the
    /// item, on Studio's own computer. The installation's owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::library_item_delete`].
    pub fn library_item_reveal(&self, key: &ApiKey, item: &str) -> Result<Request, BuildRefused> {
        item_id(item)?;
        self.send_json(
            Route::LibraryItemReveal,
            key,
            &[],
            &serde_json::json!({ "id": item }),
        )
    }

    /// `GET /api/library/items/download?id=`: the item's file, with the
    /// key in the header.
    ///
    /// # Errors
    ///
    /// As [`Client::library_item_delete`].
    pub fn library_item_download(&self, key: &ApiKey, item: &str) -> Result<Request, BuildRefused> {
        item_id(item)?;
        Ok(self
            .read_at(
                Route::LibraryItemDownload,
                key,
                &[],
                Query::new().text("id", item),
            )?
            .accepting("application/octet-stream"))
    }

    /// `HEAD /api/library/items/download?id=`: its size and name, from the
    /// headers.
    ///
    /// # Errors
    ///
    /// As [`Client::library_item_delete`].
    pub fn library_item_download_head(
        &self,
        key: &ApiKey,
        item: &str,
    ) -> Result<Request, BuildRefused> {
        item_id(item)?;
        self.read_at(
            Route::LibraryItemDownloadHead,
            key,
            &[],
            Query::new().text("id", item),
        )
    }

    /// `GET /api/library/items/thumbnail?id=`: a WebP picture of an image
    /// or video item (501 when there is none).
    ///
    /// # Errors
    ///
    /// As [`Client::library_item_delete`].
    pub fn library_item_thumbnail(
        &self,
        key: &ApiKey,
        item: &str,
    ) -> Result<Request, BuildRefused> {
        item_id(item)?;
        Ok(self
            .read_at(
                Route::LibraryItemThumbnail,
                key,
                &[],
                Query::new().text("id", item),
            )?
            .accepting("image/webp"))
    }

    /// `GET /api/library/items/stream-url?id=`: a six-hour link to play an
    /// audio or video item.
    ///
    /// # Errors
    ///
    /// As [`Client::library_item_delete`].
    pub fn library_item_stream_url(
        &self,
        key: &ApiKey,
        item: &str,
    ) -> Result<Request, BuildRefused> {
        item_id(item)?;
        self.read_at(
            Route::LibraryItemStreamUrl,
            key,
            &[],
            Query::new().text("id", item),
        )
    }

    /// `GET /api/library/items/stream?id=&token=`: play the item through
    /// its link, from `range` (`bytes=0-`) when given. No key goes with it.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadData`] for a link that is not the Library's
    /// stream.
    pub fn library_item_stream(
        &self,
        link: &SignedLink,
        range: Option<(u64, Option<u64>)>,
    ) -> Result<Request, BuildRefused> {
        let mut request = self.stream_request(Route::LibraryItemStream, link)?;
        if let Some((from, to)) = range {
            let to = to.map(|t| t.to_string()).unwrap_or_default();
            request
                .headers
                .push(("Range", format!("bytes={from}-{to}")));
        }
        Ok(request)
    }

    /// `HEAD /api/library/items/stream?id=&token=`: its size and type.
    ///
    /// # Errors
    ///
    /// As [`Client::library_item_stream`].
    pub fn library_item_stream_head(&self, link: &SignedLink) -> Result<Request, BuildRefused> {
        self.stream_request(Route::LibraryItemStreamHead, link)
    }

    fn stream_request(&self, route: Route, link: &SignedLink) -> Result<Request, BuildRefused> {
        if link.path() != "/api/library/items/stream" {
            return Err(BuildRefused::BadData("a link to another route"));
        }
        self.build_at(route, None, link.as_str().to_owned(), None)
    }

    /// `GET /api/library/locations`.
    ///
    /// # Errors
    ///
    /// As [`Client::library`].
    pub fn library_locations(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::LibraryLocations, key, &[], Query::new())
    }

    /// `POST /api/library/locations/move`: move one kind of file to
    /// another folder on Studio's computer, files and all, or back to the
    /// default with `None`. The installation's owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::library`], and [`BuildRefused::BadData`] for a key or
    /// path Studio refuses.
    pub fn library_location_move(
        &self,
        key: &ApiKey,
        location: &str,
        path: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        if location.is_empty()
            || location.len() > 32
            || path.is_some_and(|p| p.is_empty() || p.len() > 4096)
        {
            return Err(BuildRefused::BadData(
                "a storage key and a folder Studio takes",
            ));
        }
        let body = serde_json::json!({ "key": location, "path": path });
        self.send_json(Route::LibraryLocationMove, key, &[], &body)
    }

    /// `POST /api/library/locations/reveal`: open a storage folder in the
    /// file manager on Studio's own computer. The installation's owner
    /// only.
    ///
    /// # Errors
    ///
    /// As [`Client::library_location_move`].
    pub fn library_location_reveal(
        &self,
        key: &ApiKey,
        location: &str,
    ) -> Result<Request, BuildRefused> {
        if location.is_empty() || location.len() > 32 {
            return Err(BuildRefused::BadData("a storage key Studio takes"));
        }
        self.send_json(
            Route::LibraryLocationReveal,
            key,
            &[],
            &serde_json::json!({ "key": location }),
        )
    }

    /// `POST /api/library/uploads`: files into the Library, into `folder`
    /// when given.
    ///
    /// # Errors
    ///
    /// As [`Client::library`], and [`BuildRefused::BadData`] for no files
    /// or an empty one.
    pub fn library_upload(
        &self,
        key: &ApiKey,
        files: &[(&str, &[u8])],
        folder: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        if files.is_empty() || files.iter().any(|(_, bytes)| bytes.is_empty()) {
            return Err(BuildRefused::BadData("files that are not empty"));
        }
        let form = files
            .iter()
            .fold(Form::new(), |form, (name, bytes)| {
                form.file("files", name, bytes)
            })
            .opt("folderId", folder.map(str::to_owned))
            .finish();
        self.call(
            Route::LibraryUpload,
            Some(key),
            &[],
            Query::new(),
            Some(form),
        )
    }

    /// `GET /api/library/uploads/{upload_id}/file`.
    ///
    /// # Errors
    ///
    /// As [`Client::library`], and [`BuildRefused::BadPart`] for an id
    /// that cannot be a path part.
    pub fn library_upload_file(&self, key: &ApiKey, upload: &str) -> Result<Request, BuildRefused> {
        Ok(self
            .read_at(
                Route::LibraryUploadFile,
                key,
                &[("upload_id", upload)],
                Query::new(),
            )?
            .accepting("application/octet-stream"))
    }

    /// `PUT /api/library/uploads/{upload_id}/text`: save a note's text, as
    /// UTF-8.
    ///
    /// # Errors
    ///
    /// As [`Client::library_upload_file`], and [`BuildRefused::BadData`]
    /// for more than 5,000,000 characters.
    pub fn library_upload_text(
        &self,
        key: &ApiKey,
        upload: &str,
        text: &str,
    ) -> Result<Request, BuildRefused> {
        if text.chars().count() > NOTE_LIMIT_CHARS {
            return Err(BuildRefused::BadData(
                "a note of up to 5,000,000 characters",
            ));
        }
        let body = serde_json::json!({ "text": text, "encoding": "utf-8" });
        self.send_json(
            Route::LibraryUploadText,
            key,
            &[("upload_id", upload)],
            &body,
        )
    }
}
