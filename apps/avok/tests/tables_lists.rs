//! Exercise every tables-lists operation through the same authenticated
//! boundary the standalone SPA uses.

use std::{cell::Cell, collections::BTreeMap, rc::Rc};

use laravel::{
    http::Method,
    str::Uuid,
    testing::{TestResponse, prelude::*},
};
use serde_json::{Value, json};

#[path = "support/identity.rs"]
mod identity;
#[path = "support/openapi.rs"]
mod openapi;
#[path = "tables_lists/row_rules.rs"]
mod row_rules;
#[path = "tables_lists/row_versions.rs"]
mod row_versions;
use openapi::assert_response as conforms;

struct Browser {
    app: Application,
    session: Rc<TestResponse>,
    tenant: String,
    actor: String,
    sequence: Cell<u16>,
}

impl Browser {
    async fn owner(app: Application) -> Self {
        let csrf = app.get("/api/v1/auth/csrf").await;
        let session = app
            .post("/api/v1/setup")
            .with_cookies_from(&csrf)
            .header("x-xsrf-token", csrf.cookie("XSRF-TOKEN").unwrap())
            .json(json!({
                "name": "Ada", "email": "ada@example.test", "workspace_name": "Office",
                "password": "test-password", "password_confirmation": "test-password"
            }))
            .await;
        session.assert_status(201);
        let document = session.json();
        Self {
            app,
            session: Rc::new(session),
            tenant: text(&document["workspace"], "id"),
            actor: text(&document["me"]["user"], "id"),
            sequence: Cell::new(0),
        }
    }

    fn request(&self, method: &str, path: &str) -> laravel::testing::TestRequest {
        let key = self.sequence.get() + 1;
        self.sequence.set(key);
        self.app
            .request(
                method.to_uppercase().parse::<Method>().unwrap(),
                format!("/api/v1/workspaces/{}{path}", self.tenant),
            )
            .with_cookies_from(&self.session)
            .header("x-xsrf-token", self.session.cookie("XSRF-TOKEN").unwrap())
            .header("idempotency-key", format!("case-{key}"))
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        template: &str,
        status: u16,
        body: Value,
    ) -> Value {
        let response = self.request(method, path).json(body).await;
        conforms(
            &response,
            method,
            &format!("/workspaces/{{workspace}}{template}"),
            status,
        );
        if status == 204 {
            Value::Null
        } else {
            response.json()
        }
    }

    /// Edit a row that was read at `version`.
    async fn edit_row(&self, row: &Value, version: &str, status: u16, body: Value) -> Value {
        let path = format!("/tables/{}/rows/{}", text(row, "table_id"), text(row, "id"));
        let response = self
            .request("patch", &path)
            .header("if-match", format!("\"{version}\""))
            .json(body)
            .await;
        let template = "/workspaces/{workspace}/tables/{table}/rows/{row}";
        conforms(&response, "patch", template, status);
        response.json()
    }

    async fn simple(&self, method: &str, path: &str, status: u16, body: Value) -> Value {
        self.call(method, path, path, status, body).await
    }
}

fn text(value: &Value, key: &str) -> String {
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("missing {key} in {value}"))
        .to_owned()
}

/// Give a new agent one running task for the workspace owner.
async fn agent_run(api: &Browser, agent: &str) -> Uuid {
    let tenant = Uuid::parse_str(&api.tenant).unwrap();
    let human = &api.actor;
    let run = Uuid::new_v4();
    let task = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO users (id,name,type,workspace_id) VALUES ({agent},'Inventory Agent','agent',{tenant})"
    ).statement().await.unwrap();
    laravel::db::query!(
        "INSERT INTO tasks (id,workspace_id,title,description,requester_id) VALUES ({task},{tenant},'Inventory edit','',{human})"
    ).statement().await.unwrap();
    laravel::db::query!(
        "INSERT INTO agent_runs (id,workspace_id,task_id,agent_id,kind,status)
         VALUES ({run},{tenant},{task},{agent},'task','running')"
    )
    .statement()
    .await
    .unwrap();
    run
}

#[laravel::test]
async fn table_schema_rows_history_and_trash(app: Application) {
    // Includes atomic multi-target operations, stable reverse cursors and
    // preservation of row trash when restoring the table definition.
    let api = Browser::owner(app).await;
    let table = api
        .simple(
            "post",
            "/tables",
            201,
            json!({"name":"Inventory", "columns":[{"name":"Asset"}]}),
        )
        .await;
    let id = text(&table, "id");
    let base = format!("/tables/{id}");
    let root = "/tables/{table}";
    assert_eq!(
        api.simple("get", "/tables", 200, json!(null)).await["data"][0]["id"],
        id
    );
    api.call("get", &base, root, 200, json!(null)).await;
    api.call("patch", &base, root, 200, json!({"description": "On hand"}))
        .await;

    let columns = format!("{base}/columns");
    let column = text(
        &api.call("get", &columns, "/tables/{table}/columns", 200, json!(null))
            .await["data"][0],
        "id",
    );
    let extra = text(
        &api.call(
            "post",
            &columns,
            "/tables/{table}/columns",
            201,
            json!({"name":"Quantity", "type":"number"}),
        )
        .await,
        "id",
    );
    api.call(
        "put",
        &format!("{columns}/order"),
        "/tables/{table}/columns/order",
        204,
        json!({"positions":[{"id":extra, "position":0},{"id":column, "position":1}]}),
    )
    .await;
    let column_path = format!("{columns}/{extra}");
    let column_template = "/tables/{table}/columns/{column}";
    api.call("get", &column_path, column_template, 200, json!(null))
        .await;
    api.call(
        "patch",
        &column_path,
        column_template,
        200,
        json!({"required":true}),
    )
    .await;
    api.call("delete", &column_path, column_template, 204, json!(null))
        .await;

    let views = format!("{base}/views");
    let view = text(
        &api.call(
            "post",
            &views,
            "/tables/{table}/views",
            201,
            json!({"name":"Cards","type":"gallery","config":{"title_column_id":column}}),
        )
        .await,
        "id",
    );
    let view_path = format!("{views}/{view}");
    let view_template = "/tables/{table}/views/{view}";
    assert_eq!(
        api.call("get", &view_path, view_template, 200, json!(null))
            .await["config"]["title_column_id"],
        column
    );
    api.call(
        "patch",
        &view_path,
        view_template,
        200,
        json!({"name":"Assets"}),
    )
    .await;

    let rows = format!("{base}/rows");
    let collection = "/tables/{table}/rows";
    let row = text(
        &api.call(
            "post",
            &rows,
            collection,
            201,
            json!({"data": {column.clone():"Laptop"}}),
        )
        .await,
        "id",
    );
    let bulk = format!("{rows}/bulk-create");
    let batch = text(
        &api.call(
            "post",
            &bulk,
            "/tables/{table}/rows/bulk-create",
            201,
            json!({"rows":[{"data":{column.clone():"Charger"}}]}),
        )
        .await["rows"][0],
        "id",
    );
    assert_eq!(
        api.simple("get", "/tables/stats", 200, json!(null)).await["data"][0]["row_count"],
        2
    );
    let list_page = |query: String| {
        let path = format!("{rows}?{query}");
        let api = &api;
        async move { api.call("get", &path, collection, 200, json!(null)).await }
    };
    let first = api
        .call(
            "get",
            &format!("{rows}?limit=1"),
            collection,
            200,
            json!(null),
        )
        .await;
    let next = text(&first["meta"], "next_cursor");
    let second = list_page(format!("limit=1&cursor={next}")).await;
    let previous = text(&second["meta"], "prev_cursor");
    assert_eq!(list_page(format!("limit=1&cursor={previous}")).await, first);
    assert_eq!(
        list_page("search=CHARGE".into()).await["data"][0]["id"],
        batch
    );

    let row_path = format!("{rows}/{row}");
    let row_template = "/tables/{table}/rows/{row}";
    let read = api
        .call("get", &row_path, row_template, 200, json!(null))
        .await;
    api.edit_row(
        &read,
        &text(&read, "version"),
        200,
        json!({"data":{column.clone():"Monitor"}}),
    )
    .await;
    api.call(
        "post",
        &format!("{rows}/bulk-trash"),
        "/tables/{table}/rows/bulk-trash",
        404,
        json!({"row_ids":[batch, Uuid::new_v4()]}),
    )
    .await;
    assert_eq!(
        list_page("search=CHARGE".into()).await["data"][0]["id"],
        batch
    );
    api.call(
        "post",
        &format!("{rows}/bulk-trash"),
        "/tables/{table}/rows/bulk-trash",
        204,
        json!({"row_ids":[batch]}),
    )
    .await;
    api.call("delete", &row_path, row_template, 204, json!(null))
        .await;
    api.call(
        "post",
        &format!("{row_path}/restore"),
        "/tables/{table}/rows/{row}/restore",
        200,
        json!(null),
    )
    .await;
    let row_id = Uuid::parse_str(&row).unwrap();
    let versions = laravel::db::query!(
        "SELECT count(*)::bigint FROM data_table_row_versions WHERE row_id = {row_id}"
    )
    .scalar::<i64>()
    .await
    .unwrap();
    assert_eq!(versions, Some(4));

    let copy = text(
        &api.call(
            "post",
            &format!("{base}/duplicate"),
            "/tables/{table}/duplicate",
            201,
            json!(null),
        )
        .await,
        "id",
    );
    let copied = api
        .call(
            "get",
            &format!("/tables/{copy}/views"),
            "/tables/{table}/views",
            200,
            json!(null),
        )
        .await;
    let new_column = text(&copied["data"][0]["config"], "title_column_id");
    assert_ne!(new_column, column);
    api.call(
        "get",
        &format!("/tables/{copy}/rows/{row}"),
        row_template,
        404,
        json!(null),
    )
    .await;

    api.call("delete", &base, root, 204, json!(null)).await;
    api.call("get", &row_path, row_template, 404, json!(null))
        .await;
    assert_eq!(
        api.simple("get", "/tables/trash", 200, json!(null)).await["data"][0]["id"],
        id
    );
    api.call(
        "post",
        &format!("{base}/restore"),
        "/tables/{table}/restore",
        204,
        json!(null),
    )
    .await;
    assert_eq!(
        list_page("state=trashed".into()).await["data"][0]["id"],
        batch
    );
    api.call("delete", &view_path, view_template, 204, json!(null))
        .await;
    api.call("delete", &base, root, 204, json!(null)).await;
    api.call(
        "delete",
        &format!("{base}/purge"),
        "/tables/{table}/purge",
        204,
        json!(null),
    )
    .await;

    let workspace_id = Uuid::parse_str(&api.tenant).unwrap();
    let event_types = laravel::db::query!(
        "SELECT type FROM workspace_events WHERE workspace_id = {workspace_id} AND route IS NOT NULL"
    ).select().await.unwrap().into_iter()
        .map(|row| row.try_get::<String>("type").unwrap()).collect::<Vec<_>>();
    for kind in [
        "table.row.created",
        "table.row.updated",
        "table.row.restored",
        "table.delete",
        "table.purge",
    ] {
        assert!(
            event_types.iter().any(|event| event == kind),
            "missing {kind}"
        );
    }
}

#[laravel::test]
async fn list_projects_statuses_comments_and_templates(app: Application) {
    // Trashing a project preserves independent child trash and status
    // replacement takes effect on both live and trashed items.
    let api = Browser::owner(app).await;
    let status_fields =
        |name, done| json!({"name":name, "color":"neutral", "icon":"ph:circle", "is_done":done});
    let backlog = text(
        &api.simple(
            "post",
            "/list-statuses",
            201,
            status_fields("Backlog", false),
        )
        .await,
        "id",
    );
    let done = api
        .simple("post", "/list-statuses", 201, status_fields("Done", true))
        .await;
    let done_key = text(&done, "id");
    api.call(
        "patch",
        &format!("/list-statuses/{backlog}"),
        "/list-statuses/{status}",
        200,
        json!({"is_default":true}),
    )
    .await;
    api.simple(
        "put",
        "/list-statuses/order",
        204,
        json!({"positions":[{"id":done_key, "position":10}]}),
    )
    .await;
    assert_eq!(
        api.call(
            "get",
            &format!("/list-statuses/{done_key}"),
            "/list-statuses/{status}",
            200,
            json!(null)
        )
        .await["position"],
        10
    );
    api.simple("get", "/list-statuses", 200, json!(null)).await;

    let project = text(
        &api.simple(
            "post",
            "/list-items",
            201,
            json!({"title":"Launch","is_folder":true}),
        )
        .await,
        "id",
    );
    api.simple("post", "/list-items", 422, json!({"title":"Orphan"}))
        .await;
    api.call(
        "patch",
        &format!("/list-items/{project}"),
        "/list-items/{item}",
        422,
        json!({"parent_id":project}),
    )
    .await;
    let item = text(
        &api.simple(
            "post",
            "/list-items",
            201,
            json!({"title":"Review","parent_id":project}),
        )
        .await,
        "id",
    );
    let path = format!("/list-items/{item}");
    let template = "/list-items/{item}";
    api.call(
        "patch",
        &path,
        template,
        200,
        json!({"assignee_id":api.actor,"collaborator_ids":[api.actor]}),
    )
    .await;
    api.simple(
        "put",
        "/list-items/order",
        204,
        json!({"positions":[{"id":item,"position":9,"status":"done"}]}),
    )
    .await;
    let row = api.call("get", &path, template, 200, json!(null)).await;
    assert_eq!(row["position"], 9);
    assert!(!row["completed_at"].is_null());

    let comments = format!("{path}/comments");
    let comment = text(
        &api.call(
            "post",
            &comments,
            "/list-items/{item}/comments",
            201,
            json!({"content":"Reviewed"}),
        )
        .await,
        "id",
    );
    api.call(
        "post",
        &comments,
        "/list-items/{item}/comments",
        201,
        json!({"content":"Thanks","parent_id":comment}),
    )
    .await;
    assert_eq!(
        api.call(
            "get",
            &format!("{comments}?limit=1"),
            "/list-items/{item}/comments",
            200,
            json!(null)
        )
        .await["meta"]["has_more"],
        true
    );
    let comment_path = format!("{comments}/{comment}");
    let comment_schema = "/list-items/{item}/comments/{comment}";
    assert_eq!(
        api.call("get", &comment_path, comment_schema, 200, json!(null))
            .await["author_id"],
        api.actor
    );
    api.call("delete", &comment_path, comment_schema, 204, json!(null))
        .await;

    let template_id = text(
        &api.simple(
            "post",
            "/list-templates",
            201,
            json!({"name":"Review","default_title":"Review copy","estimated_cost":1.25}),
        )
        .await,
        "id",
    );
    let template_path = format!("/list-templates/{template_id}");
    api.call(
        "patch",
        &template_path,
        "/list-templates/{template}",
        200,
        json!({"default_priority":"high"}),
    )
    .await;
    api.simple("get", "/list-templates", 200, json!(null)).await;
    assert_eq!(
        api.call(
            "post",
            &format!("{template_path}/items"),
            "/list-templates/{template}/items",
            201,
            json!({"parent_id":project})
        )
        .await["priority"],
        "high"
    );
    assert_eq!(
        api.call(
            "get",
            &template_path,
            "/list-templates/{template}",
            200,
            json!(null)
        )
        .await["usage_count"],
        1
    );
    api.call(
        "delete",
        &template_path,
        "/list-templates/{template}",
        204,
        json!(null),
    )
    .await;

    let project_path = format!("/list-items/{project}");
    api.call("delete", &project_path, template, 204, json!(null))
        .await;
    assert_eq!(
        api.call(
            "get",
            "/list-items?state=trashed",
            "/list-items",
            200,
            json!(null)
        )
        .await["data"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    api.call(
        "delete",
        &format!("/list-statuses/{done_key}?replacement_status=backlog"),
        "/list-statuses/{status}",
        204,
        json!(null),
    )
    .await;
    api.call(
        "post",
        &format!("{project_path}/restore"),
        "/list-items/{item}/restore",
        200,
        json!(null),
    )
    .await;
    assert_eq!(
        api.call("get", &path, template, 200, json!(null)).await["status"],
        "backlog"
    );
    api.simple("get", "/list-assignees", 200, json!(null)).await;
    api.simple("get", "/list-channels", 200, json!(null)).await;
}

/// The server sets the author from the session, and every person or channel in
/// an input must belong to the workspace of the route.
#[laravel::test]
async fn attribution_and_references_stay_inside_the_workspace(app: Application) {
    let api = Browser::owner(app).await;
    let workspace: Uuid = api.tenant.parse().unwrap();
    let foreign = Uuid::new_v4();
    identity::actor_in_workspace("colleague", workspace, "member")
        .await
        .unwrap();
    identity::actor_in_workspace("outsider", foreign, "member")
        .await
        .unwrap();
    laravel::db::query!(
        "INSERT INTO channels (id, name, type, workspace_id)
         VALUES ('foreign-channel', 'Foreign', 'public', {foreign})"
    )
    .insert()
    .await
    .unwrap();

    let table = api
        .simple(
            "post",
            "/tables",
            201,
            json!({"name":"Inventory", "columns":[{"name":"Asset"}], "created_by":"colleague"}),
        )
        .await;
    assert_eq!(table["created_by"], api.actor);
    let rows = format!("/tables/{}/rows", text(&table, "id"));
    let row = api
        .call(
            "post",
            &rows,
            "/tables/{table}/rows",
            201,
            json!({"data":{}, "created_by":"colleague"}),
        )
        .await;
    assert_eq!(row["created_by"], api.actor);
    let batch = api
        .call(
            "post",
            &format!("{rows}/bulk-create"),
            "/tables/{table}/rows/bulk-create",
            201,
            json!({"rows":[{"data":{}, "created_by":"colleague"}], "created_by":"colleague"}),
        )
        .await;
    assert_eq!(batch["rows"][0]["created_by"], api.actor);

    let project = api
        .simple(
            "post",
            "/list-items",
            201,
            json!({"title":"Launch", "is_folder":true, "creator_id":"colleague"}),
        )
        .await;
    assert_eq!(project["creator_id"], api.actor);
    let project = text(&project, "id");
    let comment = api
        .call(
            "post",
            &format!("/list-items/{project}/comments"),
            "/list-items/{item}/comments",
            201,
            json!({"content":"Reviewed", "author_id":"colleague"}),
        )
        .await;
    assert_eq!(comment["author_id"], api.actor);
    let template = api
        .simple(
            "post",
            "/list-templates",
            201,
            json!({"name":"Review", "default_title":"Review copy",
                "created_by":"colleague", "created_by_id":"colleague"}),
        )
        .await;
    assert_eq!(template["created_by"], api.actor);

    for reference in [
        json!({"assignee_id":"outsider"}),
        json!({"collaborator_ids":["colleague", "outsider"]}),
        json!({"channel_id":"foreign-channel"}),
    ] {
        let mut draft = json!({"title":"Review", "parent_id":project});
        draft
            .as_object_mut()
            .unwrap()
            .extend(reference.as_object().unwrap().clone());
        api.simple("post", "/list-items", 404, draft).await;
        api.call(
            "patch",
            &format!("/list-items/{project}"),
            "/list-items/{item}",
            404,
            reference,
        )
        .await;
    }
    api.simple(
        "post",
        "/list-templates",
        404,
        json!({"name":"Second", "default_title":"Review copy", "default_assignee_id":"outsider"}),
    )
    .await;
    for (collection, count) in [("/list-items", 1), ("/list-templates", 1)] {
        let page = api.simple("get", collection, 200, json!(null)).await;
        assert_eq!(
            page["data"].as_array().unwrap().len(),
            count,
            "{collection}"
        );
    }
}

#[laravel::test]
async fn import_export_and_retry(app: Application) {
    let api = Browser::owner(app).await;
    let input = json!({"name":"Inventory", "columns":[{"name":"Asset"}]});
    let request = || {
        api.request("post", "/tables")
            .header("idempotency-key", "create-inventory")
    };
    let one = request().json(&input).await;
    let two = request().json(&input).await;
    assert_eq!(one.json(), two.json());
    request()
        .json(json!({"name":"Different"}))
        .await
        .assert_status(409);
    let id = text(&one.json(), "id");
    let base = format!("/tables/{id}");
    let upload = |format: &str, bytes: &str| {
        let payload = format!(
            "--fixture\r\nContent-Disposition: form-data; name=\"format\"\r\n\r\n{format}\r\n--fixture\r\nContent-Disposition: form-data; name=\"file\"; filename=\"rows.{format}\"\r\nContent-Type: application/octet-stream\r\n\r\n{bytes}\r\n--fixture--\r\n"
        );
        api.request("post", &format!("{base}/import"))
            .header("content-type", "multipart/form-data; boundary=fixture")
            .body(payload)
    };
    let imported = upload("csv", "Asset\nMonitor\n").await;
    conforms(
        &imported,
        "post",
        "/workspaces/{workspace}/tables/{table}/import",
        200,
    )
    .assert_json_path("imported_count", 1);
    let columns = api
        .call(
            "get",
            &format!("{base}/columns"),
            "/tables/{table}/columns",
            200,
            json!(null),
        )
        .await;
    let column = text(&columns["data"][0], "id");
    let invalid = format!(r#"[{{"{column}":"Charger"}},null]"#);
    upload("json", &invalid).await.assert_status(422);
    let download = api
        .request("get", &format!("{base}/export?format=csv"))
        .await;
    download.assert_status(200);
    for header in ["content-disposition", "cache-control", "referrer-policy"] {
        assert!(download.header(header).is_some());
    }
    assert_eq!(download.text(), "Asset\nMonitor\n");

    let download = api
        .request("get", &format!("{base}/export?format=json"))
        .await;
    conforms(
        &download,
        "get",
        "/workspaces/{workspace}/tables/{table}/export",
        200,
    )
    .assert_json_path("rows.0.data", json!({column.clone(): "Monitor"}));

    let response = api
        .call(
            "post",
            &format!("{base}/export/download-url"),
            "/tables/{table}/export/download-url",
            200,
            json!({"format":"json"}),
        )
        .await;
    let url = text(&response, "url");
    let signed = api.app.get(&url).await;
    conforms(
        &signed,
        "get",
        "/workspaces/{workspace}/tables/{table}/export/signed",
        200,
    );
    assert_eq!(signed.json()["rows"].as_array().unwrap().len(), 1);
    api.app
        .get(format!("{url}&tampered=1"))
        .await
        .assert_status(403);
    let tenant = Uuid::parse_str(&api.tenant).unwrap();
    let owner = &api.actor;
    laravel::db::query!(
        "DELETE FROM workspace_members WHERE workspace_id = {tenant} AND user_id = {owner}"
    )
    .statement()
    .await
    .unwrap();
    api.app.get(&url).await.assert_status(404);
}

fn area_paths() -> Vec<(&'static str, String)> {
    let parameters = [
        "table", "column", "row", "view", "item", "comment", "status", "template",
    ];
    let placeholders: BTreeMap<_, _> = parameters
        .into_iter()
        .map(|name| (format!("{{{name}}}"), Uuid::new_v4()))
        .collect();
    openapi::operations(&["Tables", "Lists"])
        .into_iter()
        .filter_map(|(method, path)| {
            if path.ends_with("/export/signed") {
                return None;
            }
            let mut path = path
                .strip_prefix("/workspaces/{workspace}")
                .unwrap()
                .to_owned();
            for (placeholder, key) in &placeholders {
                path = path.replace(placeholder, &key.to_string());
            }
            Some((method, path))
        })
        .collect()
}

#[laravel::test]
async fn all_routes_guard_workspace_before_child_resolution(app: Application) {
    // Invalid child IDs or bodies never bypass the path workspace boundary.
    let api = Browser::owner(app).await;
    let outsider = Uuid::new_v4();
    let anonymous = api.app.get("/api/v1/auth/csrf").await;
    let paths = area_paths();
    assert_eq!(paths.len(), 58);
    for (method, path) in paths {
        let joined = format!("/api/v1/workspaces/{outsider}{path}");
        let method = method.to_uppercase().parse::<Method>().unwrap();
        api.app
            .request(method.clone(), &joined)
            .with_ip([192, 0, 2, 2])
            .with_cookies_from(&anonymous)
            .header("x-xsrf-token", anonymous.cookie("XSRF-TOKEN").unwrap())
            .await
            .assert_status(401)
            .assert_json_path("code", "unauthenticated");
        api.app
            .request(method, &joined)
            .with_cookies_from(&api.session)
            .header("x-xsrf-token", api.session.cookie("XSRF-TOKEN").unwrap())
            .await
            .assert_status(404)
            .assert_json_path("code", "not_found");
    }
}

#[laravel::test]
async fn viewer_cannot_mutate_area_resources_but_can_issue_export_urls(app: Application) {
    let api = Browser::owner(app).await;
    let table = text(
        &api.simple("post", "/tables", 201, json!({"name":"Inventory"}))
            .await,
        "id",
    );
    let tenant = Uuid::parse_str(&api.tenant).unwrap();
    let owner = &api.actor;
    laravel::db::query!("UPDATE workspaces SET owner_id = NULL WHERE id = {tenant}")
        .statement()
        .await
        .unwrap();
    laravel::db::query!(
        "UPDATE workspace_members SET role = 'viewer' WHERE workspace_id = {tenant} AND user_id = {owner}"
    ).statement().await.unwrap();
    for (method, path) in area_paths() {
        if method != "get" && !path.ends_with("/export/download-url") {
            api.request(method, &path)
                .await
                .assert_status(403)
                .assert_json_path("code", "role_read_only");
        }
    }
    api.call(
        "post",
        &format!("/tables/{table}/export/download-url"),
        "/tables/{table}/export/download-url",
        200,
        json!({"format":"json"}),
    )
    .await;
}

#[laravel::test]
async fn run_revert_preserves_human_row_edits(app: Application) {
    use app::{
        domains::{
            events::{Causality, EventLog},
            tables_lists::{
                AgentRunEdit, Editor, revert,
                rows::{self, CellEdit, RowBase},
            },
        },
        http::auth::{AuthorizedWorkspace, runtime_facts},
        models::workspace_scope::WorkspaceScope,
    };

    let api = Browser::owner(app).await;
    let tenant = Uuid::parse_str(&api.tenant).unwrap();
    let scope = WorkspaceScope::new(tenant);
    let agent = "inventory-agent";
    let run = agent_run(&api, agent).await;

    let table = text(
        &api.simple(
            "post",
            "/tables",
            201,
            json!({"name":"Inventory","columns":[{"name":"Asset"}]}),
        )
        .await,
        "id",
    );
    let table_id = Uuid::parse_str(&table).unwrap();
    let base = format!("/tables/{table}");
    let column = text(
        &api.call(
            "get",
            &format!("{base}/columns"),
            "/tables/{table}/columns",
            200,
            json!(null),
        )
        .await["data"][0],
        "id",
    );
    let log = EventLog::default();
    let facts = runtime_facts(&scope, agent, Some(&api.actor))
        .await
        .unwrap();
    let editor = Editor::agent(
        scope,
        agent,
        &facts,
        AgentRunEdit {
            run_id: run,
            on_behalf_of: Some(&api.actor),
            causality: Causality::root(),
            tool_policy: Default::default(),
        },
        &log,
    );

    let data = json!({column.clone(): "Agent created"});
    let edited = rows::create_row(&editor, table_id, data.as_object().unwrap().clone())
        .await
        .unwrap();
    let untouched = rows::create_row(&editor, table_id, data.as_object().unwrap().clone())
        .await
        .unwrap();
    let patch = format!("{base}/rows/{}", edited.id);
    api.edit_row(
        &json!({"id": edited.id, "table_id": table}),
        &edited.version.to_string(),
        200,
        json!({"data":{column.clone():"Human updated"}}),
    )
    .await;

    // An on-behalf-of viewer cannot gain write rights through the agent even
    // when the workspace's preset advertises reversible edits as allowed.
    let mut viewer = facts.clone();
    if let Some(opencompany_authz::facts::Actor::Human(human)) = viewer.actors.get_mut(&api.actor) {
        human.workspace_role = Some(opencompany_authz::facts::MemberRole::Viewer);
    }
    viewer.workspace.owner_id = None;
    let agent_for_viewer = Editor::agent(
        scope,
        agent,
        &viewer,
        AgentRunEdit {
            run_id: run,
            on_behalf_of: Some(&api.actor),
            causality: Causality::root(),
            tool_policy: Default::default(),
        },
        &log,
    );
    let denied = rows::update_row(
        &agent_for_viewer,
        table_id,
        edited.id,
        Default::default(),
        CellEdit::Replace,
        RowBase::Version(edited.version),
    )
    .await
    .err()
    .unwrap();
    assert_eq!(denied.status(), laravel::http::StatusCode::FORBIDDEN);

    let human = AuthorizedWorkspace::read_for_human(&api.actor, tenant)
        .await
        .unwrap();
    let human_editor = Editor::human(&human, &api.actor, &log);
    let outcome = revert::revert_run(&human_editor, run).await.unwrap();
    assert_eq!(outcome.reverted, 1);
    assert_eq!(outcome.conflicts[0].subject_id, edited.id.to_string());
    assert_eq!(
        revert::revert_run(&human_editor, run)
            .await
            .unwrap()
            .reverted,
        0
    );
    assert_eq!(
        api.call(
            "get",
            &patch,
            "/tables/{table}/rows/{row}",
            200,
            json!(null)
        )
        .await["data"][&column],
        "Human updated"
    );
    api.call(
        "get",
        &format!("{base}/rows/{}", untouched.id),
        "/tables/{table}/rows/{row}",
        404,
        json!(null),
    )
    .await;
}

#[laravel::test]
async fn validation_precedes_parent_resolution(app: Application) {
    let api = Browser::owner(app).await;
    let key = Uuid::new_v4().to_string();
    let cases = [
        ("post", "/tables", json!({"name":[]}), "name"),
        ("patch", "/tables/{table}", json!({"icon":[]}), "icon"),
        (
            "put",
            "/tables/{table}/columns/order",
            json!({"positions":[{"id":"invalid","position":0}]}),
            "positions.0.id",
        ),
        (
            "post",
            "/tables/{table}/rows",
            json!({"data":"invalid"}),
            "data",
        ),
        (
            "post",
            "/tables/{table}/rows/bulk-create",
            json!({"rows":[[]]}),
            "rows.0.data",
        ),
        (
            "post",
            "/tables/{table}/rows/bulk-trash",
            json!({"row_ids":["invalid"]}),
            "row_ids.0",
        ),
        (
            "patch",
            "/tables/{table}/views/{view}",
            json!({"config":{"group_by_column_id":"invalid"}}),
            "config.group_by_column_id",
        ),
        (
            "post",
            "/tables/{table}/import",
            json!({"format":"csv"}),
            "file",
        ),
        (
            "post",
            "/tables/{table}/export/download-url",
            json!({"format":"invalid"}),
            "format",
        ),
        (
            "patch",
            "/list-items/{item}",
            json!({"due_date":"tomorrow"}),
            "due_date",
        ),
        (
            "put",
            "/list-items/order",
            json!({"positions":[{"id":"item"}]}),
            "positions.0.position",
        ),
        (
            "patch",
            "/list-templates/{template}",
            json!({"estimated_cost":-2}),
            "estimated_cost",
        ),
        (
            "post",
            "/list-templates/{template}/items",
            json!({"title":"Item"}),
            "parent_id",
        ),
    ];
    for (method, template, body, field) in cases {
        let path = ["table", "view", "item", "template"]
            .into_iter()
            .fold(template.to_owned(), |path, name| {
                path.replace(&format!("{{{name}}}"), &key)
            });
        let result = api.call(method, &path, template, 422, body).await;
        assert!(
            result["errors"][field].is_array(),
            "missing validation error {field}: {result}"
        );
    }
    for template in [
        "/tables",
        "/tables/{table}/columns",
        "/list-items/{item}/comments",
        "/list-statuses",
        "/list-channels",
    ] {
        let path = template.replace("{table}", &key).replace("{item}", &key);
        let result = api
            .call(
                "get",
                &format!("{path}?limit=101"),
                template,
                422,
                Value::Null,
            )
            .await;
        assert!(result["errors"]["limit"].is_array());
    }
}

#[laravel::test]
async fn retention_honors_the_preset_and_cutoff(app: Application) {
    let api = Browser::owner(app).await;
    let workspace = Uuid::parse_str(&api.tenant).unwrap();
    let old = Uuid::new_v4();
    let recent = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO data_tables (id,workspace_id,name,deleted_at)
         VALUES ({old},{workspace},'Expired',CURRENT_TIMESTAMP - INTERVAL '31 days'),
                ({recent},{workspace},'Recent',CURRENT_TIMESTAMP - INTERVAL '29 days')"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!("UPDATE workspaces SET governance_preset='team' WHERE id={workspace}")
        .statement()
        .await
        .unwrap();
    let path = format!("/tables/{old}/purge");
    let pending = api
        .call("delete", &path, "/tables/{table}/purge", 202, Value::Null)
        .await;
    assert_eq!(pending["approval"]["purge"]["area"], "tables");
    let approval_id = text(&pending["approval"], "id");
    let duplicate = api
        .call("delete", &path, "/tables/{table}/purge", 202, Value::Null)
        .await;
    assert_eq!(duplicate["approval"]["id"], approval_id);
    api.app
        .command("tables:purge-expired")
        .await
        .assert_successful();
    let trash = api.simple("get", "/tables/trash", 200, Value::Null).await;
    let entries = trash["data"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    let expired = entries
        .iter()
        .find(|row| row["id"] == old.to_string())
        .unwrap();
    assert_eq!(expired["expired_awaiting_purge_approval"], true);
    assert_eq!(expired["purge_approval_id"], approval_id);

    laravel::db::query!("UPDATE workspaces SET governance_preset='personal' WHERE id={workspace}")
        .statement()
        .await
        .unwrap();
    api.app
        .command("tables:purge-expired")
        .await
        .assert_successful();
    let response = api.simple("get", "/tables/trash", 200, Value::Null).await;
    assert_eq!(response["data"].as_array().unwrap().len(), 1);
    assert_eq!(response["data"][0]["id"], recent.to_string());
}

/// A Work decision may purge only its original trash visit. Restoring and
/// trashing the same table invalidates the first card.
#[laravel::test]
async fn approved_table_purge_checks_the_trash_visit_and_removes_only_that_target(
    app: Application,
) {
    let api = Browser::owner(app).await;
    let workspace = Uuid::parse_str(&api.tenant).unwrap();
    let item = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO data_tables (id,workspace_id,name,deleted_at)
         VALUES ({item},{workspace},'To purge',CURRENT_TIMESTAMP)"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!("UPDATE workspaces SET governance_preset='team' WHERE id={workspace}")
        .statement()
        .await
        .unwrap();
    let approver = "table-purge-reviewer";
    laravel::db::query!("INSERT INTO users (id,name,type) VALUES ({approver},'Reviewer','human')")
        .statement()
        .await
        .unwrap();
    laravel::db::query!(
        "INSERT INTO workspace_members (id,workspace_id,user_id,role)
         VALUES (gen_random_uuid(),{workspace},{approver},'approver')"
    )
    .statement()
    .await
    .unwrap();

    let path = format!("/tables/{item}/purge");
    let first = api
        .call("delete", &path, "/tables/{table}/purge", 202, Value::Null)
        .await;
    api.call(
        "post",
        &format!("/tables/{item}/restore"),
        "/tables/{table}/restore",
        204,
        Value::Null,
    )
    .await;
    api.call(
        "delete",
        &format!("/tables/{item}"),
        "/tables/{table}",
        204,
        Value::Null,
    )
    .await;
    let second = api
        .call("delete", &path, "/tables/{table}/purge", 202, Value::Null)
        .await;
    assert_ne!(first["approval"]["id"], second["approval"]["id"]);

    for (response, status) in [(first, 409), (second, 200)] {
        let decision = api
            .app
            .post(text(&response, "decision_url"))
            .with_session(app::testing::acting_as(approver))
            .with_session(json!({"_token":"purge-test-xsrf"}))
            .header("x-xsrf-token", "purge-test-xsrf")
            .json(json!({"decision":"approved"}))
            .await;
        conforms(
            &decision,
            "post",
            "/workspaces/{workspace}/approvals/{approval}/decide",
            status,
        );
        if status == 200 {
            assert!(decision.json()["purge"]["completed_at"].is_string());
        }
    }
    assert!(
        api.simple("get", "/tables/trash", 200, Value::Null).await["data"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}
