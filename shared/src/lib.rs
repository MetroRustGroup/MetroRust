pub mod api;
pub mod app_context;
pub mod auth;
pub mod constants;
pub mod db;
pub mod logging;
pub mod model;
pub mod network;
pub mod playback;
pub mod repository;
pub mod storage;
pub mod viewmodels;
pub mod youtube;

/// Bundled train drawable used by the Metro progress easter-egg scrubber.
pub const METRO_TRAIN_WEBP: &[u8] = include_bytes!("../ui/resources/drawable/metro_train.webp");
