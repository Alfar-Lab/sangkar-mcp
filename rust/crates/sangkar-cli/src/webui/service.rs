//! The WebUI service: binds the phase-0 router to the project, telemetry, tree and tool services.
//! It knows no listener. A transport hands it a method, a target and a body it has already checked.

use sangkar_core::config::AppConfig;
use sangkar_core::envelope::Envelope;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use std::sync::Mutex;

use super::api::{
    ApiError, BlastQuery, FileEntry, Handler, OrphansQuery, Project, ProjectId, Request, Response,
    SymbolEntry, Telemetry, ToolAnswer, ToolDescriptor, TreeEntries, TreeMode, TreePage, TreeQuery,
    ViewportQuery, route,
};
use super::health::HealthCache;
use super::projects::{ProjectNotFound, list_projects, resolve_project};
use super::{graph, health, telemetry, tools, tree};

pub struct WebUiApi {
    startup: AppConfig,
    /// The blast facts one publish was read into, keyed by `(project, generation)` so a dashboard
    /// asking three questions about one graph pays for one adjacency read. Built outside the lock.
    health: Mutex<HealthCache>,
}

impl WebUiApi {
    #[must_use]
    pub fn new(startup: AppConfig) -> Self {
        Self {
            startup,
            health: Mutex::new(HealthCache::new()),
        }
    }

    /// `target` is origin-form, with the raw path and query, as [`Request`] expects.
    #[must_use]
    pub fn handle(&self, method: &str, target: &str, body: &[u8]) -> Response {
        let mut service = Service {
            startup: &self.startup,
            health: &self.health,
            missing: None,
        };
        let response = route(
            Request {
                method,
                target,
                body,
            },
            &mut service,
        );
        // The router's shared handler only returns ApiError, so the registry miss is recorded here.
        match service.missing {
            Some(missing) => Response::from(missing),
            None => response,
        }
    }
}

struct Service<'a> {
    startup: &'a AppConfig,
    health: &'a Mutex<HealthCache>,
    missing: Option<ProjectNotFound>,
}

impl Service<'_> {
    /// Re-reads the registry on every call, before any project-specific work.
    fn project(&mut self, id: &ProjectId) -> Result<AppConfig, ApiError> {
        match resolve_project(self.startup, id) {
            Ok(config) => Ok(config),
            Err(missing) => {
                self.missing = Some(missing);
                Err(ApiError::NotFound)
            }
        }
    }
}

#[derive(Deserialize)]
struct DescriptorRow {
    name: String,
    description: String,
    #[serde(rename = "inputSchema")]
    input_schema: Value,
}

#[derive(Deserialize)]
struct FileRow {
    path: String,
    language: String,
}

#[derive(Deserialize)]
struct SymbolRow {
    id: i64,
    parent_id: Option<i64>,
    name: String,
    qn: String,
    kind: String,
    line: i64,
}

fn rows<T: DeserializeOwned>(value: Value) -> Result<Vec<T>, ApiError> {
    serde_json::from_value(value).map_err(|_| ApiError::Internal)
}

impl Handler for Service<'_> {
    fn projects(&mut self) -> Result<Vec<Project>, ApiError> {
        Ok(list_projects(self.startup))
    }

    fn tools(&mut self) -> Result<Vec<ToolDescriptor>, ApiError> {
        let mut list = tools::list();
        let descriptors: Vec<DescriptorRow> = rows(list["tools"].take())?;
        Ok(descriptors
            .into_iter()
            .map(|row| ToolDescriptor {
                name: row.name,
                description: row.description,
                input_schema: row.input_schema,
            })
            .collect())
    }

    fn telemetry(
        &mut self,
        project_id: &ProjectId,
        since: Option<&str>,
    ) -> Result<Telemetry, ApiError> {
        let config = self.project(project_id)?;
        let mut snapshot = telemetry::snapshot(&config, project_id.as_str(), since)?;
        Ok(Telemetry {
            recording_enabled: snapshot["recording_enabled"]
                .as_bool()
                .ok_or(ApiError::Internal)?,
            report: snapshot["report"].take(),
        })
    }

    fn tree(&mut self, project_id: &ProjectId, query: &TreeQuery) -> Result<TreePage, ApiError> {
        let config = self.project(project_id)?;
        let file = match &query.mode {
            TreeMode::Files => None,
            TreeMode::Symbols { file } => Some(file.as_str()),
        };
        let mut page = tree::page(&config, project_id.as_str(), file, query.after.as_deref())?;
        let generation = page["generation"]
            .as_str()
            .ok_or(ApiError::Internal)?
            .to_owned();
        let entries = match &query.mode {
            TreeMode::Files => TreeEntries::Files(
                rows::<FileRow>(page["entries"].take())?
                    .into_iter()
                    .map(|row| FileEntry {
                        path: row.path,
                        language: row.language,
                    })
                    .collect(),
            ),
            TreeMode::Symbols { .. } => TreeEntries::Symbols(
                rows::<SymbolRow>(page["entries"].take())?
                    .into_iter()
                    .map(|row| SymbolEntry {
                        id: row.id,
                        parent_id: row.parent_id,
                        name: row.name,
                        qn: row.qn,
                        kind: row.kind,
                        line: row.line,
                    })
                    .collect(),
            ),
        };
        let next = match page["next"].take() {
            Value::Null => None,
            Value::String(next) => Some(next),
            _ => return Err(ApiError::Internal),
        };
        Ok(TreePage {
            generation,
            entries,
            next,
        })
    }

    fn graph(&mut self, project_id: &ProjectId, after: Option<&str>) -> Result<Value, ApiError> {
        let config = self.project(project_id)?;
        tree::graph_page(&config, project_id.as_str(), after)
    }

    fn graph_viewport(
        &mut self,
        project_id: &ProjectId,
        query: &ViewportQuery,
    ) -> Result<Value, ApiError> {
        let config = self.project(project_id)?;
        graph::viewport(&config, query)
    }

    fn graph_stats(&mut self, project_id: &ProjectId) -> Result<Value, ApiError> {
        let config = self.project(project_id)?;
        graph::stats(&config)
    }

    fn graph_projection(&mut self, project_id: &ProjectId) -> Result<Value, ApiError> {
        let config = self.project(project_id)?;
        graph::projection(&config)
    }

    fn graph_neighbors(&mut self, project_id: &ProjectId, id: i64) -> Result<Value, ApiError> {
        let config = self.project(project_id)?;
        graph::neighbors(&config, id)
    }

    fn graph_health(&mut self, project_id: &ProjectId) -> Result<Value, ApiError> {
        let config = self.project(project_id)?;
        health::health(&config, self.health, project_id)
    }

    fn graph_health_orphans(
        &mut self,
        project_id: &ProjectId,
        query: &OrphansQuery,
    ) -> Result<Value, ApiError> {
        let config = self.project(project_id)?;
        health::orphans(&config, self.health, project_id, query)
    }

    fn graph_node_blast(
        &mut self,
        project_id: &ProjectId,
        id: i64,
        query: &BlastQuery,
    ) -> Result<Value, ApiError> {
        let config = self.project(project_id)?;
        health::blast(&config, self.health, project_id, id, query)
    }

    fn tool(
        &mut self,
        project_id: &ProjectId,
        tool: &str,
        args: Map<String, Value>,
    ) -> Result<ToolAnswer, ApiError> {
        let config = self.project(project_id)?;
        let envelope = tools::invoke(&config, tool, args)?;
        let envelope: Envelope<Value> =
            serde_json::from_value(envelope).map_err(|_| ApiError::Internal)?;
        let toon =
            crate::render::payload_toon(&envelope.payload).map_err(|_| ApiError::Internal)?;
        Ok(ToolAnswer { envelope, toon })
    }
}
