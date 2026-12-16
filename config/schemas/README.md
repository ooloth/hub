# config/schemas

JSON Schema files for hub configuration.

## hub.toml.schema.json

Validates `hub.toml` device configuration files. Wired to `taplo check` via `.taplo.toml`.

### Conventions

- Public workflow definitions in `definitions` are sorted alphabetically by workflow name slug (e.g.
  `gcp-logs` before `github-ci`).
- The `oneOf` arrays in `definitions.workflow` and `definitions.project_workflow` stay in the same alphabetical order. `definitions.workflow` ends with `workflow_private`, a catch-all that must not appear before any specific variant.
- `workflow_private` matches any workflow name not otherwise recognized, with any extra fields. Only `[[monitor.workflow]]` uses it, because that is the one place hub accepts a private workflow name; project and environment workflows use `definitions.project_workflow`, which refuses one, as hub does. Its `not.enum` list enumerates every known public workflow name. **When adding a new public workflow, add it to both `oneOf` lists and its name to that `not.enum` list**, so the catch-all doesn't match it first, which would bypass the specific field constraints defined for that workflow.
