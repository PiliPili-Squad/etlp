//! HTTP server layer for etlp.
//!
//! This crate wires up the axum router that the `etlp` binary serves:
//! - **[`AppState`]** holds all cross-request shared state behind the correct
//!   synchronisation primitives.
//! - **[`build_router`]** assembles the full route table.
//! - **[`platform`]** contains cross-platform helpers for process management,
//!   folder opening, and path conversion.

pub mod direct_replay;
pub mod error;
pub mod platform;
pub mod playback_notify;
pub mod router;
pub mod routes;
pub mod session_store;
pub mod state;
pub mod sync_notify;

pub use direct_replay::{
    DIRECT_REPLAY_TIMEOUT, DirectReplayErrorCode, DirectReplayFallbackReason,
    DirectReplayOutcome, compute_resume_start_sec,
    trigger_timeline_direct_replay,
};
pub use error::{Result, ServerError};
pub use playback_notify::{
    PlaybackFailure, PlaybackNotifySender, dedupe_key_for,
};
pub use router::{build_router, build_router_for_bind};
pub use session_store::{
    MediaSessionStore, SESSION_STORE_FILE_NAME, StoredMediaSession,
    canonicalize_origin, origin_from_capture, origin_from_playback_data,
    origin_from_web_url, resolve_unique_from_map, session_fingerprint,
};
pub use state::{AppState, SharedState};
pub use sync_notify::{
    BangumiSyncDiagnostic, FormattedNotification, NotifyLang, PlaybackMeta,
    SyncBatchSummary, SyncNotifySender, SyncOutcome, SyncPlatform,
    SyncPlatformResult, SyncRecord, ToastRow, build_playback_web_url,
    sanitize_host_label, seed_next_record_id,
};
pub use tokio_util::sync::CancellationToken;
