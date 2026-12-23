//! Concurrent row edits by people and agents. An edit may change a cell when
//! the cell still holds the value its author read.

use app::{
    domains::{
        events::{Causality, EventLog},
        tables_lists::{
            AgentRunEdit, Editor,
            rows::{self, CellEdit, RowBase, RowConflict},
        },
    },
    http::auth::runtime_facts,
    models::workspace_scope::WorkspaceScope,
};
use laravel::{http::StatusCode, str::Uuid, testing::prelude::*};
use serde_json::{Value, json};

use super::{Browser, agent_run, conforms, text};

const ROW: &str = "/tables/{table}/rows/{row}";

/// A table with a status and an owner column, and one row.
struct Sheet {
    api: Browser,
    status: String,
    owner: String,
    row: Value,
}

impl Sheet {
    async fn new(app: Application) -> Self {
        let api = Browser::owner(app).await;
        let columns = json!([{"name":"Status"}, {"name":"Owner"}]);
        let body = json!({"name":"Deals", "columns":columns});
        let table = text(&api.simple("post", "/tables", 201, body).await, "id");
        let columns = api
            .call(
                "get",
                &format!("/tables/{table}/columns"),
                "/tables/{table}/columns",
                200,
                Value::Null,
            )
            .await;
        let status = text(&columns["data"][0], "id");
        let owner = text(&columns["data"][1], "id");
        let row = api
            .call(
                "post",
                &format!("/tables/{table}/rows"),
                "/tables/{table}/rows",
                201,
                json!({"data":{status.clone():"Open", owner.clone():"Ada"}}),
            )
            .await;
        Self {
            api,
            status,
            owner,
            row,
        }
    }

    fn path(&self) -> String {
        format!(
            "/tables/{}/rows/{}",
            text(&self.row, "table_id"),
            text(&self.row, "id")
        )
    }

    async fn read(&self) -> Value {
        self.api
            .call("get", &self.path(), ROW, 200, Value::Null)
            .await
    }

    /// Save cells as a person who read the row at `version`.
    async fn save(&self, version: &Value, status: u16, body: Value) -> Value {
        let version = version["version"].as_str().unwrap();
        self.api.edit_row(&self.row, version, status, body).await
    }
}

#[laravel::test]
async fn edits_to_different_cells_merge_and_the_same_cell_conflicts(app: Application) {
    let sheet = Sheet::new(app).await;
    let (status, owner) = (sheet.status.as_str(), sheet.owner.as_str());
    let first = sheet.row.clone();
    let won = json!({"data":{status:"Won"}});

    let second = sheet.save(&first, 200, won.clone()).await;
    assert_ne!(second["version"], first["version"]);
    let merged = sheet
        .save(&first, 200, json!({"data":{owner:"Grace"}}))
        .await;
    assert_eq!(merged["data"], json!({status:"Won", owner:"Grace"}));

    // Nothing is saved, and the answer has the values to choose from.
    let lost = json!({"data":{status:"Lost", owner:"Grace"}});
    let conflict = sheet.save(&first, 412, lost.clone()).await;
    assert_eq!(conflict["code"], "precondition_failed");
    assert_eq!(conflict["conflicts"], json!([status]));
    assert_eq!(conflict["current"], merged);
    assert_eq!(sheet.read().await, merged);

    // A client that lost the answer to a saved edit can send it again.
    assert_eq!(sheet.save(&first, 200, won).await, merged);

    // A replacement covers the cells it leaves out.
    let replace = json!({"data":{status:"Won"}, "replace":true});
    let conflict = sheet.save(&first, 412, replace.clone()).await;
    assert_eq!(conflict["conflicts"], json!([owner]));
    let replaced = sheet.save(&conflict["current"], 200, replace).await;
    assert_eq!(replaced["data"], json!({status:"Won"}));

    // With the current version the author has seen the value they replace.
    let chosen = sheet.save(&replaced, 200, lost).await;
    assert_eq!(chosen["data"], json!({status:"Lost", owner:"Grace"}));
}

#[laravel::test]
async fn an_edit_needs_the_version_it_is_based_on(app: Application) {
    let sheet = Sheet::new(app).await;
    let body = json!({"data":{sheet.status.clone():"Won"}});
    let template = format!("/workspaces/{{workspace}}{ROW}");
    let send = async |tag: Option<String>, status| {
        let mut request = sheet.api.request("patch", &sheet.path());
        if let Some(tag) = tag {
            request = request.header("if-match", tag);
        }
        let response = request.json(body.clone()).await;
        conforms(&response, "patch", &template, status);
        response.json()
    };
    assert_eq!(send(None, 428).await["code"], "precondition_required");
    let version = text(&sheet.row, "version");
    for tag in [
        version.clone(),
        format!("W/\"{version}\""),
        "\"1\"".into(),
        "*".into(),
    ] {
        let refused = send(Some(tag.clone()), 422).await;
        assert!(refused["errors"]["if_match"].is_array(), "{tag}: {refused}");
    }
    // A version this row never had proves nothing about what was read.
    send(Some(format!("\"{}\"", Uuid::new_v4())), 412).await;
    assert_eq!(sheet.read().await, sheet.row);

    let response = sheet.api.request("get", &sheet.path()).await;
    response.assert_header("etag", &format!("\"{version}\""));
}

#[laravel::test]
async fn trash_and_restore_do_not_hide_a_newer_edit(app: Application) {
    let sheet = Sheet::new(app).await;
    let (status, owner) = (sheet.status.as_str(), sheet.owner.as_str());
    let first = sheet.row.clone();
    let second = sheet
        .save(&first, 200, json!({"data":{status:"Won"}}))
        .await;
    let api = &sheet.api;
    api.call("delete", &sheet.path(), ROW, 204, Value::Null)
        .await;
    let restored = api
        .call(
            "post",
            &format!("{}/restore", sheet.path()),
            "/tables/{table}/rows/{row}/restore",
            200,
            Value::Null,
        )
        .await;
    assert_ne!(restored["version"], second["version"]);
    assert_eq!(restored["data"], second["data"]);

    let lost = json!({"data":{status:"Lost"}});
    let conflict = sheet.save(&first, 412, lost.clone()).await;
    assert_eq!(conflict["conflicts"], json!([status]));
    sheet
        .save(&first, 200, json!({"data":{owner:"Grace"}}))
        .await;
    // The cell did not change since this version, only the row's place.
    sheet.save(&second, 200, lost).await;
}

#[laravel::test]
async fn a_row_without_history_has_a_version(app: Application) {
    let sheet = Sheet::new(app).await;
    let id = Uuid::parse_str(&text(&sheet.row, "id")).unwrap();
    laravel::db::query!("DELETE FROM data_table_row_versions WHERE row_id = {id}")
        .statement()
        .await
        .unwrap();
    let status = sheet.status.as_str();
    let first = sheet.read().await;
    sheet
        .save(&first, 200, json!({"data":{status:"Won"}}))
        .await;
    let conflict = sheet
        .save(&first, 412, json!({"data":{status:"Lost"}}))
        .await;
    assert_eq!(conflict["conflicts"], json!([status]));
}

#[laravel::test]
async fn a_person_wins_over_an_agent(app: Application) {
    let sheet = Sheet::new(app).await;
    let (status, owner) = (sheet.status.as_str(), sheet.owner.as_str());
    let scope = WorkspaceScope::new(Uuid::parse_str(&sheet.api.tenant).unwrap());
    let agent = "deals-agent";
    let run_id = agent_run(&sheet.api, agent).await;
    let facts = runtime_facts(&scope, agent, Some(&sheet.api.actor))
        .await
        .unwrap();
    let log = EventLog::default();
    let edit = AgentRunEdit {
        run_id,
        on_behalf_of: Some(&sheet.api.actor),
        causality: Causality::root(),
        tool_policy: Default::default(),
    };
    let editor = Editor::agent(scope, agent, &facts, edit, &log);
    let id = |field| Uuid::parse_str(&text(&sheet.row, field)).unwrap();
    let as_agent = async |version: &Value, data: Value| {
        rows::update_row(
            &editor,
            id("table_id"),
            id("id"),
            data.as_object().unwrap().clone(),
            CellEdit::Merge,
            RowBase::Version(version["version"].as_str().unwrap().parse().unwrap()),
        )
        .await
    };

    // Only an agent changed the cell since the person read it.
    let first = sheet.row.clone();
    as_agent(&first, json!({status:"Qualified"})).await.unwrap();
    let qualified = sheet.read().await;
    let won = sheet
        .save(&first, 200, json!({"data":{status:"Won"}}))
        .await;
    assert_eq!(won["data"][status], "Won");

    // The agent read the row before the person's edit.
    let refused = as_agent(&qualified, json!({status:"Lost"}))
        .await
        .unwrap_err();
    assert_eq!(refused.status(), StatusCode::PRECONDITION_FAILED);
    let conflict = refused.downcast_ref::<RowConflict>().unwrap();
    assert_eq!(conflict.columns, [status]);
    assert_eq!(sheet.read().await, won);
    as_agent(&qualified, json!({owner:"Grace"})).await.unwrap();

    // An agent's later edit does not hide the edit of another person.
    let reviewed = sheet.read().await;
    as_agent(&reviewed, json!({status:"Paid"})).await.unwrap();
    let conflict = sheet
        .save(&first, 412, json!({"data":{status:"Lost"}}))
        .await;
    assert_eq!(conflict["conflicts"], json!([status]));
    assert_eq!(
        conflict["current"]["data"],
        json!({status:"Paid", owner:"Grace"})
    );
}
