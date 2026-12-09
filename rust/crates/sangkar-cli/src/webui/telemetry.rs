//! Read-only WebUI telemetry snapshots for a selected project.

use super::api::ApiError;
use sangkar_core::config::AppConfig;
use sangkar_telemetry::{
    execution::system_now,
    report::{Calendar, parse_since, read_records},
};
use serde_json::{Value, json};

const DETAIL_LIMIT: usize = 200;

/// The caller must resolve `project_id` to this project's config before reading.
#[allow(dead_code, reason = "the WebUI service is wired separately")]
pub(super) fn snapshot(
    config: &AppConfig,
    project_id: &str,
    since: Option<&str>,
) -> Result<Value, ApiError> {
    // The operator reads this page on the daemon's own machine, so its days are that machine's days.
    snapshot_in(config, project_id, since, &Calendar::Local)
}

/// The same snapshot over a stated calendar: production passes [`Calendar::Local`], and a test pins an
/// offset so a date-shaped assertion cannot depend on the machine the suite runs on.
fn snapshot_in(
    config: &AppConfig,
    project_id: &str,
    since: Option<&str>,
    calendar: &Calendar,
) -> Result<Value, ApiError> {
    let since = parse_since(since.unwrap_or("7d"), system_now(), calendar)
        .map_err(|_| ApiError::InvalidArgument)?;
    // Fold before capping detail rows so totals and trends still cover the whole window.
    let mut report = read_records(&config.telemetry.dir, Some(since), calendar).data;
    // The fold already orders index runs; execution append order need not match UTC timestamps.
    report
        .executions
        .sort_by(|left, right| left.timestamp.cmp(&right.timestamp));
    report
        .executions
        .drain(..report.executions.len().saturating_sub(DETAIL_LIMIT));
    report
        .index_runs
        .drain(..report.index_runs.len().saturating_sub(DETAIL_LIMIT));

    Ok(json!({
        "project_id": project_id,
        "recording_enabled": config.telemetry.enabled,
        "report": report,
    }))
}

#[cfg(test)]
mod tests {
    use super::snapshot_in;
    use crate::webui::api::{ApiError, Response};
    use sangkar_core::config::{AppConfig, load_config};
    use sangkar_telemetry::execution::system_now;
    use sangkar_telemetry::report::Calendar;
    use serde_json::{Value, json};
    use std::{fs, path::PathBuf, time::Duration};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "sangkar-webui-telemetry-{}-{}-{}",
                std::process::id(),
                system_now().timestamp_nanos_opt().unwrap(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn config(&self, recording: bool) -> AppConfig {
            let env = |name: &str| match name {
                "SANGKAR_HOME" | "HOME" => Some(self.0.join("home").display().to_string()),
                "SANGKAR_TELEMETRY" if !recording => Some("off".to_owned()),
                _ => None,
            };
            let argv = [format!("--repo-root={}", self.0.join("project").display())];
            let mut config = load_config(&argv, &env, &self.0).unwrap();
            config.telemetry.dir = self.0.join("selected-telemetry");
            config
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_records(dir: &std::path::Path, day: &str, records: &[Value]) {
        fs::create_dir_all(dir).unwrap();
        let mut lines = records
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        lines.push('\n');
        fs::write(dir.join(format!("{day}.jsonl")), lines).unwrap();
    }

    fn execution(ts: &str) -> Value {
        json!({
            "timestamp": ts, "function": "mcp.search", "args": ["query"],
            "status": "ok", "exit_code": 0, "duration_ms": 2,
            "ignored_field": "synthetic value"
        })
    }

    fn index_run(ts: &str) -> Value {
        json!({
            "ts": ts, "v": 1, "kind": "index_run", "install_id": "synthetic-install",
            "mode": "full", "exit_code": 0, "duration_ms": 12, "generation_advanced": true,
            "files_seen": 1, "files_indexed": 1, "files_skipped": 0, "files_failed": 0,
            "files_changed_in_run": 1, "unresolved_ratio": 0.25, "languages": {"rust": 1},
            "db_size_bytes": 4096
        })
    }

    #[test]
    fn missing_directory_returns_empty_report_without_creating_it() {
        let temp = TempDir::new();
        let config = temp.config(true);
        let result = snapshot_in(&config, "selected", None, &Calendar::utc()).unwrap();

        assert_eq!(result["project_id"], "selected");
        assert_eq!(result["recording_enabled"], true);
        assert_eq!(result["report"]["totals"]["records"], 0);
        assert_eq!(
            result["report"]["window"],
            json!({
                "since": "7d", "first_ts": null, "last_ts": null
            })
        );
        assert_eq!(result["report"]["executions"], json!([]));
        assert_eq!(result["report"]["index_runs"], json!([]));
        assert!(!config.telemetry.dir.exists());
    }

    #[test]
    fn selected_project_retains_mixed_history_when_recording_is_off() {
        let temp = TempDir::new();
        let config = temp.config(false);
        let now = system_now();
        let today = now.format("%F").to_string();
        let recent = (now - Duration::from_secs(3 * 86400))
            .format("%F")
            .to_string();
        let old = (now - Duration::from_secs(9 * 86400))
            .format("%F")
            .to_string();
        let recent_ts = format!("{recent}T08:00:00.000Z");
        let old_ts = format!("{old}T08:00:00.000Z");
        write_records(
            &config.telemetry.dir,
            &recent,
            &[
                execution(&recent_ts),
                index_run(&recent_ts),
                json!({"kind": "unknown"}),
            ],
        );
        write_records(
            &config.telemetry.dir,
            &old,
            &[execution(&old_ts), index_run(&old_ts)],
        );
        write_records(
            &config.data_dir.join("telemetry"),
            &today,
            &[execution(&format!("{today}T08:00:00.000Z"))],
        );

        let result = snapshot_in(&config, "selected", None, &Calendar::utc()).unwrap();
        assert_eq!(result["recording_enabled"], false);
        let report = &result["report"];
        assert_eq!(
            report["totals"],
            json!({
                "records": 2, "calls": 0, "index_runs": 1, "sessions": 0,
                "execution_records": 1, "unparsed": 1, "install_ids": 1, "days": 1
            })
        );
        assert_eq!(report["executions"][0]["args"], json!(["query"]));
        assert!(report["executions"][0].get("ignored_field").is_none());
        assert!(report["index_runs"][0].get("install_id").is_none());

        let result = snapshot_in(&config, "selected", Some(&today), &Calendar::utc()).unwrap();
        assert_eq!(result["report"]["window"]["since"], today);
        assert_eq!(result["report"]["totals"]["records"], 0);
    }

    #[test]
    fn invalid_windows_return_bad_request() {
        let temp = TempDir::new();
        let config = temp.config(true);
        for since in ["", "24h", "2026-02-30", "4294967295d"] {
            let error =
                snapshot_in(&config, "selected", Some(since), &Calendar::utc()).unwrap_err();
            assert_eq!(error, ApiError::InvalidArgument);
            assert_eq!(Response::error(error).status, 400);
        }
    }

    #[test]
    fn latest_rows_are_capped_without_changing_window_aggregates() {
        let temp = TempDir::new();
        let config = temp.config(true);
        let day = system_now().format("%F").to_string();
        let timestamp = |i| format!("{day}T08:00:00.{i:03}Z");
        let records: Vec<_> = (0..205)
            .rev()
            .flat_map(|i| {
                let ts = timestamp(i);
                [execution(&ts), index_run(&ts)]
            })
            .collect();
        write_records(&config.telemetry.dir, &day, &records);

        let result = snapshot_in(&config, "selected", Some("1d"), &Calendar::utc()).unwrap();
        let report = &result["report"];
        assert_eq!(report["totals"]["records"], 410);
        assert_eq!(report["totals"]["execution_records"], 205);
        assert_eq!(report["totals"]["index_runs"], 205);
        assert_eq!(report["unresolved_trend"][0]["runs"], 205);
        assert_eq!(report["window"]["first_ts"], timestamp(0));
        assert_eq!(report["window"]["last_ts"], timestamp(204));
        for (table, key) in [("executions", "timestamp"), ("index_runs", "ts")] {
            let rows = report[table].as_array().unwrap();
            assert_eq!(rows.len(), 200);
            for (row, i) in rows.iter().zip(5..205) {
                assert_eq!(row[key], timestamp(i));
            }
        }
    }
}
