//! WebUI API contract and service wiring. No listener: a transport calls [`WebUiApi::handle`].

pub mod api;
pub mod assets;
mod graph;
pub mod health;
mod projects;
pub mod server;
mod service;
mod telemetry;
mod tools;
mod tree;

pub use service::WebUiApi;
