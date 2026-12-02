//! WebUI API contract and service wiring. No listener: a transport calls [`WebUiApi::handle`].

pub mod api;
mod projects;
mod service;
mod telemetry;
mod tools;
mod tree;

pub use service::WebUiApi;
