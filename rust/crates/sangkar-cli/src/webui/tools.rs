//! WebUI tool discovery and invocation for an already selected project.

use std::time::Instant;

use sangkar_core::config::AppConfig;
use sangkar_tools::index::manifest::NAME as INDEX;
use sangkar_tools::registry::{TOOLS, find};
use serde_json::{Map, Value, json};

use super::api::ApiError;
use crate::args::parse_args;
use crate::dispatch::input_table;
use crate::mcp::{ToolNamespace, invoke_for_repo};

#[allow(dead_code, reason = "the WebUI service handler is wired separately")]
pub(super) fn list() -> Value {
    let tools: Vec<_> = TOOLS
        .iter()
        .map(|tool| {
            let mut descriptor = tool.descriptor();
            // The project in the URL selects the repository, not a tool argument.
            if let Some(properties) = descriptor["inputSchema"]["properties"].as_object_mut() {
                properties.shift_remove("repo");
            }
            descriptor
        })
        .collect();
    json!({"tools": tools})
}

#[allow(dead_code, reason = "the WebUI service handler is wired separately")]
pub(super) fn invoke(
    config: &AppConfig,
    name: &str,
    arguments: Map<String, Value>,
) -> Result<Value, ApiError> {
    let started = Instant::now();
    if arguments.contains_key("repo") {
        return Err(ApiError::InvalidArgument);
    }
    let tool = find(name).ok_or(ApiError::NotFound)?;
    let mut parsed = parse_args(
        tool.name,
        input_table(tool),
        &Value::Object(arguments.clone()),
    )
    .map_err(|_| ApiError::InvalidArgument)?;
    if tool.name == INDEX {
        // The selected project is already registered. Keep the raw map for telemetry.
        parsed.insert("register".to_owned(), Value::Bool(false));
    }
    serde_json::to_value(invoke_for_repo(
        config,
        tool,
        parsed,
        &arguments,
        ToolNamespace::WebUi,
        started,
    ))
    .map_err(|_| ApiError::Internal)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use sangkar_core::config::load_config;

    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::temp_dir().join(format!(
                "sangkar-webui-tools-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).expect("create fixture");
            Self(root)
        }

        fn config(&self, telemetry: &str) -> AppConfig {
            load_config(
                &[format!("--repo-root={}", self.0.join("repo").display())],
                &|key| match key {
                    "HOME" | "SANGKAR_HOME" => Some(self.0.join("home").display().to_string()),
                    "SANGKAR_TELEMETRY" => Some(telemetry.to_owned()),
                    _ => None,
                },
                &self.0,
            )
            .expect("configure fixture")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn args(object: Value) -> Map<String, Value> {
        serde_json::from_value(object).expect("argument object")
    }

    #[test]
    fn lists_all_seven_descriptors_without_repo() {
        let response = list();
        let tools = response["tools"].as_array().expect("tool list");
        assert_eq!(tools.len(), 7);
        for (descriptor, tool) in tools.iter().zip(&TOOLS) {
            let mut original = tool.descriptor();
            original["inputSchema"]["properties"]
                .as_object_mut()
                .unwrap()
                .shift_remove("repo")
                .expect("shared descriptor has a repo property");
            assert_eq!(*descriptor, original);
        }
    }

    #[test]
    fn refuses_unknown_tool() {
        let fixture = Fixture::new();
        assert_eq!(
            invoke(&fixture.config("off"), "unknown", Map::new()),
            Err(ApiError::NotFound)
        );
    }

    #[test]
    fn refuses_invalid_arguments_before_invoking() {
        let fixture = Fixture::new();
        let config = fixture.config("off");
        for (name, arguments) in [
            ("search", json!({})),
            ("search", json!({"query": 42})),
            ("index", json!({"register": "true"})),
        ] {
            assert_eq!(
                invoke(&config, name, args(arguments)),
                Err(ApiError::InvalidArgument)
            );
        }
    }

    #[test]
    fn refuses_repo_even_if_null() {
        let fixture = Fixture::new();
        let config = fixture.config("off");
        for repo in [json!("other-project"), Value::Null] {
            assert_eq!(
                invoke(&config, "status", args(json!({"repo": repo}))),
                Err(ApiError::InvalidArgument)
            );
        }
    }

    /// The worker this case drives is `/bin/sh -c "exit 2"`, and a Windows host has no `/bin/sh`.
    /// The property it asserts — a failed index run registers nothing — is also carried by
    /// `sangkar-tools`' `graphless_exit_1_reports_worker_code_and_reason_without_registering`.
    #[cfg(unix)]
    #[test]
    fn index_never_registers_the_project() {
        let fixture = Fixture::new();
        let mut config = fixture.config("off");
        fs::create_dir(&config.repo_root).unwrap();
        config.worker_cmd = ["/bin/sh", "-c", "exit 2"].map(Into::into).into();
        let envelope = invoke(&config, "index", args(json!({"register": true}))).unwrap();
        assert_eq!(envelope["payload"]["outcome"], "nothing_to_do");
        assert!(!config.registry_path.exists());
    }

    #[test]
    fn preserves_tool_envelope_and_records_only_argument_names_with_consent() {
        let fixture = Fixture::new();
        let raw = args(json!({"query": "fixture-query-value", "unknown": "fixture-extra"}));
        let config = fixture.config("off");
        let tool = find("search").unwrap();
        let parsed = parse_args(tool.name, input_table(tool), &Value::Object(raw.clone())).unwrap();
        let expected = serde_json::to_value(invoke_for_repo(
            &config,
            tool,
            parsed,
            &raw,
            ToolNamespace::Mcp,
            Instant::now(),
        ))
        .unwrap();
        assert_eq!(expected["status"], "bootstrapping");
        assert_eq!(invoke(&config, "search", raw.clone()), Ok(expected.clone()));
        assert!(!config.telemetry.dir.exists());

        let enabled = fixture.config("on");
        assert_eq!(invoke(&enabled, "search", raw), Ok(expected));
        let entry = fs::read_dir(&enabled.telemetry.dir)
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        let line = fs::read_to_string(entry.path()).unwrap();
        let record: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(record["function"], "webui.search");
        assert_eq!(record["args"], json!(["query"]));
        assert!(!line.contains("fixture-"));
    }
}
