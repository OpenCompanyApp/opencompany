//! PHP parity for read-only routine and approval projections at the real
//! Avok tool boundary. Fixtures use the historical table shapes.

use laravel::{
    Result,
    str::Uuid,
    testing::{MakesHttpRequests, prelude::Application},
};
use serde_json::{Value, json};

use super::{
    driver::{script_call, tool_output},
    world::World,
};

fn call(tool: &str, arguments: Value) -> opencompany_ai::ToolCall {
    let mut call = script_call(tool, arguments, 0);
    call.id = Uuid::new_v4().to_string();
    call
}

async fn exec(world: &mut World, command: &str, extra: Value) -> Result<Value> {
    let mut args = extra;
    args["command"] = json!(command);
    let result = world.call(false, &call("vfs_exec", args)).await?;
    Ok(tool_output(&result).clone())
}

async fn read(world: &mut World, path: &str) -> Result<Value> {
    let result = world
        .call(false, &call("vfs_read", json!({"path":path, "raw":true})))
        .await?;
    Ok(tool_output(&result).clone())
}

fn json_body(output: &Value) -> Value {
    serde_json::from_str(output["content"].as_str().expect("file content"))
        .expect("JSON projection")
}

async fn routine(world: &World, id: &str, name: &str, minute: i32) -> Result<()> {
    let workspace = world.scope.id();
    let agent = world.atlas.run.agent_id.as_deref().expect("Atlas");
    let result = json!({"private_result":true});
    laravel::db::query!(
        "INSERT INTO public.routines (id,workspace_id,name,agent_id,cron_expression,instructions,script,last_result,created_at,updated_at)
         VALUES ({id},{workspace},{name},{agent},'0 9 * * *','private instructions','private source',
             {result}, TIMESTAMP '2026-01-03' + {minute}::int * INTERVAL '1 minute', TIMESTAMP '2026-01-03')"
    ).statement().await?;
    Ok(())
}

#[laravel::test]
async fn vfs_generated_routines_preserve_php_discovery_and_read_gate(
    _app: Application,
) -> Result<()> {
    let mut world = World::seed(&[]).await?;
    let mut foreign = World::empty().await?;
    let first = "a1b2c3d4-1234-4333-8111-999999999999";
    let second = "11223344-1234-4333-8111-999999999999";
    let elsewhere = "45555555-1234-4333-8111-999999999999";
    routine(&world, first, "Daily Sync", 3).await?;
    routine(&world, second, "Daily Sync", 2).await?;
    routine(&foreign, elsewhere, "Foreign Routine", 4).await?;

    let root = exec(&mut world, "ls /", json!({})).await?;
    assert_eq!(
        root["stdout"],
        "agents/\napprovals/\nchannels/\ndocs/\nfiles/\nlists/\nme/\nREADME.md\nroutines/\ntables/\ntasks/\ntools/\nworkspace/\n"
    );
    assert!(
        exec(&mut world, "ls /bin", json!({})).await?["stdout"]
            .as_str()
            .unwrap()
            .contains("vfs_read")
    );
    let small_root = exec(&mut world, "ls /", json!({"maxEntries":3})).await?;
    let lines: Vec<_> = small_root["stdout"]
        .as_str()
        .unwrap()
        .lines()
        .take(3)
        .collect();
    assert_eq!(lines, ["agents/", "me/", "README.md"]);

    let page = exec(&mut world, "ls /routines", json!({"maxEntries":1})).await?;
    assert!(
        page["stdout"]
            .as_str()
            .unwrap()
            .starts_with("daily-sync--a1b2c3d4.json\n"),
        "{page}"
    );
    let inserted = Uuid::new_v4().to_string();
    routine(&world, &inserted, "Inserted After First Page", 10).await?;
    let next = exec(
        &mut world,
        "ls /routines",
        json!({"maxEntries":1,"cursor":page["next_cursor"]}),
    )
    .await?;
    assert_eq!(next["stdout"], "daily-sync--11223344.json\n", "{next}");
    assert!(next["next_cursor"].is_null());
    let stolen = exec(
        &mut foreign,
        "ls /routines",
        json!({"maxEntries":1,"cursor":page["next_cursor"]}),
    )
    .await?;
    assert_eq!(stolen["error"]["code"], "invalid_request");

    let canonical = format!("/routines/{first}.json");
    let friendly = read(&mut world, "/routines/daily-sync--a1b2c3d4.json").await?;
    assert_eq!(friendly["canonical_path"], canonical);
    assert_eq!(friendly["capabilities"], json!(["read"]));
    assert_eq!(json_body(&friendly)["instructions"], "private instructions");
    assert_eq!(
        json_body(&read(&mut world, "/routines/inserted-after-first-page").await?)["id"],
        inserted
    );
    assert_eq!(
        read(&mut world, "/routines/daily-sync").await?["error"]["code"],
        "invalid_request"
    );
    for path in [
        format!("/routines/{elsewhere}.json"),
        "/routines/foreign-routine".into(),
        format!("{canonical}/junk"),
    ] {
        assert_eq!(read(&mut world, &path).await?["error"]["code"], "not_found");
    }

    world.gate_atlas_tool("get_routine").await?;
    let gated = json_body(&read(&mut world, &canonical).await?);
    assert_eq!(
        gated["redacted_fields"],
        json!(["instructions", "script", "last_result"])
    );
    assert!(gated.get("instructions").is_none());
    assert_eq!(gated["is_active"], true);
    assert!(
        gated["redaction_reason"]
            .as_str()
            .unwrap()
            .contains("human approval")
    );
    let agent = world.atlas.run.agent_id.as_deref().unwrap();
    laravel::db::query!(
        "UPDATE public.agent_permissions SET permission = 'deny'
         WHERE agent_id = {agent} AND scope_key = 'get_routine'"
    )
    .statement()
    .await?;
    let denied = json_body(&read(&mut world, &canonical).await?);
    assert!(denied.get("script").is_none());
    assert_eq!(
        denied["redaction_reason"],
        "Routine instructions, code and results require the get_routine tool permission."
    );

    let patch = world
        .call(
            false,
            &call(
                "vfs_patch",
                json!({
                    "path":canonical,"patch":"{\"is_active\":false}",
                }),
            ),
        )
        .await?;
    assert_eq!(tool_output(&patch)["error"]["code"], "not_writable");
    let refused = exec(&mut world, &format!("rm {canonical}"), json!({})).await?;
    assert_eq!(refused["error"]["code"], "not_writable");
    let bundle = exec(
        &mut world,
        &format!("sed -i 's/Beta in Q3/Beta in Q4/' /docs/handbook/roadmap && rm {canonical}"),
        json!({}),
    )
    .await?;
    assert_eq!(bundle["error"]["code"], "not_writable");
    let document = read(&mut world, "/docs/handbook/roadmap").await?;
    assert!(document["content"].as_str().unwrap().contains("Beta in Q3"));
    assert_eq!(
        json_body(&read(&mut world, &canonical).await?)["is_active"],
        true
    );
    assert_eq!(
        exec(&mut world, "ls /approvals", json!({})).await?["stdout"],
        ""
    );
    Ok(())
}

async fn approval(
    workspace: Uuid,
    requester: &str,
    id: &str,
    status: &str,
    context: Value,
    minute: i32,
) -> Result<()> {
    laravel::db::query!(
        "INSERT INTO public.approval_requests (id,workspace_id,requester_id,type,title,description,status,amount,
         tool_execution_context,created_at,updated_at)
         VALUES ({id},{workspace},{requester},'action','token=title-private','Review file at /docs/visible',
             {status},12.50,{context},TIMESTAMP '2026-01-03' + {minute}::int * INTERVAL '1 minute', TIMESTAMP '2026-01-03')"
    ).statement().await?;
    Ok(())
}

#[laravel::test]
async fn vfs_approvals_conceal_other_requesters_and_keep_decisions_human(
    app: Application,
) -> Result<()> {
    let mut world = World::empty().await?;
    let foreign = World::empty().await?;
    let workspace = world.scope.id();
    let agent = world.atlas.run.agent_id.clone().unwrap();
    let forge = world.forge.run.agent_id.clone().unwrap();
    let nested =
        json!({"config":json!({"client_secret":"nested-private","region":"eu"}).to_string()})
            .to_string();
    let context = json!({
        "tool_slug":"vfs_write","parameters":{"path":"/docs/visible","apiKey":"key-private",
            "env":"DB_PASSWORD=\"env-private\"","nested":nested,
            "request_header":"Authorization: Basic header value",
            "oauth":"https://example.test?access_token={url-private}&keep=1",
            "content":"{\"password\":\"body-private\",\"author_id\":\"keep-id\"}"},
        "vfs_approval":{"operation":"write","subject":"/docs/visible","approved_tools":["vfs_write"],
            "preview":{"cookie":"cookie-private","document_id":"4ffc853e-49b2-4ed7-a1ba-a336539888c5"}},
        "execution":{"disposition":"pending"},
    });
    approval(
        workspace,
        &agent,
        "requested",
        "pending",
        context.clone(),
        3,
    )
    .await?;
    approval(workspace, &agent, "settled", "rejected", json!({}), 2).await?;
    approval(workspace, &forge, "another-agent", "pending", json!({}), 4).await?;
    // A legacy approval still belongs to the old workspace even if its
    // requester now belongs to this one.
    approval(
        foreign.scope.id(),
        &agent,
        "another-workspace",
        "pending",
        json!({}),
        5,
    )
    .await?;
    approval(workspace, &agent, "hidden-channel", "pending", json!({}), 6).await?;
    laravel::db::query!(
        "INSERT INTO public.channels (id,workspace_id,name,type) VALUES ('private-approvals',{workspace},'Private approvals','private')"
    ).statement().await?;
    laravel::db::query!(
        "UPDATE public.approval_requests SET channel_id = 'private-approvals' WHERE workspace_id = {workspace} AND id = 'hidden-channel'"
    ).statement().await?;

    let listing = exec(&mut world, "ls /approvals", json!({})).await?;
    assert_eq!(listing["stdout"], "requested.json\nsettled.json\n");
    let page = exec(&mut world, "ls /approvals", json!({"maxEntries":1})).await?;
    let next = exec(
        &mut world,
        "ls /approvals",
        json!({"maxEntries":1,"cursor":page["next_cursor"]}),
    )
    .await?;
    assert_eq!(next["stdout"], "settled.json\n", "{next}");
    assert!(next["next_cursor"].is_null());
    let first = world
        .computer_call(
            false,
            &call("vfs_ls", json!({"path":"/approvals","limit":1})),
        )
        .await?;
    let first = tool_output(&first);
    assert_eq!(first["items"][0]["name"], "requested.json", "{first}");
    let second = world
        .computer_call(
            false,
            &call(
                "vfs_ls",
                json!({"path":"/approvals","limit":1,"cursor":first["next_cursor"]}),
            ),
        )
        .await?;
    let second = tool_output(&second);
    assert_eq!(second["items"][0]["name"], "settled.json", "{second}");
    assert!(second["next_cursor"].is_null());
    assert_eq!(
        exec(&mut world, "ls /me/pending", json!({})).await?["stdout"],
        "requested.md\n"
    );
    for path in [
        "/approvals/another-agent.json",
        "/approvals/another-workspace.json",
        "/approvals/hidden-channel.json",
        "/approvals/requested.json/junk",
        "/me/pending/settled.md",
    ] {
        assert_eq!(
            read(&mut world, path).await?["error"]["code"],
            "not_found",
            "{path}"
        );
    }

    let result = read(&mut world, "/approvals/requested.json").await?;
    let payload = json_body(&result);
    assert_eq!(payload["title"], "token=[redacted]");
    assert_eq!(payload["status"], "pending");
    assert_eq!(payload["amount"], "12.50");
    assert_eq!(
        payload["tool_execution_context"]["execution"]["disposition"],
        "pending"
    );
    assert_eq!(
        payload["tool_execution_context"]["parameters"]["path"],
        "/docs/visible"
    );
    assert_eq!(
        payload["tool_execution_context"]["parameters"]["oauth"],
        "https://example.test?access_token=[redacted]&keep=1"
    );
    assert_eq!(
        payload["tool_execution_context"]["parameters"]["request_header"],
        "Authorization: Basic [redacted]"
    );
    assert!(result["content"].as_str().unwrap().contains("keep-id"));
    for secret in [
        "title-private",
        "key-private",
        "env-private",
        "nested-private",
        "header value",
        "url-private",
        "body-private",
        "cookie-private",
    ] {
        assert!(
            !result["content"].as_str().unwrap().contains(secret),
            "{secret}"
        );
    }
    let pending = read(&mut world, "/me/pending/requested.md").await?;
    assert_eq!(pending["canonical_path"], "/approvals/requested.json");
    let body = pending["content"].as_str().unwrap();
    assert!(
        body.contains("when a human approves")
            && body.contains("4ffc853e-49b2-4ed7-a1ba-a336539888c5")
    );
    assert!(!body.contains("cookie-private"));

    for path in ["/approvals/requested.json", "/me/pending/requested.md"] {
        let patch = world
            .call(
                false,
                &call(
                    "vfs_patch",
                    json!({
                        "path":path,"patch":"{\"status\":\"approved\"}",
                    }),
                ),
            )
            .await?;
        assert_eq!(tool_output(&patch)["error"]["code"], "not_writable");
    }
    let decision = app
        .post(format!(
            "/api/v1/workspaces/{workspace}/approvals/requested/decide"
        ))
        .with_session(app::testing::acting_as(&agent))
        .with_session(json!({"_token":"vfs-approval-check"}))
        .header("x-xsrf-token", "vfs-approval-check")
        .json(json!({"decision":"approved"}))
        .await;
    assert!(matches!(decision.status().as_u16(), 401 | 403 | 404));
    let stored = world
        .scope
        .find::<app::models::runtime::RuntimeApproval>("requested".to_owned())
        .await?
        .unwrap();
    assert_eq!(stored.status, "pending");
    assert_eq!(stored.tool_execution_context, Some(context));
    Ok(())
}

/// Live runtime cards use a frozen change-set journal rather than PHP's
/// imported approval context. Its preview can be read while it is parked.
#[laravel::test]
async fn vfs_approvals_show_a_parked_change_set_without_its_ciphertext(
    _app: Application,
) -> Result<()> {
    let mut world = World::seed(&["pricing_gated".into()]).await?;
    let path = world.interpolate("/tables/pricing/rows/by-id/{{row.price_pro}}.json", "");
    let parked = world
        .call(
            false,
            &call(
                "vfs_patch",
                json!({
                    "path":path, "patch":r#"{"data":{"Price":109},"base":{"Price":99}}"#,
                }),
            ),
        )
        .await?;
    let parked = tool_output(&parked);
    assert_eq!(parked["status"], "pending_approval", "{parked}");
    let id = parked["approval_id"].as_str().expect("recorded approval");
    let file = read(&mut world, &format!("/approvals/{id}.json")).await?;
    let data = json_body(&file);
    assert_eq!(data["status"], "pending");
    let set = &data["tool_execution_context"]["vfs_change_set"];
    assert_eq!(set["ciphertext"], "[redacted]");
    assert_eq!(set["required_tools"], json!(["update_table_row"]));
    let pending = read(&mut world, &format!("/me/pending/{id}.md")).await?;
    assert!(
        pending["content"]
            .as_str()
            .unwrap()
            .contains("update_table_row")
    );
    Ok(())
}
