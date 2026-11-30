//! One completed operation, appended without a session or buffer.

use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};
use sangkar_core::{config::TelemetryConfig, log};
use serde::{Deserialize, Serialize};

use crate::serve::iso_of;
use crate::sink::{TelemetrySink, jsonl_sink};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionRecord {
    pub timestamp: String,
    pub function: String,
    pub args: Vec<String>,
    pub status: String,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
}

/// A telemetry failure must not change the result or write into the MCP stream.
pub fn append(
    config: &TelemetryConfig,
    function: String,
    args: Vec<String>,
    status: &str,
    exit_code: Option<i32>,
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
        exit_code,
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
