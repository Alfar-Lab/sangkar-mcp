//! One completed operation, appended without a session or buffer.

use std::time::{Duration, SystemTime};

use chrono::{DateTime, SecondsFormat, Utc};
use sangkar_core::{config::TelemetryConfig, errors::ErrorCode, log};
use serde::{Deserialize, Serialize};

use crate::sink::{TelemetrySink, jsonl_sink};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionRecord {
    pub timestamp: String,
    pub function: String,
    pub args: Vec<String>,
    pub status: String,
    pub exit_code: Option<i32>,
    pub error_code: Option<ErrorCode>,
    pub exit_message: Option<String>,
    pub duration_ms: u64,
}

/// The system clock, as the one reading a telemetry timestamp or a report page carries.
#[must_use]
pub fn system_now() -> DateTime<Utc> {
    DateTime::<Utc>::from(SystemTime::now())
}

/// The current clock reading in the telemetry timestamp form: UTC, millisecond precision, trailing `Z`.
#[must_use]
pub fn iso_now() -> String {
    iso_of(system_now())
}

fn iso_of(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// A telemetry failure must not change the result or write into the MCP stream.
pub fn append(
    config: &TelemetryConfig,
    function: String,
    args: Vec<String>,
    status: &str,
    exit_code: i32,
    error_code: Option<ErrorCode>,
    duration: Duration,
) {
    if !config.enabled {
        return;
    }
    let now = DateTime::<Utc>::from(SystemTime::now());
    let record = ExecutionRecord {
        timestamp: iso_of(now),
        function,
        args,
        status: status.to_owned(),
        exit_code: Some(exit_code),
        error_code,
        exit_message: Some(exit_message(status, error_code).to_owned()),
        duration_ms: u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
    };
    let result = serde_json::to_string(&record)
        .map_err(std::io::Error::other)
        .and_then(|line| jsonl_sink(&config.dir).write(&now.format("%F").to_string(), &[line]));
    if let Err(error) = result {
        log::warn(
            "telemetry.append_failed",
            &[("reason", serde_json::Value::String(error.to_string()))],
        );
    }
}

fn exit_message(status: &str, error_code: Option<ErrorCode>) -> &'static str {
    // Do not copy envelope messages: they can contain private paths and argument values.
    if let Some(code) = error_code {
        return match code {
            ErrorCode::WRONG_PROJECT_DB => "Index belongs to another project",
            ErrorCode::UNSUPPORTED_FILESYSTEM => "Unsupported filesystem",
            ErrorCode::SCHEMA_TOO_NEW => "Index schema is too new",
            ErrorCode::CURSOR_INVALID => "Invalid cursor",
            ErrorCode::CURSOR_EXPIRED => "Cursor expired",
            ErrorCode::CURSOR_MISMATCH => "Cursor does not match this request",
            ErrorCode::BUDGET_TOO_LARGE => "Result does not fit the output budget",
            ErrorCode::BOOTSTRAPPING => "Index not ready",
            ErrorCode::NOT_FOUND => "Not found",
            ErrorCode::AMBIGUOUS => "Multiple matches",
            ErrorCode::INDEX_LOCKED => "Index is busy",
            ErrorCode::INTERNAL => "Internal error",
            _ => "Operation failed",
        };
    }
    match status {
        "ok" => "Completed successfully",
        "not_found" => "Not found",
        "ambiguous" => "Multiple matches",
        "nothing_to_do" => "Nothing to index",
        "busy" => "Index is busy",
        "bootstrapping" => "Index not ready",
        _ => "Operation failed",
    }
}
