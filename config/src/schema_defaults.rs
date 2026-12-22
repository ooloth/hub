//! Every `"default"` keyword in `config/schemas/hub.toml.schema.json` is the default the code
//! uses.

use crate::toml::{self, WorkflowConfig};

const SCHEMA: &str = include_str!("../schemas/hub.toml.schema.json");

/// Each `"default"` in `schema`, with the path of keys that leads to it.
fn documented_defaults(schema: &serde_json::Value) -> Vec<(String, serde_json::Value)> {
    fn walk(value: &serde_json::Value, path: &str, found: &mut Vec<(String, serde_json::Value)>) {
        match value {
            serde_json::Value::Object(fields) => {
                for (key, child) in fields {
                    let here = format!("{path}/{key}");
                    if key == "default" {
                        found.push((path.to_string(), child.clone()));
                    } else {
                        walk(child, &here, found);
                    }
                }
            }
            serde_json::Value::Array(items) => {
                for (index, child) in items.iter().enumerate() {
                    walk(child, &format!("{path}/{index}"), found);
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    walk(schema, "", &mut found);
    found
}

/// What the code uses for each documented key when `hub.toml` leaves it unset.
fn code_defaults() -> Vec<(&'static str, serde_json::Value)> {
    let hub_toml = toml::parse(
        "[credentials]\ngithub_token = \"tok\"\ngithub_username = \"user\"\n\n\
         [[project]]\nrepo = \"org/a\"\n[[project.workflow]]\nname = \"github-prs\"\n",
    )
    .unwrap();
    let WorkflowConfig::GithubPrs {
        teammates_only,
        auto_review,
        ..
    } = hub_toml.project[0].workflow[0].clone()
    else {
        panic!("the github-prs workflow did not parse as one");
    };
    let projects = crate::Projects::resolve(hub_toml.project).unwrap();
    let max_sessions = crate::auto_review::resolve(&hub_toml.prs, &projects)
        .unwrap()
        .max_sessions()
        .get();
    vec![
        (
            "/definitions/workflow_github_prs/properties/teammates_only",
            serde_json::Value::from(teammates_only),
        ),
        (
            "/definitions/workflow_github_prs/properties/auto_review",
            serde_json::Value::from(auto_review),
        ),
        (
            "/properties/prs/properties/auto_review_max_sessions",
            serde_json::Value::from(max_sessions),
        ),
    ]
}

/// The schema tells a user what an unset key means, so each default it states is the one the
/// code applies. A default the code table does not name fails too, so a new key cannot skip this.
#[test]
fn every_default_the_schema_documents_is_the_default_the_code_uses() {
    let schema: serde_json::Value = serde_json::from_str(SCHEMA).unwrap();
    let code = code_defaults();
    let documented = documented_defaults(&schema);
    assert!(
        !documented.is_empty(),
        "found no default in the schema, so this check cannot be trusted"
    );
    for (path, documented_value) in &documented {
        let Some((_, code_value)) = code.iter().find(|(key, _)| key == path) else {
            panic!("the schema documents a default at {path} that this test does not check");
        };
        assert_eq!(
            documented_value, code_value,
            "the schema's default at {path} is not the code's"
        );
    }
}
