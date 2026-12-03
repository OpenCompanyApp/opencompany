//! Routes defined by the workspace-admin OpenAPI area.

use crate::http::handlers::api_v1::workspace_admin as admin;
use laravel::{http::Method, routing::Router};

/// Keep administration on the explicitly named tenant.
pub(super) fn register(router: &mut Router) {
    router.prefix("/workspaces/{workspace}").group(|router| {
        router.get("/members", admin::members);
        router.get("/members/{member}", admin::member);
        router.patch("/members/{member}", admin::update_member);
        router.on(&[Method::DELETE], "/members/{member}", admin::remove_member);
        router.get("/invitations", admin::invitations);
        router.post("/invitations", admin::issue_invitation);
        router.on(&[Method::DELETE], "/invitations/{invitation}", admin::revoke_invitation);
        router.get("/settings/workspace", admin::profile);
        router.patch("/settings/workspace", admin::update_profile);
        router.get("/authorization-ledger", admin::ledger);
        router.get("/authorization-ledger/integrity", admin::verify);
        router.get("/agents/{agent}/policy-grants", admin::grants);
        router.post("/agents/{agent}/policy-grants", admin::issue_grant);
        router.get("/agents/{agent}/policy-grants/{grant}", admin::grant);
        router.on(&[Method::DELETE], "/agents/{agent}/policy-grants/{grant}", admin::revoke_grant);
        router.get("/settings", admin::settings);
        router.patch("/settings", admin::update_settings);
        router.get("/settings/diagnostics", admin::diagnostics);
        router.post("/settings/commands/{command}", admin::command);
        router.get("/storage-disks/{disk}/configuration", admin::disk_configuration);
    });
}
