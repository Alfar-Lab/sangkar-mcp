//! Project identity and per-tree config for the WebUI service.

#![allow(dead_code, reason = "the WebUI service is wired separately")]

use std::path::Path;

use sangkar_core::config::{AppConfig, with_repo};
use sangkar_core::registry::read_registry;
use serde_json::json;
use sha2::{Digest, Sha256};

use super::api::{ApiError, Project, ProjectId, Response};

fn roots(startup: &AppConfig) -> impl Iterator<Item = String> {
    // A lossy spelling can give two different trees the same identity.
    read_registry(&startup.registry_path)
        .repos
        .into_iter()
        .filter_map(|root| root.into_os_string().into_string().ok())
}

pub(super) fn list_projects(startup: &AppConfig) -> Vec<Project> {
    let mut roots: Vec<_> = roots(startup).collect();
    roots.sort_unstable();
    roots
        .into_iter()
        .map(|root| {
            let name = Path::new(&root)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(&root)
                .to_owned();
            Project::new(name, root)
        })
        .collect()
}

/// Keep registry misses distinct from the router's generic resource 404.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ProjectNotFound;

impl From<ProjectNotFound> for Response {
    fn from(_: ProjectNotFound) -> Self {
        Self {
            body: json!({"error": {
                "code": "project_not_found",
                "message": "WebUI project not found."
            }}),
            ..Self::error(ApiError::NotFound)
        }
    }
}

pub(super) fn resolve_project(
    startup: &AppConfig,
    id: &ProjectId,
) -> Result<AppConfig, ProjectNotFound> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let root = roots(startup)
        .find(|root| {
            Sha256::digest(root.as_bytes())
                .into_iter()
                .flat_map(|byte| [HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 0xf)]])
                .eq(id.as_str().bytes())
        })
        .ok_or(ProjectNotFound)?;
    // The daemon uses each registered tree's own .sangkar, not the launcher's --data-dir.
    Ok(with_repo(startup, Path::new(&root), None))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use sangkar_core::config::load_config;
    use sangkar_core::registry::{REGISTRY_VERSION, Registry, write_registry};
    use serde_json::to_value;

    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "sangkar-webui-projects-{label}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }

        fn dir(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(&path).unwrap();
            path
        }

        fn startup(&self, root: &Path) -> AppConfig {
            let home = self.dir("home");
            let mut startup = load_config(
                &[
                    format!("--repo-root={}", root.display()),
                    "--data-dir=custom-data".into(),
                ],
                &|name| match name {
                    "HOME" | "SANGKAR_HOME" => Some(home.to_str().unwrap().to_owned()),
                    _ => None,
                },
                &self.0,
            )
            .unwrap();
            startup.registry_path = home.join("selected-registry.json");
            startup
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn register(path: &Path, repos: Vec<PathBuf>) {
        write_registry(
            path,
            &Registry {
                version: REGISTRY_VERSION,
                repos,
            },
        )
        .unwrap();
    }

    #[test]
    fn lists_stable_distinct_ids_in_root_order() {
        let fixture = Fixture::new("list");
        let left = fixture.dir("a-branch/répo");
        let right = fixture.dir("a/branch/répo");
        let decoy = fixture.dir("decoy");
        let startup = fixture.startup(&decoy);
        let decoy_id = ProjectId::from_canonical_root(decoy.to_str().unwrap());
        register(&startup.home.join("sangkar.json"), vec![decoy]);
        register(&startup.registry_path, vec![right.clone(), left.clone()]);

        assert_eq!(resolve_project(&startup, &decoy_id), Err(ProjectNotFound));
        let listed = to_value(list_projects(&startup)).unwrap();
        let entries = listed.as_array().unwrap();
        assert_eq!(entries.len(), 2);
        for (entry, root) in entries.iter().zip([left, right]) {
            let root_text = root.to_str().unwrap();
            let id = ProjectId::from_canonical_root(root_text);
            assert_eq!(*entry, json!({"id": id, "name": "répo", "root": root_text}));
            assert_eq!(resolve_project(&startup, &id).unwrap().repo_root, root);
        }
        assert_ne!(entries[0]["id"], entries[1]["id"]);
        assert_eq!(to_value(list_projects(&startup)).unwrap(), listed);
    }

    #[test]
    fn resolves_only_current_registry_matches_with_per_tree_storage() {
        let fixture = Fixture::new("resolve");
        let launch = fixture.dir("launch/repo");
        let other = fixture.dir("other/repo");
        let startup = fixture.startup(&launch);
        register(&startup.registry_path, vec![launch.clone(), other.clone()]);

        for root in [&launch, &other] {
            let id = ProjectId::from_canonical_root(root.to_str().unwrap());
            let selected = resolve_project(&startup, &id).unwrap();
            assert_eq!(&selected.repo_root, root);
            assert_eq!(selected.data_dir, root.join(".sangkar"));
            assert_eq!(selected.telemetry.dir, root.join(".sangkar/telemetry"));
            assert_eq!(selected.registry_path, startup.registry_path);
            assert_ne!(selected.data_dir, startup.data_dir);
            assert_ne!(selected.telemetry.dir, startup.telemetry.dir);
        }

        register(&startup.registry_path, vec![other.clone()]);
        let removed_id = ProjectId::from_canonical_root(launch.to_str().unwrap());
        let response = Response::from(resolve_project(&startup, &removed_id).unwrap_err());
        assert_eq!(response.status, 404);
        assert_eq!(response.body["error"]["code"], "project_not_found");
        let listed = to_value(list_projects(&startup)).unwrap();
        assert_eq!(listed.as_array().unwrap().len(), 1);
        assert_eq!(listed[0]["root"], other.to_str().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn omits_non_utf8_registry_roots() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::symlink;

        let fixture = Fixture::new("non-utf8");
        let launch = fixture.dir("launch");
        let startup = fixture.startup(&launch);
        let raw = fixture.0.join(OsStr::from_bytes(b"repo-\xff"));
        fs::create_dir(&raw).unwrap();
        // Registry JSON is UTF-8; a valid alias can still resolve to a non-UTF-8 root.
        let alias = fixture.0.join("alias");
        symlink(&raw, &alias).unwrap();
        register(&startup.registry_path, vec![alias.clone()]);

        assert!(list_projects(&startup).is_empty());
        for spelling in [alias.to_string_lossy(), raw.to_string_lossy()] {
            let id = ProjectId::from_canonical_root(&spelling);
            assert_eq!(resolve_project(&startup, &id), Err(ProjectNotFound));
        }
    }
}
