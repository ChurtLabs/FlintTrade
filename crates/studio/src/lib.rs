//! FlintTrade's client for Unsloth Studio, which the user runs themselves.
//!
//! Unsloth Studio is FlintTrade's AI engine: chat, model loading and
//! training run in it. The user installs and runs Studio with its own
//! installer, on this computer or on another machine on a private network
//! such as Tailscale, makes an API key in Studio's own interface and gives
//! FlintTrade the address and the key. FlintTrade does not install, start,
//! stop or watch Studio. This crate holds what FlintTrade needs to talk to
//! it, with no input or output of its own:
//!
//! - [`address`]: Studio's address as the user types it, checked: plain
//!   `http` only to this computer and private ranges, `https` to any host,
//!   and nothing but a scheme, a host and a port.
//! - [`pin`]: the Unsloth commit the client's routes were written from.
//! - [`key`]: Studio's API keys, which never print and say which routes
//!   FlintTrade lets them reach.
//! - [`api`] and [`client`]: the wire types of the pinned routes and a typed
//!   client that builds each request and reads each answer, without sending
//!   anything itself.
//! - [`sse`]: the reader for Studio's streamed chat answers.
//! - [`progress`]: the reader for a training run's progress stream.
//! - [`error`]: Studio's three error bodies (FastAPI's `detail`, OpenAI's
//!   and Anthropic's envelopes) read as one, and what each means.
//! - [`keys`]: listing, narrowing and revoking keys, and checking what a
//!   key reaches (`GET /api/system` for the full key, `GET /version` for
//!   the order key).
//! - [`system`]: Studio's version and update check, and its readings of
//!   the computer: processor, memory, disk and graphics cards.
//! - [`decision`]: Unsloth's Decision API, `/v1/systemone`, and its
//!   settings: the decision model's requests, answers, readiness and every
//!   refusal sorted by what it means for the order path.
//!
//! - [`hub`]: the models on Studio's computer, their quants, downloads
//!   with their progress, deleting, and ModelScope through Studio.
//! - [`models`]: Studio's older model routes, chat templates and the fit
//!   check of a model on the graphics card.
//! - [`inference`]: text completion with log-probabilities, embeddings,
//!   token counts, the other chat forms, the model in memory, cancelling,
//!   the request history and what a key can reach of Studio's tools.
//! - [`engines`]: llama.cpp's updates and backend, and the optional
//!   serving engines.
//! - [`training`]: the checks before a training start, past runs with
//!   their metrics, resume, rename and delete, a run's preview link, and
//!   which calls change the models Studio holds in memory.
//! - [`datasets`]: uploaded, recipe-made and downloaded datasets, their
//!   format, splits and columns.
//! - [`export`]: exporting a checkpoint (merged, GGUF, LoRA), its status
//!   and log, and the checkpoints a run left.
//! - [`finetune`]: OpenAI's file and fine-tuning job forms, with a queue.
//! - [`recipes`]: data recipes, Studio's dataset generator: jobs, their
//!   rows and downloads, saved recipes and their seeds.
//! - [`rag`]: document search: knowledge bases, uploads and their indexing
//!   jobs, linked folders, search.
//! - [`research`]: deep research runs on a saved chat message.
//! - [`chats`]: saved chats, their messages, chat projects and settings.
//! - [`library`]: every file Studio holds, with folders and storage.
//! - [`prompts`]: saved prompts and agent skills.
//! - [`audio`]: speech to text and its saved transcripts, text to speech,
//!   audio runs, uploads, saved voices and kept clips.
//! - [`images`]: image models, generating, the queue, the gallery, masks
//!   and the prompt enhancer, presets, and image and video LoRA training
//!   with its datasets.
//! - [`video`]: video models, generating and its queue, OpenAI's video
//!   jobs, the gallery, restyling a clip, presets.
//! - [`settings`]: Studio's own settings, and which changes wait for the
//!   decision model's market-hours lock.
//! - [`providers`]: Studio's connections to outside AI providers, read and
//!   checked without a provider key.
//! - [`tools`]: the MCP servers Studio's chats call, whose headers are
//!   secrets, and importing from other AI apps.
//! - [`misc`]: scheduled tasks (read only), usage, the sandbox check,
//!   preview links, characters, computer use (narrowed only), the browser
//!   panel (public addresses only) and Studio's own pages.
//! - [`wire`]: what those share: forms, event streams, signed links.
//!
//! The desk brings the HTTP transport. Nothing here places, changes or
//! cancels an order: the decision model only answers questions about one.

pub mod address;
pub mod api;
pub mod audio;
pub mod chats;
pub mod client;
pub mod datasets;
pub mod decision;
pub mod engines;
pub mod error;
pub mod export;
pub mod finetune;
pub mod hub;
pub mod images;
pub mod inference;
pub mod key;
pub mod keys;
pub mod library;
pub mod misc;
pub mod models;
pub mod pin;
pub mod progress;
pub mod prompts;
pub mod providers;
pub mod rag;
pub mod recipes;
pub mod research;
pub mod settings;
pub mod sse;
pub mod system;
pub mod tools;
pub mod training;
pub mod video;
pub mod wire;
