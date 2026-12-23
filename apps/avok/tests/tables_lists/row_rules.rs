//! Filters and sorts that the server applies to table rows, from the request
//! and from a saved view.

use std::{cell::Cell, collections::BTreeMap, rc::Rc};

use laravel::{str::Uuid, testing::prelude::*};
use serde_json::{Value, json};

use super::{Browser, identity, text};

/// A table with one column of every type. Cells and rules use column names,
/// and the `name` column identifies a row in the assertions.
struct Sheet {
    api: Browser,
    table: String,
    columns: BTreeMap<String, String>,
    /// Creation times count up by a minute, because a stored time has no more
    /// precision than a second.
    minute: Cell<i32>,
}

impl Sheet {
    async fn new(app: Application) -> Self {
        Self::create(Browser::owner(app).await).await
    }

    async fn create(api: Browser) -> Self {
        let columns: Vec<_> = [
            ("name", "text"),
            ("amount", "number"),
            ("due", "date"),
            ("stage", "select"),
            ("tags", "multiselect"),
            ("done", "checkbox"),
            ("site", "url"),
            ("mail", "email"),
            ("owner", "user"),
            ("file", "attachment"),
        ]
        .map(|(name, kind)| json!({"name":name, "type":kind}))
        .into();
        let body = json!({"name":"Deals", "columns":columns});
        let table = text(&api.simple("post", "/tables", 201, body).await, "id");
        let page = api
            .call(
                "get",
                &format!("/tables/{table}/columns?limit=100"),
                "/tables/{table}/columns",
                200,
                Value::Null,
            )
            .await;
        let columns = page["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|column| (text(column, "name"), text(column, "id")))
            .collect();
        Self {
            api,
            table,
            columns,
            minute: Cell::new(0),
        }
    }

    /// Add rows in this order, so the last one is the newest.
    async fn add(&self, rows: Value) {
        for row in rows.as_array().unwrap() {
            let data: serde_json::Map<_, _> = row
                .as_object()
                .unwrap()
                .iter()
                .map(|(name, cell)| (self.columns[name].clone(), cell.clone()))
                .collect();
            let row = self.call("post", "rows", 201, json!({"data":data})).await;
            let id: Uuid = text(&row, "id").parse().unwrap();
            let minute = self.minute.get() + 1;
            self.minute.set(minute);
            laravel::db::query!(
                "UPDATE data_table_rows SET created_at = timestamp '2026-01-01' + {minute} * interval '1 minute' WHERE id = {id}"
            )
            .statement()
            .await
            .unwrap();
        }
    }

    async fn call(&self, method: &str, path: &str, status: u16, body: Value) -> Value {
        let full = format!("/tables/{}/{path}", self.table);
        let route = path.split('?').next().unwrap();
        let template = match route.split_once('/') {
            Some(("views", _)) => "/tables/{table}/views/{view}".into(),
            Some(("columns", _)) => "/tables/{table}/columns/{column}".into(),
            _ => format!("/tables/{{table}}/{route}"),
        };
        self.api.call(method, &full, &template, status, body).await
    }

    /// Replace the column name in each rule by its ID.
    fn rules(&self, rules: &Value) -> Value {
        let mut rules = rules.clone();
        for rule in rules.as_array_mut().unwrap() {
            let name = rule["column_id"].as_str().unwrap();
            if let Some(id) = self.columns.get(name) {
                rule["column_id"] = json!(id);
            }
        }
        rules
    }

    /// Build a query string. `filter` and `sort` hold rules, the rest is text.
    fn query(&self, parameters: &Value) -> String {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        for (name, value) in parameters.as_object().unwrap() {
            match value {
                Value::Array(_) => query.append_pair(name, &self.rules(value).to_string()),
                Value::String(value) => query.append_pair(name, value),
                value => query.append_pair(name, &value.to_string()),
            };
        }
        query.finish()
    }

    async fn page(&self, parameters: &Value, status: u16) -> Value {
        let path = format!("rows?{}", self.query(parameters));
        self.call("get", &path, status, Value::Null).await
    }

    fn names(&self, page: &Value) -> Vec<String> {
        page["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| text(&row["data"], &self.columns["name"]))
            .collect()
    }

    /// Read all rows, and check that the count operation agrees.
    async fn list(&self, parameters: Value) -> Vec<String> {
        let names = self.names(&self.page(&parameters, 200).await);
        let path = format!("rows/count?{}", self.query(&parameters));
        let count = self.call("get", &path, 200, Value::Null).await;
        assert_eq!(count["count"], names.len(), "{parameters}");
        names
    }
}

fn filter(column: &str, operator: &str, value: Value) -> Value {
    match value {
        Value::Null => json!({"column_id":column, "operator":operator}),
        value => json!({"column_id":column, "operator":operator, "value":value}),
    }
}

#[laravel::test]
async fn every_column_type_has_its_own_filters(app: Application) {
    let sheet = Sheet::new(app).await;
    sheet
        .add(json!([
            {"name":"one", "amount":9.5, "due":"2026-01-31", "stage":"Won", "tags":["Red", "Blue"],
             "done":true, "site":"https://example.test/100%", "mail":"ada@example.test",
             "owner":"ada", "file":[{"id":"document"}]},
            // An import keeps every cell as text.
            {"name":"two", "amount":"10", "due":"2026-02-01", "stage":"Lost", "tags":["Red"],
             "done":"true", "site":"https://example.test/1000", "mail":"GRACE@example.test",
             "owner":"grace"},
            {"name":"three", "amount":"soon", "due":"later", "stage":"", "tags":[], "done":false,
             "site":null, "mail":"", "owner":null, "file":[]},
            {"name":"four"},
        ]))
        .await;
    for (column, operator, value, expected) in [
        ("name", "equals", json!("ONE"), "one"),
        ("name", "not_equals", json!("one"), "four three two"),
        ("name", "contains", json!("O"), "four two one"),
        ("name", "not_contains", json!("o"), "three"),
        ("site", "contains", json!("100%"), "one"),
        ("site", "not_contains", json!("100%"), "four three two"),
        ("mail", "equals", json!("grace@example.test"), "two"),
        ("mail", "is_empty", Value::Null, "four three"),
        ("amount", "equals", json!(10), "two"),
        ("amount", "not_equals", json!(10.0), "four three one"),
        ("amount", "less_than", json!(10), "one"),
        ("amount", "at_most", json!(10), "two one"),
        ("amount", "greater_than", json!(9.5), "two"),
        ("amount", "at_least", json!(9.5), "two one"),
        ("amount", "is_not_empty", Value::Null, "three two one"),
        ("due", "equals", json!("2026-02-01"), "two"),
        ("due", "not_equals", json!("2026-02-01"), "four three one"),
        ("due", "less_than", json!("2026-02-01"), "one"),
        ("due", "at_least", json!("2026-01-31"), "two one"),
        ("done", "equals", json!(true), "two one"),
        ("done", "equals", json!(false), "four three"),
        ("stage", "any_of", json!(["Won", "Lost"]), "two one"),
        ("stage", "none_of", json!(["Won"]), "four three two"),
        ("stage", "is_empty", Value::Null, "four three"),
        ("owner", "any_of", json!(["ada"]), "one"),
        ("tags", "any_of", json!(["Blue", "Green"]), "one"),
        ("tags", "all_of", json!(["Red"]), "two one"),
        ("tags", "all_of", json!(["Red", "Blue"]), "one"),
        ("tags", "none_of", json!(["Blue"]), "four three two"),
        ("tags", "is_empty", Value::Null, "four three"),
        ("file", "is_not_empty", Value::Null, "one"),
    ] {
        let rule = filter(column, operator, value);
        let names = sheet.list(json!({"filter":[rule]})).await;
        assert_eq!(names.join(" "), expected, "{rule}");
    }

    // A row must pass every filter, and the search.
    let both = json!([
        filter("amount", "at_least", json!(1)),
        filter("stage", "any_of", json!(["Lost", "Won"])),
    ]);
    let names = sheet.list(json!({"filter":both, "search":"grace"})).await;
    assert_eq!(names, ["two"]);
}

#[laravel::test]
async fn a_rule_that_does_not_fit_the_column_is_refused(app: Application) {
    let sheet = Sheet::new(app).await;
    let other = Uuid::new_v4().to_string();
    for (rule, field) in [
        (filter("name", "less_than", json!("a")), "operator"),
        (filter("amount", "contains", json!("1")), "operator"),
        (filter("stage", "equals", json!("Won")), "operator"),
        (filter("stage", "all_of", json!(["Won"])), "operator"),
        (filter("done", "is_empty", Value::Null), "operator"),
        (filter("file", "contains", json!("pdf")), "operator"),
        (filter("name", "contains", Value::Null), "value"),
        (filter("name", "contains", json!("a\0")), "value"),
        (filter("name", "is_empty", json!(true)), "value"),
        (filter("amount", "equals", json!("10")), "value"),
        (filter("due", "equals", json!("2026-02-30")), "value"),
        (filter("due", "equals", json!("tomorrow")), "value"),
        (filter("tags", "any_of", json!([])), "value"),
        (filter("done", "equals", json!("yes")), "value"),
        (filter(&other, "is_empty", Value::Null), "column_id"),
    ] {
        let refused = sheet.page(&json!({"filter":[rule]}), 422).await;
        let field = format!("filter.0.{field}");
        assert!(refused["errors"][&field].is_array(), "{rule}: {refused}");
    }

    let sort = |column: &str| json!({"column_id":column, "direction":"asc"});
    for (parameters, field) in [
        (json!({"filter":"[{}]"}), "filter"),
        (
            json!({"filter":[filter("name", "like", json!("a"))]}),
            "filter",
        ),
        (json!({"sort":"name"}), "sort"),
        (json!({"sort":[sort("file")]}), "sort.0.column_id"),
        (json!({"sort":[sort(&other)]}), "sort.0.column_id"),
        (json!({"sort":[sort("name"), sort("name")]}), "sort"),
        (
            json!({"sort":[sort("name"), sort("due"), sort("mail"), sort("site")]}),
            "sort",
        ),
        (json!({"view":"mine"}), "view"),
    ] {
        let refused = sheet.page(&parameters, 422).await;
        assert!(
            refused["errors"][field].is_array(),
            "{parameters}: {refused}"
        );
    }

    // A saved view takes the same rules.
    let filters = sheet.rules(&json!([filter("amount", "contains", json!("1"))]));
    let body = json!({"name":"Broken", "type":"grid", "filters":filters});
    let refused = sheet.call("post", "views", 422, body).await;
    assert!(refused["errors"]["filters.0.operator"].is_array());
}

#[laravel::test]
async fn pages_follow_the_sort_in_both_directions(app: Application) {
    let sheet = Sheet::new(app).await;
    sheet
        .add(json!([
            {"name":"a", "stage":"won", "amount":2, "due":"2026-03-01", "done":true,
             "tags":["zoo"]},
            {"name":"b", "stage":"Lost", "amount":10, "due":"2026-01-01"},
            {"name":"c", "stage":"Won", "amount":"10", "due":"soon", "done":false,
             "tags":["café", "b"]},
            {"name":"d", "stage":"", "amount":1e2, "tags":[]},
            {"name":"e", "stage":"lost", "amount":"many", "tags":["Café", "a"]},
            {"name":"f", "stage":"Won", "amount":null, "due":"2026-02-01T09:00:00Z"},
            {"name":"g", "amount":-1, "tags":"café"},
        ]))
        .await;
    // The PHP application stored such a character as an escape.
    let table: Uuid = sheet.table.parse().unwrap();
    laravel::db::query!(
        r"UPDATE data_table_rows SET data = replace(data::text, 'é', '\u00e9')::json WHERE table_id = {table}"
    )
    .statement()
    .await
    .unwrap();
    let by = |column: &str, direction: &str| json!({"column_id":column, "direction":direction});
    for (sort, expected) in [
        // Empty cells, and cells that hold no number or date, come last.
        (json!([by("amount", "asc"), by("name", "asc")]), "gabcdef"),
        (json!([by("amount", "desc"), by("name", "asc")]), "dbcagef"),
        (json!([by("due", "asc"), by("name", "desc")]), "bfagedc"),
        (json!([by("due", "desc"), by("name", "desc")]), "afbgedc"),
        // Text ignores case, and the next column decides between equal cells.
        (
            json!([by("stage", "asc"), by("amount", "desc"), by("name", "asc")]),
            "becafdg",
        ),
        (
            json!([by("stage", "desc"), by("amount", "asc"), by("name", "asc")]),
            "acfbegd",
        ),
        // A list sorts by its first option.
        (json!([by("tags", "asc"), by("name", "asc")]), "cegabdf"),
        (json!([by("tags", "desc"), by("name", "asc")]), "acegbdf"),
        (json!([by("done", "asc"), by("name", "asc")]), "bcdefga"),
        (json!([by("done", "desc"), by("name", "asc")]), "abcdefg"),
    ] {
        let all = sheet.list(json!({"sort":sort})).await;
        assert_eq!(all.concat(), expected, "{sort}");

        // Walk to the end and back in small pages. No row is lost or repeated.
        let (mut forward, mut backward) = (Vec::new(), Vec::new());
        let mut parameters = json!({"sort":sort, "limit":2});
        let mut page = sheet.page(&parameters, 200).await;
        loop {
            forward.extend(sheet.names(&page));
            let Some(next) = page["meta"]["next_cursor"].as_str() else {
                break;
            };
            parameters["cursor"] = json!(next);
            page = sheet.page(&parameters, 200).await;
        }
        assert_eq!(forward.concat(), expected, "{sort}");
        loop {
            let mut names = sheet.names(&page);
            names.append(&mut backward);
            backward = names;
            let Some(previous) = page["meta"]["prev_cursor"].as_str() else {
                break;
            };
            parameters["cursor"] = json!(previous);
            page = sheet.page(&parameters, 200).await;
        }
        assert_eq!(backward.concat(), expected, "{sort}");
    }
}

#[laravel::test]
async fn equal_cells_keep_a_complete_order_and_a_cursor_keeps_its_query(app: Application) {
    let sheet = Sheet::new(app).await;
    let rows: Vec<_> = (0..9)
        .map(|n| json!({"name":n.to_string(), "stage":"Won"}))
        .collect();
    sheet.add(json!(rows)).await;
    let table: Uuid = sheet.table.parse().unwrap();
    laravel::db::query!(
        "UPDATE data_table_rows SET created_at = '2026-01-01' WHERE table_id = {table}"
    )
    .statement()
    .await
    .unwrap();
    let sort = json!([{"column_id":"stage", "direction":"desc"}]);
    let expected = sheet.list(json!({"sort":sort})).await;
    let mut query = json!({"sort":sort, "limit":4});
    let first = sheet.page(&query, 200).await;
    let cursor = text(&first["meta"], "next_cursor");
    query["cursor"] = json!(cursor);

    // A newer row belongs before the cursor, so the next page does not move.
    sheet.add(json!([{"name":"new", "stage":"Won"}])).await;
    let second = sheet.page(&query, 200).await;
    let mut names = sheet.names(&first);
    names.extend(sheet.names(&second));
    assert_eq!(names, expected[..8]);

    // The same place means nothing in another order or selection.
    for other in [
        json!({"cursor":cursor}),
        json!({"cursor":cursor, "sort":[{"column_id":"stage", "direction":"asc"}]}),
        json!({"cursor":cursor, "sort":sort, "search":"Won"}),
        json!({"cursor":cursor, "sort":sort, "state":"trashed"}),
        json!({"cursor":cursor, "sort":sort, "filter":[filter("name", "is_empty", Value::Null)]}),
        json!({"cursor":"bm90IGEgY3Vyc29y", "sort":sort}),
    ] {
        let refused = sheet.page(&other, 422).await;
        assert!(refused["errors"]["cursor"].is_array(), "{other}: {refused}");
    }
}

#[laravel::test]
async fn a_saved_view_applies_by_its_id(app: Application) {
    let sheet = Sheet::new(app).await;
    sheet
        .add(json!([
            {"name":"a", "stage":"Won", "amount":3},
            {"name":"b", "stage":"Won", "amount":1},
            {"name":"c", "stage":"Lost", "amount":2},
            {"name":"d", "stage":"Won", "amount":2},
        ]))
        .await;
    let body = json!({
        "name":"Won", "type":"grid",
        "filters":sheet.rules(&json!([filter("stage", "any_of", json!(["Won"]))])),
        "sorts":sheet.rules(&json!([{"column_id":"amount", "direction":"asc"}])),
    });
    let view = sheet.call("post", "views", 201, body.clone()).await;
    assert_eq!(view["filters"], body["filters"]);
    assert_eq!(view["sorts"], body["sorts"]);
    let id = text(&view, "id");
    assert_eq!(sheet.list(json!({"view":id})).await, ["b", "d", "a"]);

    // A filter narrows the view. A sort replaces the order of the view.
    let large = json!([filter("amount", "at_least", json!(2))]);
    assert_eq!(
        sheet.list(json!({"view":id, "filter":large})).await,
        ["d", "a"]
    );
    let names = json!([{"column_id":"name", "direction":"asc"}]);
    assert_eq!(
        sheet.list(json!({"view":id, "sort":names})).await,
        ["a", "b", "d"]
    );
    assert_eq!(
        sheet.list(json!({"view":id, "sort":[]})).await,
        ["d", "b", "a"]
    );

    // The copy of a table has its own columns, and its view follows them.
    let copy = sheet.call("post", "duplicate", 201, Value::Null).await;
    let copied = Sheet {
        table: text(&copy, "id"),
        ..sheet
    };
    let views = copied.call("get", "views", 200, Value::Null).await;
    let path = format!("rows?view={}", text(&views["data"][0], "id"));
    let rows = copied.call("get", &path, 200, Value::Null).await;
    assert_eq!(rows["data"].as_array().unwrap().len(), 3);
    copied.page(&json!({"view":id}), 404).await;

    // A rule that no longer fits its column leaves the view.
    let sheet = Sheet {
        table: text(&view, "table_id"),
        ..copied
    };
    let amount = format!("columns/{}", sheet.columns["amount"]);
    sheet
        .call("patch", &amount, 200, json!({"type":"attachment"}))
        .await;
    assert_eq!(sheet.list(json!({"view":id})).await, ["d", "b", "a"]);
    let stage = format!("columns/{}", sheet.columns["stage"]);
    sheet.call("delete", &stage, 204, Value::Null).await;
    assert_eq!(sheet.list(json!({"view":id})).await, ["d", "c", "b", "a"]);
    let view = sheet
        .call("get", &format!("views/{id}"), 200, Value::Null)
        .await;
    assert_eq!((&view["filters"], &view["sorts"]), (&json!([]), &json!([])));
}

#[laravel::test]
async fn rules_stay_inside_their_table_and_workspace(app: Application) {
    let own = Sheet::new(app).await;
    own.add(json!([{"name":"own", "stage":"Won"}])).await;
    let workspace = Uuid::new_v4();
    identity::actor_in_workspace(&own.api.actor, workspace, "admin")
        .await
        .unwrap();
    let foreign = Sheet::create(Browser {
        app: own.api.app.clone(),
        session: Rc::clone(&own.api.session),
        tenant: workspace.to_string(),
        actor: own.api.actor.clone(),
        sequence: Cell::new(1000),
    })
    .await;
    foreign
        .add(json!([{"name":"foreign", "stage":"Won"}, {"name":"more", "stage":"Won"}]))
        .await;
    let filters = |sheet: &Sheet| sheet.rules(&json!([filter("stage", "any_of", json!(["Won"]))]));
    let sorts = |sheet: &Sheet| sheet.rules(&json!([{"column_id":"stage", "direction":"asc"}]));
    let body =
        json!({"name":"Won", "type":"grid", "filters":filters(&foreign), "sorts":sorts(&foreign)});
    let view = foreign.call("post", "views", 201, body).await;
    assert_eq!(foreign.list(json!({"view":view["id"]})).await.len(), 2);

    // Each workspace reads only its own rows, also with the same rule.
    assert_eq!(
        own.list(json!({"filter":filters(&own), "sort":sorts(&own)}))
            .await,
        ["own"]
    );
    // A view or a column of the other workspace does not exist here.
    own.page(&json!({"view":view["id"]}), 404).await;
    for (name, rules) in [("filter", filters(&foreign)), ("sort", sorts(&foreign))] {
        let refused = own.page(&json!({name:rules}), 422).await;
        let field = format!("{name}.0.column_id");
        assert!(refused["errors"][&field].is_array(), "{refused}");
    }
    let body = json!({"name":"Won", "type":"grid", "filters":filters(&foreign)});
    own.call("post", "views", 404, body).await;
    let swapped = Sheet {
        table: foreign.table.clone(),
        ..own
    };
    swapped.page(&json!({}), 404).await;
    swapped.call("get", "rows/count", 404, Value::Null).await;
}

#[laravel::test]
async fn a_cell_cannot_hold_a_character_that_breaks_every_filter(app: Application) {
    let sheet = Sheet::new(app).await;
    let body = json!({"data":{sheet.columns["tags"].clone():["b\0d"]}});
    let refused = sheet.call("post", "rows", 422, body).await;
    assert!(refused["errors"]["data"].is_array(), "{refused}");
}
