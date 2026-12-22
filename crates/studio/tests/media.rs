//! Contract tests for the media routes (the sixth coverage PR): speech to
//! text and transcripts, audio runs, voices and clips, images, image and
//! video LoRA training, video and restyle, against fixtures written by hand
//! from the pinned Unsloth source (see `fixtures/README.md`).

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_studio::api::{ChatMessage, ChatRequest, LoadRequest, Role};
use flinttrade_studio::audio::{
    Analysis, AudioPage, AudioRun, AudioRunRequest, AudioSource, Catalog, Device, Flags, Gone,
    InputPurpose, InputTranscript, LineReader, OpenAiText, SignedUrl, SpeakOptions, SpeechRequest,
    SpokenReply, SttCapabilities, SttDownload, SttEngine, SttLoaded, SttModel, SttStatus,
    SttValidated, TextFormat, TranscribeOptions, Transcript, TranscriptEvent, TranscriptPage,
    Transcription, VoiceChange, Voices, WhisperUpdate, Workflow, YoutubeTranscript,
};
use flinttrade_studio::client::{BuildRefused, Client, Method, Request, Route, read};
use flinttrade_studio::hub::HfToken;
use flinttrade_studio::images::{
    AcceleratorFallback, ChatBackground, ChatImageSwap, Controlnets, DatasetExamples,
    DatasetImages, DiffusionDataset, DiffusionInfo, DiffusionLoras, DiffusionRun, DiffusionRuns,
    DiffusionStatus, DiffusionTraining, DownloadPlan, Embeddings, Exported, GenerateProgress,
    Generated, HelperStatus, ImageInfo, ImageLoad, ImagePage, ImagePresetParams, ImageRequest,
    LoadProgress, MediaStatus, OpenAiImageRequest, OpenAiImages, Preset, Presets, Queue, Unloaded,
    takes_the_graphics_card,
};
use flinttrade_studio::key::{Access, ApiKey};
use flinttrade_studio::training::changes_loaded_models;
use flinttrade_studio::video::{
    ExportFormat, FrameAt, RestyleFile, RestylePreview, RestyleProgress, RestyleSource,
    RestyleStatus, VideoJob, VideoJobDeleted, VideoJobRequest, VideoJobs, VideoLoad, VideoPage,
    VideoPresetParams, VideoQueue, VideoRequest, VideoStarted,
};
use flinttrade_studio::wire::SignedLink;
use serde_json::{Value, json};

const BASE: &str = "http://127.0.0.1:8888";
const CLIP: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90";
const JOB: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";

/// The routes the docs and the first five coverage PRs built.
const EARLIER: usize = 393;

/// This PR's routes.
const THIS_PR: std::ops::Range<usize> = EARLIER..EARLIER + 148;

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn client() -> Client {
    Client::new(flinttrade_studio::address::StudioAddress::parse(BASE).unwrap())
}

fn full_key() -> ApiKey {
    ApiKey::new("sk-unsloth-fullkey01".to_owned(), Access::Full).unwrap()
}

fn assistant_key() -> ApiKey {
    full_key().for_access(Access::Inference)
}

fn token() -> HfToken {
    HfToken::new("hf_secrettoken99".to_owned()).unwrap()
}

fn header<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn body(request: &Request) -> Value {
    serde_json::from_slice(request.body.as_deref().expect("a body")).expect("JSON")
}

fn body_text(request: &Request) -> String {
    String::from_utf8_lossy(request.body.as_deref().expect("a body")).into_owned()
}

fn path_of(request: &Request) -> &str {
    let path = request.url.strip_prefix(BASE).expect("under the address");
    path.split_once('?').map_or(path, |(p, _)| p)
}

fn query_of(request: &Request) -> &str {
    request.url.split_once('?').map_or("", |(_, q)| q)
}

/// Whether `path` is `template` with each `{name}` filled by something.
fn fills(template: &str, path: &str) -> bool {
    match template.find('{') {
        None => template == path,
        Some(open) => {
            let close = template[open..].find('}').expect("a closing brace") + open;
            let (head, rest) = (&template[..open], &template[close + 1..]);
            let Some(after) = path.strip_prefix(head) else {
                return false;
            };
            (1..=after.len()).any(|cut| after.is_char_boundary(cut) && fills(rest, &after[cut..]))
        }
    }
}

fn audio_link() -> SignedLink {
    read::<SignedUrl>(200, &fixture("audio_signed_url.json"))
        .unwrap()
        .link("/api/inference/audio/gallery/")
        .expect("a clip link")
}

fn link(path: &str) -> SignedLink {
    SignedLink::new(&format!("{path}?token=x.1766426400.4f1e9c0a7b2d"), path).unwrap()
}

fn chat() -> ChatRequest {
    ChatRequest {
        model: "unsloth/orpheus-3b-0.1-ft".to_owned(),
        messages: vec![ChatMessage {
            role: Role::User,
            content: "Market closes in ten minutes.".to_owned(),
        }],
        ..ChatRequest::default()
    }
}

fn dictation() -> TranscribeOptions {
    TranscribeOptions::dictation("small.en")
}

fn training() -> DiffusionTraining {
    DiffusionTraining {
        base_model: "Tongyi-MAI/Z-Image-Turbo".to_owned(),
        data_dir: "desk-shots".to_owned(),
        output_dir: "desk-style".to_owned(),
        model_family: None,
        instance_prompt: Some("TOK desk".to_owned()),
        resolution: 1024,
        train_steps: 500,
        lora_rank: 16,
        more: BTreeMap::new(),
    }
}

#[allow(clippy::too_many_lines)]
fn every_new_request() -> Vec<Request> {
    let c = client();
    let k = full_key();
    let model = SttModel::on_processor("small.en");
    let wav: &[u8] = b"RIFF\x24\x00\x00\x00WAVE";
    let input = AudioSource::Input("in_4c1d2e3f".to_owned());
    let names = BTreeMap::from([("S1".to_owned(), Some("Me".to_owned()))]);
    let image = ImageRequest::new("a calm trading desk at dawn");
    let frames: [(&str, &[u8]); 1] = [("f0.png", b"\x89PNG")];
    vec![
        // Speech to text and transcripts.
        c.stt_status(&k, None).unwrap(),
        c.stt_capabilities(&k, Some("small.en"), Some(SttEngine::Gguf))
            .unwrap(),
        c.stt_download(&k, &model, Some(&token())).unwrap(),
        c.stt_download_cancel(&k, &model).unwrap(),
        c.stt_load(&k, &model).unwrap(),
        c.stt_unload(&k, Some(SttEngine::Gguf), Some("small.en"), false)
            .unwrap(),
        c.stt_validate(&k, &SttModel::on_processor("openai/whisper-small"), None)
            .unwrap(),
        c.transcribe(&k, wav, &dictation()).unwrap(),
        c.transcribe_raw(&k, wav, &dictation()).unwrap(),
        c.transcribe_source(&k, &input, "small.en", &dictation(), Some("Note"))
            .unwrap(),
        c.transcriptions(&k, "note.wav", wav, &dictation(), TextFormat::VerboseJson)
            .unwrap(),
        c.translations(&k, "note.wav", wav, &dictation(), TextFormat::Json)
            .unwrap(),
        c.transcripts(&k, 50, None, false).unwrap(),
        c.transcripts_clear(&k).unwrap(),
        c.transcript(&k, JOB).unwrap(),
        c.transcript_update(&k, JOB, Some(true), Some(&names))
            .unwrap(),
        c.transcript_delete(&k, JOB).unwrap(),
        // Clips, uploads, voices and runs.
        c.audio_gallery(&k, 50, None, false).unwrap(),
        c.audio_gallery_clear(&k, Some(Workflow::Music)).unwrap(),
        c.audio_group_delete(&k, JOB).unwrap(),
        c.audio_clip_delete(&k, CLIP).unwrap(),
        c.audio_clip_update(
            &k,
            CLIP,
            Flags {
                pinned: Some(true),
                archived: None,
            },
        )
        .unwrap(),
        c.audio_clip_file(&k, CLIP).unwrap(),
        c.audio_clip_file_signed(&audio_link()).unwrap(),
        c.audio_clip_move(&k, CLIP, None).unwrap(),
        c.audio_clip_to_project(&k, CLIP, "p-journal").unwrap(),
        c.audio_clip_signed_url(&k, CLIP).unwrap(),
        c.audio_clip_source_file(&k, CLIP).unwrap(),
        c.audio_generate(&k, &chat(), &SpeakOptions::default())
            .unwrap(),
        c.audio_input_upload(&k, "note.wav", wav).unwrap(),
        c.audio_input_delete(&k, "in_4c1d2e3f").unwrap(),
        c.audio_input_file(&k, "in_4c1d2e3f").unwrap(),
        c.audio_input_transcribe(
            &k,
            &input,
            "small.en",
            &dictation(),
            InputPurpose::Reference,
        )
        .unwrap(),
        c.audio_run(&k, &AudioRunRequest::speak("Market closes in ten minutes."))
            .unwrap(),
        c.audio_speech(
            &k,
            &SpeechRequest {
                input: "Market closes in ten minutes.".to_owned(),
                ..SpeechRequest::default()
            },
        )
        .unwrap(),
        c.audio_analyze(&k, &input, Some("Stop at 96.")).unwrap(),
        c.audio_cancel(&k, "run-0001").unwrap(),
        c.audio_catalog(&k).unwrap(),
        c.audio_download_plan(
            &k,
            &LoadRequest {
                model_path: "audio-cpp/kokoro".to_owned(),
                ..LoadRequest::default()
            },
        )
        .unwrap(),
        c.audio_voices(&k).unwrap(),
        c.audio_voice_create(&k, &input, "Desk", None).unwrap(),
        c.audio_voice_delete(&k, "v_desk").unwrap(),
        c.audio_voice_update(
            &k,
            "v_desk",
            &VoiceChange {
                name: Some("Desk 2".to_owned()),
                ..VoiceChange::default()
            },
        )
        .unwrap(),
        c.audio_voice_file(&k, "v_desk").unwrap(),
        c.whisper_update_status(&k, false).unwrap(),
        c.youtube_transcript(&k, "https://www.youtube.com/watch?v=dQw4w9WgXcQ", &["en"])
            .unwrap(),
        // Images.
        c.image_batch_race(&k, 5).unwrap(),
        c.image_download_plan(
            &k,
            &ImageLoad {
                model_path: "unsloth/Z-Image-Turbo-GGUF".to_owned(),
                ..ImageLoad::default()
            },
        )
        .unwrap(),
        c.image_gallery(&k, 50, 0, false).unwrap(),
        c.image_gallery_clear(&k).unwrap(),
        c.image_delete(&k, "img_5e1f").unwrap(),
        c.image_update(&k, "img_5e1f", Flags::default()).unwrap(),
        c.image_file(&k, "img_5e1f", Some(256)).unwrap(),
        c.image_file_signed(&link("/api/inference/images/gallery/img_5e1f/file-signed"))
            .unwrap(),
        c.image_move(&k, "img_5e1f", Some("img_4d0e")).unwrap(),
        c.image_to_project(&k, "img_5e1f", "p-journal").unwrap(),
        c.image_signed_url(&k, "img_5e1f").unwrap(),
        c.image_generate(&k, &image).unwrap(),
        c.image_generate_progress(&k, false).unwrap(),
        c.image_generate_cancel(&k).unwrap(),
        c.image_generations(&k, &OpenAiImageRequest::base64("a desk"), None)
            .unwrap(),
        c.image_info(&k).unwrap(),
        c.image_load(
            &k,
            &ImageLoad {
                model_path: "unsloth/Z-Image-Turbo-GGUF".to_owned(),
                ..ImageLoad::default()
            },
            None,
        )
        .unwrap(),
        c.image_load_progress(&k).unwrap(),
        c.prompt_enhancer_cancel(&k, None).unwrap(),
        c.prompt_enhancer_download(&k, Some("flux"), None).unwrap(),
        c.prompt_enhancer_preview(&k, "a desk", None).unwrap(),
        c.prompt_enhancer_release(&k).unwrap(),
        c.prompt_enhancer_status(&k, None).unwrap(),
        c.prompt_enhancer_warm(&k).unwrap(),
        c.image_queue_clear(&k).unwrap(),
        c.image_queue(&k).unwrap(),
        c.image_enqueue(&k, &image).unwrap(),
        c.image_queue_cancel(&k, "q1").unwrap(),
        c.image_queue_move(&k, "q1", 0).unwrap(),
        c.image_segment(&k, "data:image/png;base64,iVBORw0KGgo=", "the chart", 0.5)
            .unwrap(),
        c.segmenter_cancel(&k).unwrap(),
        c.segmenter_download(&k, None).unwrap(),
        c.segmenter_release(&k).unwrap(),
        c.segmenter_status(&k).unwrap(),
        c.image_status(&k).unwrap(),
        c.image_unload(&k, None).unwrap(),
        c.search_images(&k, &["a candlestick chart"]).unwrap(),
        c.search_image(&k, "s1").unwrap(),
        c.diffusion_controlnets(&k, None).unwrap(),
        c.diffusion_embeddings(&k, None).unwrap(),
        c.diffusion_loras(&k, Some("z-image")).unwrap(),
        c.chat_background_image(&k).unwrap(),
        c.chat_background_image_save(&k, b"\x89PNG").unwrap(),
        c.chat_image_swap(&k).unwrap(),
        c.chat_image_swap_save(&k, false).unwrap(),
        c.accelerator_fallback_clear(&k).unwrap(),
        c.accelerator_fallback(&k).unwrap(),
        c.image_presets(&k).unwrap(),
        c.image_presets_save(&k, "Default", &ImagePresetParams::default())
            .unwrap(),
        c.image_preset_save(
            &k,
            &Preset {
                name: "Wide".to_owned(),
                params: ImagePresetParams::default(),
            },
        )
        .unwrap(),
        // Image and video LoRA training.
        c.diffusion_dataset_upload(&k, "desk-shots", &[("desk-01.png", b"\x89PNG")], false)
            .unwrap(),
        c.diffusion_dataset_examples(&k).unwrap(),
        c.diffusion_dataset_import(&k, "tarot", None).unwrap(),
        c.diffusion_caption(&k, "desk-shots", "desk-01.png", "a desk")
            .unwrap(),
        c.diffusion_image_delete(&k, "desk-shots", "desk-01.png")
            .unwrap(),
        c.diffusion_image(&k, "desk-shots", "desk-01.png", Some(256))
            .unwrap(),
        c.diffusion_images(&k, "desk-shots").unwrap(),
        c.diffusion_train_info(&k).unwrap(),
        c.diffusion_runs(&k, 20).unwrap(),
        c.diffusion_run(&k, JOB).unwrap(),
        c.diffusion_run_sample(&k, JOB, "samples/step-100.png")
            .unwrap(),
        c.diffusion_train_start(&k, &training(), None).unwrap(),
        c.diffusion_train_status(&k).unwrap(),
        c.diffusion_train_stop(&k, true).unwrap(),
        c.export_diffusion_lora(&k, "desk-style", "exports/desk-style")
            .unwrap(),
        // Video.
        c.video_download_plan(
            &k,
            &VideoLoad {
                model_path: "Lightricks/LTX-Video".to_owned(),
                ..VideoLoad::default()
            },
        )
        .unwrap(),
        c.video_guidance_race(&k, 3).unwrap(),
        c.video_gallery(&k, 20, 0, false).unwrap(),
        c.video_gallery_clear(&k).unwrap(),
        c.video_delete(&k, "vid_77").unwrap(),
        c.video_update(&k, "vid_77", Flags::default()).unwrap(),
        c.video_audio_input(&k, "vid_77", 0.0, Some(2.0)).unwrap(),
        c.video_export(&k, "vid_77", ExportFormat::Gif).unwrap(),
        c.video_file(&k, "vid_77").unwrap(),
        c.video_file_signed(
            &link("/api/inference/video/gallery/vid_77/file-signed"),
            Some((0, None)),
        )
        .unwrap(),
        c.video_frame(&k, "vid_77", FrameAt::Last, Some(512))
            .unwrap(),
        c.video_move(&k, "vid_77", None).unwrap(),
        c.video_to_project(&k, "vid_77", "p-journal").unwrap(),
        c.video_signed_url(&k, "vid_77", Some(3600)).unwrap(),
        c.video_generate(&k, &VideoRequest::new("candles forming a range"), None)
            .unwrap(),
        c.video_generate_progress(&k, Some("vid_78"), false)
            .unwrap(),
        c.video_generate_cancel(&k, None).unwrap(),
        c.video_load(
            &k,
            &VideoLoad {
                model_path: "Lightricks/LTX-Video".to_owned(),
                ..VideoLoad::default()
            },
            None,
        )
        .unwrap(),
        c.video_load_progress(&k).unwrap(),
        c.video_queue(&k).unwrap(),
        c.restyle(
            &k,
            RestyleSource::Clip("in.mp4", b"\x00\x00\x00\x18ftyp"),
            "oil paint",
            None,
        )
        .unwrap(),
        c.restyle_cancel(&k).unwrap(),
        c.restyle_preview(&k, RestyleSource::Frames(&frames))
            .unwrap(),
        c.restyle_progress(&k).unwrap(),
        c.restyle_status(&k).unwrap(),
        c.restyle_unload(&k).unwrap(),
        c.restyle_media(&k, "rs_1", RestyleFile::Output).unwrap(),
        c.video_status(&k).unwrap(),
        c.video_unload(&k, Some("ld-2")).unwrap(),
        c.video_jobs(&k, 20, None, true).unwrap(),
        c.video_job_create(
            &k,
            &VideoJobRequest {
                prompt: "candles forming a range".to_owned(),
                ..VideoJobRequest::default()
            },
            None,
        )
        .unwrap(),
        c.video_job_delete(&k, "video_9a8b").unwrap(),
        c.video_job(&k, "video_9a8b").unwrap(),
        c.video_job_content(&k, "video_9a8b").unwrap(),
        c.video_presets(&k).unwrap(),
        c.video_presets_save(&k, "Default", &VideoPresetParams::default())
            .unwrap(),
        c.video_preset_save(
            &k,
            &Preset {
                name: "Short".to_owned(),
                params: VideoPresetParams::default(),
            },
        )
        .unwrap(),
    ]
}

#[test]
fn every_new_route_has_a_method_that_builds_its_method_and_path() {
    let requests = every_new_request();
    let built: BTreeSet<String> = requests.iter().map(|r| format!("{:?}", r.route)).collect();
    let wanted: BTreeSet<String> = Route::ALL[THIS_PR]
        .iter()
        .map(|r| format!("{r:?}"))
        .collect();
    assert_eq!(built, wanted);
    assert_eq!(wanted.len(), 148);
    assert_eq!(Route::ALL.len(), EARLIER + 148);
    for request in &requests {
        let route = request.route;
        assert_eq!(request.method, route.method(), "{route:?}");
        assert!(
            fills(route.path(), path_of(request)),
            "{route:?}: {}",
            request.url
        );
        // The full key goes where the route takes one; a signed link takes
        // none. No secret is printed, and no key or Hugging Face token is
        // ever in the address.
        let bearer = header(request, "Authorization");
        if route.needs().is_some() {
            assert_eq!(bearer, Some("Bearer sk-unsloth-fullkey01"), "{route:?}");
        } else {
            assert_eq!(bearer, None, "{route:?}");
            assert!(query_of(request).contains("token="), "{route:?}");
        }
        let shown = format!("{request:?}");
        for secret in ["sk-unsloth", "hf_secret", "4f1e9c0a7b2d", "6f2c9b"] {
            assert!(!shown.contains(secret), "{route:?}: {shown}");
        }
        for secret in ["sk-unsloth", "hf_secret"] {
            assert!(!request.url.contains(secret), "{route:?}");
        }
    }
}

#[test]
fn media_takes_the_full_key_never_the_order_key() {
    let c = client();
    let a = assistant_key();
    for &route in &Route::ALL[THIS_PR] {
        match route.needs() {
            Some(access) => assert_eq!(access, Access::Full, "{route:?}"),
            None => assert!(
                matches!(
                    route,
                    Route::AudioClipFileSigned | Route::ImageFileSigned | Route::VideoFileSigned
                ),
                "{route:?}"
            ),
        }
    }
    assert!(matches!(
        c.transcribe_raw(&a, b"RIFF", &dictation()),
        Err(BuildRefused::KeyTooNarrow {
            route: Route::TranscribeRaw
        })
    ));
    assert!(matches!(
        c.stt_status(&a, None),
        Err(BuildRefused::KeyTooNarrow { .. })
    ));
    assert!(matches!(
        c.image_status(&a),
        Err(BuildRefused::KeyTooNarrow { .. })
    ));
    assert!(matches!(
        c.video_status(&a),
        Err(BuildRefused::KeyTooNarrow { .. })
    ));
}

#[test]
fn studios_v1_media_paths_are_not_built_twice() {
    // /v1/audio, /v1/images and /v1/videos are the same handlers as the
    // /api/inference paths; routes.json lists them as aliases.
    for route in &Route::ALL[THIS_PR] {
        assert!(
            route.path().starts_with("/api/"),
            "{route:?} {}",
            route.path()
        );
    }
}

#[test]
fn a_dictated_note_goes_as_raw_bytes_on_the_processor() {
    let wav = b"RIFF\x24\x00\x00\x00WAVEfmt ";
    let request = client()
        .transcribe_raw(&full_key(), wav, &dictation())
        .unwrap();
    assert_eq!(path_of(&request), "/api/inference/audio/transcribe/raw");
    assert_eq!(query_of(&request), "model=small.en&fast=true&device=cpu");
    assert_eq!(
        header(&request, "Content-Type"),
        Some("application/octet-stream")
    );
    assert_eq!(request.body.as_deref(), Some(&wav[..]));
    let answer: Transcription = read(200, &fixture("transcription.json")).unwrap();
    assert!(answer.text.starts_with("Bought two lots"));
    assert_eq!(answer.model, "small.en");

    // Streamed, it is saved as a transcript and read as JSON lines.
    let stream = client()
        .transcribe_raw_stream(&full_key(), wav, &dictation(), "Note 22 Dec")
        .unwrap();
    assert_eq!(
        query_of(&stream),
        "model=small.en&fast=true&device=cpu&stream=true&title=Note%2022%20Dec"
    );
    assert_eq!(header(&stream, "Accept"), Some("application/x-ndjson"));
    let mut reader = LineReader::new();
    let events = reader.feed(&fixture("transcript_stream.ndjson")).unwrap();
    assert_eq!(events.len(), 5);
    assert!(matches!(events[2], TranscriptEvent::Heartbeat));
    match &events[4] {
        TranscriptEvent::Complete { text, record, .. } => {
            assert_eq!(text, "Took the breakout, exited at target.");
            assert_eq!(
                record.as_ref().unwrap().id,
                "9b2e4c7d1a3f4e5b8c6d0e1f2a3b4c5d"
            );
        }
        other => panic!("{other:?}"),
    }
    let odd = LineReader::new().feed(b"{\"type\":\"newer\"}\n").unwrap();
    assert_eq!(odd, vec![TranscriptEvent::Unknown]);
}

#[test]
fn recordings_and_contexts_studio_refuses_are_caught_first() {
    let c = client();
    let k = full_key();
    assert!(matches!(
        c.transcribe_raw(&k, b"", &dictation()),
        Err(BuildRefused::BadMedia(_))
    ));
    let too_big = vec![0_u8; flinttrade_studio::audio::RAW_AUDIO_LIMIT + 1];
    assert!(matches!(
        c.transcribe(&k, &too_big, &dictation()),
        Err(BuildRefused::BadMedia(_))
    ));
    let mut odd = dictation();
    odd.context_length = 1000;
    assert!(matches!(
        c.transcribe_raw(&k, b"RIFF", &odd),
        Err(BuildRefused::BadMedia(_))
    ));
    let mut model = SttModel::on_processor("Qwen/Qwen3-ASR-1.7B-GGUF");
    model.context_length = 2048;
    assert!(c.stt_load(&k, &model).is_ok());
    model.context_length = 2000;
    assert!(c.stt_load(&k, &model).is_err());
    // Audio is named by an id Studio takes.
    assert_eq!(c.audio_clip_file(&k, "../etc"), Err(BuildRefused::BadPart));
    assert_eq!(
        c.audio_analyze(&k, &AudioSource::Clip("a b".to_owned()), None),
        Err(BuildRefused::BadPart)
    );
    assert!(matches!(
        c.audio_cancel(&k, "short"),
        Err(BuildRefused::BadMedia(_))
    ));
    assert!(matches!(
        c.audio_voice_create(&k, &AudioSource::Voice("v_desk".to_owned()), "Desk", None),
        Err(BuildRefused::BadMedia(_))
    ));
    assert!(matches!(
        c.transcript_update(&k, JOB, None, None),
        Err(BuildRefused::BadMedia(_))
    ));
    assert!(matches!(
        c.translations(&k, "a.wav", b"RIFF", &dictation(), TextFormat::DiarizedJson),
        Err(BuildRefused::BadMedia(_))
    ));
}

#[test]
fn audio_runs_studio_would_refuse_are_caught_first() {
    let c = client();
    let k = full_key();
    let mut no_text = AudioRunRequest::speak("x");
    no_text.text = None;
    assert!(matches!(
        c.audio_run(&k, &no_text),
        Err(BuildRefused::BadMedia("text is required."))
    ));
    let mut music = AudioRunRequest::speak("a calm theme");
    music.workflow = Workflow::Music;
    assert!(c.audio_run(&k, &music).is_err());
    music.mode = Some("song".to_owned());
    assert!(c.audio_run(&k, &music).is_ok());
    let mut file_option = AudioRunRequest::speak("x");
    file_option
        .options
        .insert("ref_path".to_owned(), json!("/etc/passwd"));
    assert!(c.audio_run(&k, &file_option).is_err());
    let mut convert = AudioRunRequest::speak("x");
    convert.workflow = Workflow::Convert;
    assert!(c.audio_run(&k, &convert).is_err());
    convert.text = None;
    convert.inputs.insert(
        "source".to_owned(),
        AudioSource::Input("in_4c1d2e3f".to_owned()),
    );
    let request = c.audio_run(&k, &convert).unwrap();
    assert_eq!(
        body(&request),
        json!({"workflow": "convert", "inputs": {"source": {"input_id": "in_4c1d2e3f"}},
               "variations": 1})
    );
}

#[test]
fn speaking_a_chat_keeps_studios_tools_off() {
    let request = client()
        .audio_generate(
            &full_key(),
            &chat(),
            &SpeakOptions {
                voice_id: Some("v_desk".to_owned()),
                voice: None,
                persist: false,
            },
        )
        .unwrap();
    let sent = body(&request);
    assert_eq!(sent["enable_tools"], json!(false));
    assert_eq!(sent["voice_id"], json!("v_desk"));
    assert_eq!(sent["persist"], json!(false));
    let mut streamed = chat();
    streamed.stream = true;
    assert_eq!(
        client().audio_generate(&full_key(), &streamed, &SpeakOptions::default()),
        Err(BuildRefused::StreamFlagMismatch)
    );
    let reply: SpokenReply = read(200, &fixture("spoken_reply.json")).unwrap();
    assert_eq!(reply.audio.sample_rate, 16000);
    assert_eq!(reply.audio.format.as_deref(), Some("wav"));
}

#[test]
fn outside_connections_and_tokens_in_a_body_are_never_sent() {
    let c = client();
    let k = full_key();
    let mut image = ImageRequest::new("a desk");
    image
        .more
        .insert("provider_id".to_owned(), json!("openai-1"));
    assert_eq!(c.image_generate(&k, &image), Err(BuildRefused::NotSent));
    assert_eq!(c.image_enqueue(&k, &image), Err(BuildRefused::NotSent));
    let mut load = ImageLoad {
        model_path: "unsloth/Z-Image-Turbo-GGUF".to_owned(),
        ..ImageLoad::default()
    };
    load.more.insert("hf_token".to_owned(), json!("hf_x"));
    assert_eq!(c.image_load(&k, &load, None), Err(BuildRefused::NotSent));
    let mut video = VideoRequest::new("candles");
    video
        .more
        .insert("encrypted_api_key".to_owned(), json!("x"));
    assert_eq!(
        c.video_generate(&k, &video, None),
        Err(BuildRefused::NotSent)
    );
    let mut train = training();
    train.more.insert("hf_token".to_owned(), json!("hf_x"));
    assert_eq!(
        c.diffusion_train_start(&k, &train, None),
        Err(BuildRefused::NotSent)
    );
    // The speech request has no field for an outside connection at all.
    let speech = SpeechRequest {
        input: "x".to_owned(),
        ..SpeechRequest::default()
    };
    let sent = body(&c.audio_speech(&k, &speech).unwrap());
    assert_eq!(sent, json!({"input": "x"}));
}

#[test]
fn a_hugging_face_token_goes_where_each_route_reads_it_and_is_never_printed() {
    let c = client();
    let k = full_key();
    let download = c
        .stt_download(
            &k,
            &SttModel::on_processor("openai/whisper-small"),
            Some(&token()),
        )
        .unwrap();
    assert_eq!(
        header(&download, "X-Unsloth-HF-Token"),
        Some("hf_secrettoken99")
    );
    assert!(!body_text(&download).contains("hf_secret"));
    let generations = c
        .image_generations(&k, &OpenAiImageRequest::base64("a desk"), Some(&token()))
        .unwrap();
    assert_eq!(
        header(&generations, "X-Unsloth-HF-Token"),
        Some("hf_secrettoken99")
    );
    // The image load and the LoRA start read it only from the body.
    let load = c
        .image_load(
            &k,
            &ImageLoad {
                model_path: "black-forest-labs/FLUX.1-dev".to_owned(),
                ..ImageLoad::default()
            },
            Some(&token()),
        )
        .unwrap();
    assert_eq!(body(&load)["hf_token"], json!("hf_secrettoken99"));
    assert_eq!(header(&load, "X-Unsloth-HF-Token"), None);
    let start = c
        .diffusion_train_start(&k, &training(), Some(&token()))
        .unwrap();
    assert_eq!(body(&start)["hf_token"], json!("hf_secrettoken99"));
    for request in [download, generations, load, start] {
        assert!(!format!("{request:?}").contains("hf_secret"));
    }
}

#[test]
fn signed_links_open_only_their_own_file_and_carry_no_key() {
    let c = client();
    let link = audio_link();
    assert!(!format!("{link:?}").contains("6f2c9b"));
    let request = c.audio_clip_file_signed(&link).unwrap();
    assert_eq!(header(&request, "Authorization"), None);
    assert_eq!(
        path_of(&request),
        format!("/api/inference/audio/gallery/{CLIP}/file-signed")
    );
    // A link to another kind of file, or past the file, is refused.
    let other = link_to("/api/inference/images/gallery/img_5e1f/file-signed");
    assert!(matches!(
        c.audio_clip_file_signed(&other),
        Err(BuildRefused::BadMedia(_))
    ));
    assert!(matches!(
        c.video_file_signed(&other, None),
        Err(BuildRefused::BadMedia(_))
    ));
    let nested = link_to("/api/inference/images/gallery/a/b/file-signed");
    assert!(matches!(
        c.image_file_signed(&nested),
        Err(BuildRefused::BadMedia(_))
    ));
    // A signed-url answer for another route gives no link.
    let wrong = SignedUrl {
        url: "/api/inference/audio/gallery/x/file?token=1".to_owned(),
    };
    assert!(wrong.link("/api/inference/audio/gallery/").is_none());
    let video = c
        .video_file_signed(
            &link_to("/api/inference/video/gallery/vid_77/file-signed"),
            Some((1024, Some(2047))),
        )
        .unwrap();
    assert_eq!(header(&video, "Range"), Some("bytes=1024-2047"));
}

fn link_to(path: &str) -> SignedLink {
    SignedLink::new(&format!("{path}?token=t.1.s"), "/api/inference/").unwrap()
}

#[test]
fn dataset_files_stay_inside_their_folder() {
    let c = client();
    let k = full_key();
    for bad in ["..", "a/b", "a\\b", ""] {
        assert_eq!(
            c.diffusion_image(&k, "desk-shots", bad, None),
            Err(BuildRefused::BadPart),
            "{bad}"
        );
        assert_eq!(
            c.diffusion_images(&k, bad),
            Err(BuildRefused::BadPart),
            "{bad}"
        );
    }
    let upload = c
        .diffusion_dataset_upload(&k, "desk-shots", &[("../x.png", b"\x89PNG")], true)
        .unwrap();
    let text = body_text(&upload);
    assert!(text.contains("filename=\"x.png\""));
    assert!(text.contains("name=\"create_only\"\r\n\r\ntrue"));
    assert!(matches!(
        c.diffusion_dataset_upload(&k, "desk-shots", &[], false),
        Err(BuildRefused::BadMedia(_))
    ));
}

#[test]
fn pictures_clips_and_runs_studio_would_refuse_are_caught_first() {
    let c = client();
    let k = full_key();
    let mut image = ImageRequest::new("a desk");
    image.width = 1000;
    assert!(matches!(
        c.image_generate(&k, &image),
        Err(BuildRefused::BadMedia(_))
    ));
    let mut clip = VideoRequest::new("candles");
    clip.fps = Some(240);
    assert!(matches!(
        c.video_generate(&k, &clip, None),
        Err(BuildRefused::BadMedia(_))
    ));
    let mut train = training();
    train.lora_rank = 0;
    assert!(matches!(
        c.diffusion_train_start(&k, &train, None),
        Err(BuildRefused::BadTraining(_))
    ));
    assert!(c.video_signed_url(&k, "vid_77", Some(30)).is_err());
    assert!(
        c.video_frame(&k, "vid_77", FrameAt::First, Some(8))
            .is_err()
    );
    assert!(c.video_audio_input(&k, "vid_77", 2.0, Some(1.0)).is_err());
    assert!(c.search_images(&k, &[]).is_err());
    assert!(c.image_segment(&k, "data:", "x", 1.5).is_err());
    let frames: Vec<(&str, &[u8])> = (0..122).map(|_| ("f.png", &b"x"[..])).collect();
    assert!(matches!(
        c.restyle_preview(&k, RestyleSource::Frames(&frames)),
        Err(BuildRefused::BadMedia(_))
    ));
    assert!(
        c.restyle(&k, RestyleSource::Clip("a.mp4", b"x"), " ", None)
            .is_err()
    );
    let wide = ImagePresetParams {
        width: 1000,
        ..ImagePresetParams::default()
    };
    assert!(c.image_presets_save(&k, "Default", &wide).is_err());
    assert!(
        c.image_presets_save(&k, "", &ImagePresetParams::default())
            .is_err()
    );
    assert_eq!(
        c.video_generate_cancel(&k, Some(" ")),
        Err(BuildRefused::BadPart)
    );
}

#[test]
fn requests_are_shaped_as_studio_reads_them() {
    let c = client();
    let k = full_key();
    let unload = c
        .stt_unload(&k, Some(SttEngine::Gguf), Some("small.en"), false)
        .unwrap();
    assert_eq!(query_of(&unload), "engine=gguf&model=small.en&wait=false");
    assert!(unload.body.is_none());
    let load = c.stt_load(&k, &SttModel::on_processor("small.en")).unwrap();
    assert_eq!(body(&load), json!({"model": "small.en", "device": "cpu"}));
    let clip = c
        .audio_input_transcribe(
            &k,
            &AudioSource::Clip(CLIP.to_owned()),
            "small.en",
            &dictation(),
            InputPurpose::Convert,
        )
        .unwrap();
    assert_eq!(
        path_of(&clip),
        "/api/inference/audio/inputs/source/transcribe"
    );
    assert_eq!(query_of(&clip), format!("clip_id={CLIP}"));
    assert_eq!(
        body(&clip),
        json!({"model": "small.en", "purpose": "convert", "device": "cpu"})
    );
    let source = c
        .transcribe_source(
            &k,
            &AudioSource::Input("in_4c1d2e3f".to_owned()),
            "small.en",
            &dictation(),
            None,
        )
        .unwrap();
    assert_eq!(
        body(&source),
        json!({"source": {"input_id": "in_4c1d2e3f"}, "model": "small.en",
               "timestamps": false, "device": "cpu"})
    );
    let form = c
        .transcriptions(&k, "note.wav", b"RIFF", &dictation(), TextFormat::Text)
        .unwrap();
    assert_eq!(header(&form, "Accept"), Some("text/plain"));
    assert!(body_text(&form).contains("name=\"response_format\"\r\n\r\ntext"));
    let page = read::<AudioPage>(200, &fixture("audio_gallery.json")).unwrap();
    let next = c
        .audio_gallery(&k, 50, page.next().as_ref(), false)
        .unwrap();
    assert_eq!(
        query_of(&next),
        format!("limit=50&before_mtime=1766383270.5&before_id={CLIP}")
    );
    let gallery = c.image_gallery(&k, 30, 60, true).unwrap();
    assert_eq!(query_of(&gallery), "limit=30&offset=60&archived=true");
    let frame = c
        .video_frame(&k, "vid_77", FrameAt::Seconds(1.5), None)
        .unwrap();
    assert_eq!(query_of(&frame), "at=1.5");
    let export = c.video_export(&k, "vid_77", ExportFormat::Webm).unwrap();
    assert_eq!(query_of(&export), "format=webm");
    assert_eq!(header(&export, "Accept"), Some("video/webm"));
    let media = c.restyle_media(&k, "rs_1", RestyleFile::Control).unwrap();
    assert_eq!(
        path_of(&media),
        "/api/inference/video/restyle/rs_1/control.mp4"
    );
    let cancel = c.video_generate_cancel(&k, Some("vid_78")).unwrap();
    assert_eq!(body(&cancel), json!({"video_id": "vid_78"}));
    let restyle = c
        .restyle(
            &k,
            RestyleSource::Clip("in.mp4", b"mp4"),
            "oil paint",
            Some(7),
        )
        .unwrap();
    let text = body_text(&restyle);
    assert!(text.contains("name=\"prompt\"\r\n\r\noil paint"));
    assert!(text.contains("name=\"video\"; filename=\"in.mp4\""));
    assert!(text.contains("name=\"seed\"\r\n\r\n7"));
    let presets = c
        .image_presets_save(&k, "Default", &ImagePresetParams::default())
        .unwrap();
    assert_eq!(
        body(&presets),
        json!({"activePreset": "Default", "currentParams": {"negativePrompt": "", "width": 1024,
               "height": 1024, "steps": 9, "guidance": 0.0, "batchSize": 1, "runs": 1}})
    );
    let background = c.chat_background_image_save(&k, b"\x89PNG").unwrap();
    assert_eq!(
        header(&background, "Content-Type"),
        Some("application/octet-stream")
    );
}

#[test]
fn every_media_answer_reads() {
    let status: SttStatus = read(200, &fixture("stt_status.json")).unwrap();
    assert_eq!(status.loaded(), Some((SttEngine::Gguf, "small.en")));
    assert_eq!(status.downloaded().len(), 2);
    let caps: SttCapabilities = read(200, &fixture("stt_capabilities.json")).unwrap();
    assert_eq!(caps.timestamps, "on_request");
    let loaded: SttLoaded = read(200, &fixture("stt_loaded.json")).unwrap();
    assert_eq!(loaded.device.as_deref(), Some(Device::Cpu.as_str()));
    let unloaded: SttLoaded = read(200, &fixture("stt_unloaded.json")).unwrap();
    assert_eq!(unloaded.released, Some(true));
    let download: SttDownload = read(200, &fixture("stt_download.json")).unwrap();
    assert_eq!(download.download_id.as_deref(), Some("dl-7f3c2a9e"));
    assert!(download.progress.contains_key("bytes_total"));
    let valid: SttValidated = read(200, &fixture("stt_validated.json")).unwrap();
    assert_eq!(valid.repo, "openai/whisper-small");
    let page: TranscriptPage = read(200, &fixture("transcripts.json")).unwrap();
    assert!(page.next_cursor.is_some());
    let one: Transcript = read(200, &fixture("transcript.json")).unwrap();
    assert_eq!(one.segments.len(), 2);
    let clips: AudioPage = read(200, &fixture("audio_gallery.json")).unwrap();
    assert!(clips.audio[0].pinned);
    let input: flinttrade_studio::audio::AudioInput =
        read(201, &fixture("audio_input.json")).unwrap();
    assert_eq!(input.channels, 1);
    let said: InputTranscript = read(200, &fixture("input_transcript.json")).unwrap();
    assert_eq!(said.text, "Stop at 96.");
    let voices: Voices = read(200, &fixture("voices.json")).unwrap();
    assert_eq!(voices.voices[0].name, "Desk");
    let run: AudioRun = read(200, &fixture("audio_run.json")).unwrap();
    assert_eq!(run.ignored_options, ["temperature"]);
    let analysis: Analysis = read(200, &fixture("audio_analysis.json")).unwrap();
    assert_eq!(analysis.clipped_samples, 0);
    let catalog: Catalog = read(200, &fixture("audio_catalog.json")).unwrap();
    assert_eq!(catalog.models[0].task, "tts");
    let verbose: OpenAiText = read(200, &fixture("openai_transcription.json")).unwrap();
    assert_eq!(verbose.task.as_deref(), Some("transcribe"));
    let whisper: WhisperUpdate = read(200, &fixture("whisper_update.json")).unwrap();
    assert!(!whisper.update_available);
    let youtube: YoutubeTranscript = read(200, &fixture("youtube_transcript.json")).unwrap();
    assert_eq!(youtube.length_seconds, 612);
    let gone: Gone = read(200, br#"{"removed": true}"#).unwrap();
    assert!(gone.deleted);

    let image: MediaStatus = read(200, &fixture("image_status.json")).unwrap();
    assert!(image.loaded);
    let progress: LoadProgress = read(200, &fixture("image_load_progress.json")).unwrap();
    assert_eq!(progress.bytes_total, Some(4_294_967_296));
    let plan: DownloadPlan = read(200, &fixture("download_plan.json")).unwrap();
    assert_eq!(plan.entries.len(), 1);
    let made: Generated = read(200, &fixture("image_generated.json")).unwrap();
    assert_eq!(made.images[0].seed, 1234);
    let gallery: ImagePage = read(200, &fixture("image_gallery.json")).unwrap();
    assert!(!gallery.has_more);
    let running: GenerateProgress = read(200, &fixture("generate_progress.json")).unwrap();
    assert_eq!(running.total_steps, 9);
    let openai: OpenAiImages = read(200, &fixture("openai_images.json")).unwrap();
    assert!(openai.data[0].b64_json.is_some());
    let info: ImageInfo = read(200, &fixture("image_info.json")).unwrap();
    assert_eq!(info.families[0].estimated_resident_gb["low_vram"], 6.1);
    let queue: Queue = read(200, &fixture("image_queue.json")).unwrap();
    assert_eq!(queue.jobs[0].status, "queued");
    let helper: HelperStatus = read(200, &fixture("helper_status.json")).unwrap();
    assert_eq!(helper.downloaded, Some(false));
    let loras: DiffusionLoras = read(200, &fixture("diffusion_loras.json")).unwrap();
    assert_eq!(loras.loras[0].id, "desk-style");
    let nets: Controlnets = read(200, &fixture("diffusion_controlnets.json")).unwrap();
    assert_eq!(nets.controlnets[0].control_types.len(), 2);
    let words: Embeddings = read(200, &fixture("diffusion_embeddings.json")).unwrap();
    assert_eq!(words.embeddings[0].id, "deskmood");
    let background: ChatBackground = read(200, &fixture("chat_background.json")).unwrap();
    assert!(background.saved);
    let swap: ChatImageSwap = read(200, &fixture("chat_image_swap.json")).unwrap();
    assert!(!swap.enabled);
    let fallback: AcceleratorFallback = read(200, &fixture("accelerator_fallback.json")).unwrap();
    assert!(fallback.enabled);
    let presets: Presets<ImagePresetParams> = read(200, &fixture("image_presets.json")).unwrap();
    assert_eq!(presets.custom_presets[0].params.width, 1344);
    let unload: Unloaded = read(200, &fixture("media_unloaded.json")).unwrap();
    assert_eq!(unload.outcome.as_deref(), Some("cancelled"));
    let training: DiffusionStatus = read(200, &fixture("diffusion_status.json")).unwrap();
    assert_eq!(training.step, 120);
    let runs: DiffusionRuns = read(200, &fixture("diffusion_runs.json")).unwrap();
    assert!(runs.runs[0].saved);
    let run: DiffusionRun = read(200, &fixture("diffusion_run.json")).unwrap();
    assert_eq!(run.summary.adapter.as_deref(), Some("desk-style"));
    let dataset: DiffusionDataset = read(200, &fixture("diffusion_dataset.json")).unwrap();
    assert_eq!(dataset.uploaded, Some(12));
    let examples: DatasetExamples = read(200, &fixture("dataset_examples.json")).unwrap();
    assert_eq!(examples.examples[0].image_cap, 78);
    let items: DatasetImages = read(200, &fixture("dataset_images.json")).unwrap();
    assert_eq!(items.images[0].filename, "desk-01.png");
    let dinfo: DiffusionInfo = read(200, &fixture("diffusion_info.json")).unwrap();
    assert_eq!(dinfo.dataset_names, ["desk-shots"]);
    let exported: Exported = read(200, &fixture("diffusion_exported.json")).unwrap();
    assert!(exported.success);

    let videos: VideoPage = read(200, &fixture("video_gallery.json")).unwrap();
    assert_eq!(videos.videos[0].num_frames, 49);
    let started: VideoStarted = read(200, &fixture("video_started.json")).unwrap();
    assert_eq!(started.queue_position, Some(2));
    let waiting: VideoQueue = read(200, &fixture("video_queue.json")).unwrap();
    assert_eq!(waiting.jobs[0].video_id, "vid_78");
    let job: VideoJob = read(200, &fixture("video_job.json")).unwrap();
    assert_eq!(job.progress, 40);
    let jobs: VideoJobs = read(200, &fixture("video_jobs.json")).unwrap();
    assert_eq!(jobs.last_id.as_deref(), Some("video_9a8b"));
    let deleted: VideoJobDeleted = read(200, &fixture("video_job_deleted.json")).unwrap();
    assert!(deleted.deleted);
    let finished: GenerateProgress = read(200, &fixture("video_progress.json")).unwrap();
    assert_eq!(finished.video_id.as_deref(), Some("vid_77"));
    let loading: LoadProgress = read(200, &fixture("video_load_progress.json")).unwrap();
    assert_eq!(loading.expected_bytes, Some(8_589_934_592));
    let restyle: RestyleStatus = read(200, &fixture("restyle_status.json")).unwrap();
    assert!(!restyle.can_setup);
    let preview: RestylePreview = read(200, &fixture("restyle_preview.json")).unwrap();
    assert_eq!(preview.frames, 49);
    let rendering: RestyleProgress = read(200, &fixture("restyle_progress.json")).unwrap();
    assert!(rendering.active);
    let vpresets: Presets<VideoPresetParams> = read(200, &fixture("video_presets.json")).unwrap();
    assert_eq!(vpresets.current_params.width, 768);
}

#[test]
fn calls_that_take_the_graphics_card_are_named() {
    for route in [
        Route::ImageLoad,
        Route::ImageGenerate,
        Route::VideoLoad,
        Route::DiffusionTrainStart,
        Route::AudioRun,
        Route::Restyle,
    ] {
        assert!(takes_the_graphics_card(route), "{route:?}");
    }
    // Speech to text runs beside the chat model; a read never loads.
    for route in [Route::TranscribeRaw, Route::SttLoad, Route::SttStatus] {
        assert!(!takes_the_graphics_card(route), "{route:?}");
    }
    for &route in Route::ALL {
        if matches!(route.method(), Method::Get | Method::Head) {
            assert!(!takes_the_graphics_card(route), "{route:?}");
        }
        // The training list stays the training calls'.
        if takes_the_graphics_card(route) {
            assert!(!changes_loaded_models(route), "{route:?}");
        }
    }
}
