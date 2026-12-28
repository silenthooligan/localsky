// Web Push subsystem. Wires four pieces:
//
//   1. Subscriptions persisted in the existing SQLite (push_subscriptions
//      table). One row per browser+device combination.
//   2. PushDispatcher: an in-process channel + background task. The HA
//      refresher emits PushEvent::ZoneStarted/ZoneStopped/DailyVerdict on
//      edge transitions; the dispatcher fans those out to all current
//      subscriptions, prunes endpoints that 404/410.
//   3. The message itself, sealed for one browser and signed for its push
//      service (message.rs). It goes out through the app's HTTP client (net).
//   4. HTTP API at /api/push: subscribe, unsubscribe, vapid-key (returns
//      the public key the frontend needs for PushManager.subscribe()).
//
// The key pair that signs the alerts (VAPID) is one the owner names, in
// `[notifications.web_push]` or in the environment, or the installation's own,
// made beside the settings file the first time a page asks for it. Only its
// private file counts; see `VapidConfig` in dispatcher.rs.
//   - VAPID_PUBLIC_KEY        base64url-encoded P-256 public key
//   - VAPID_PRIVATE_KEY_PATH  PEM file path (mounted into the container)
//   - VAPID_SUBJECT           "mailto:..." or https URL identifying the app
//
// Without a usable key, subscribe still 200s (so the frontend can store the
// row), and the dispatcher drops events instead of hitting Web Push.

pub mod api;
pub mod dispatcher;
mod message;
pub mod store;

pub use api::{router, PushState};
pub use dispatcher::{spawn_dispatcher, PushDispatcher, PushEvent};
