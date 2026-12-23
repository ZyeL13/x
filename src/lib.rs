//! Blocking foundations for a personal editorial draft tool.
pub mod app;
pub mod clock;
pub mod config;
pub mod domain;
pub mod editorial;
pub(crate) mod json_guard;
pub mod observability;
pub mod providers;
pub mod research;
pub mod retry;
pub mod scheduler;
pub mod sources;
pub mod storage;
pub mod telegram;
