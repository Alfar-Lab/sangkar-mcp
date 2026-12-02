# Rust WebUI API contract

All paths below are relative to `/webui/api`. Success and error responses are JSON (`Content-Type: application/json`, `Cache-Control: no-store`). This contract does not start a listener or change legacy daemon routes.

| Method | Path | HTTP 200 response |
|---|---|---|
| GET | `/projects` | `{"projects":[{"id","name","root"}]}` |
| GET | `/tools` | `{"tools":[{"name","description","inputSchema"}]}` |
| GET | `/projects/:id/telemetry?since=7d` | `{"project_id","recording_enabled","report"}` |
| GET | `/projects/:id/tree` | `{"project_id","generation","entries","next"}` |
| POST | `/projects/:id/tools/:tool` | Unchanged `Envelope<Value>`, regardless of envelope status |

Object members in the table list keys, not literal JSON examples. Project IDs are 64 lowercase hexadecimal digits: SHA-256 of the exact UTF-8 canonical registry root (`root`), without extra normalization. Tool names are literal ASCII alphanumerics, `-`, or `_`. The POST body must be one JSON object (an empty object is valid). The project ID in the path selects the repository. Tool calls reject a `repo` argument, and the `index` adapter disables registration. The HTTP transport must enforce same-origin before reading the body and stop reading once the 64 KiB cap is exceeded. The pure router also checks the cap on buffered bodies.

`since` is optional and defaults to `7d`. It accepts existing telemetry window literals (`YYYY-MM-DD` or positive `Nd`). `recording_enabled` is a boolean, not an indication of whether historical records exist. `report` carries report JSON, not raw logs or argument values. Aggregates cover the window; execution and index-run details each retain at most the latest 200 rows.

## Tree pagination

Use `/projects/:id/tree` to list files; entries are `{path,language}` with string values. Add `?file=...` to list symbols in one file; entries are `{id,parent_id,name,qn,kind,line}` with integer IDs and line numbers, nullable `parent_id`, and string names and kinds. `file` is an exact graph-relative path with `/` separators and no empty, `.` or `..` segments. It is not a filesystem lookup.

Page size is fixed at 100 entries; the final page can be shorter. `generation` identifies the published snapshot used for the read. `next` is `null` when no more entries remain, otherwise an opaque string. Pass that string as `after` on the next request (`?after=...` or `?file=...&after=...`). The tree handler verifies it against the same project, published generation, and mode (file list or symbols for the exact file). On `stale_cursor`, restart without `after`.

Query keys and values are percent-decoded once as UTF-8; `+` means space, so encode literal plus as `%2B`. Unknown or duplicate fields, empty keys or values, invalid encoding, and control characters are rejected. Only telemetry and tree accept query fields.

## Boundary errors

Errors outside actual tool envelopes use `{"error":{"code":"...","message":"..."}}` with stable codes and messages. Unknown paths return 404; known routes with the wrong method return 405 before argument validation.

| HTTP | Code | Meaning |
|---|---|---|
| 400 | `invalid_argument` | Bad path argument, query, JSON object, or invalid cursor token |
| 404 | `not_found` | Unknown endpoint or resource |
| 404 | `project_not_found` | Project ID is not in the current registry |
| 405 | `method_not_allowed` | Wrong method; `Allow` names the accepted method |
| 409 | `not_indexed` | No published index available |
| 409 | `stale_cursor` | Valid cursor for a different generation, project, or tree mode/path |
| 413 | `body_too_large` | Body exceeds 65,536 bytes |
| 500 | `internal` | Server could not produce a valid response |
| 503 | `busy` | Service cannot accept work now; retry later |
