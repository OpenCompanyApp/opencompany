//! Build private, tenant-selected Laravel disks. Configuration stays encrypted
//! and connection failures never reveal endpoints or credentials.

use laravel::{
    config::filesystems::S3Disk,
    storage::{self, Disk},
    validation::InvalidInput,
};
use serde_json::{Map, Value};

use crate::{
    config::files::FileSettings,
    models::{
        files::{self as rows, DiskChanges},
        workspace_scope::WorkspaceScope,
        workspaces::WorkspaceDisk,
    },
};

use super::{conflict, invalid, valid_id};

/// Find a storage disk by tenant and ID, without building a network client.
pub async fn disk(scope: &WorkspaceScope, id: &str) -> laravel::Result<WorkspaceDisk> {
    if !valid_id(id) {
        return Err(laravel::abort(404));
    }
    rows::disk(scope, id)
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Resolve the requested disk or lazily create a private local default.
/// The caller holds the Files lock, including when a workspace has no disk yet.
pub(super) async fn choose(
    scope: &WorkspaceScope,
    selected: Option<&str>,
) -> laravel::Result<WorkspaceDisk> {
    if let Some(id) = selected {
        let disk = disk(scope, id).await?;
        if !disk.enabled {
            return Err(laravel::abort(404));
        }
        return Ok(disk);
    }
    let disks = rows::disks(scope).await?;
    if let Some(default) = disks.iter().find(|disk| disk.is_default && disk.enabled) {
        return rows::disk(scope, &default.id)
            .await?
            .ok_or_else(|| laravel::abort(404));
    }
    if let Some(disk) = disks.into_iter().find(|disk| disk.enabled) {
        return Ok(disk);
    }
    create_locked(scope, "Local", "local", &Map::new()).await
}

/// Return only allowed write-only disk options. Never accept a driver override.
pub(crate) fn options(value: Option<&Value>) -> laravel::Result<Map<String, Value>> {
    let Some(value) = value else {
        return Ok(Map::new());
    };
    let map = value
        .as_object()
        .ok_or_else(|| invalid("config", "Supply disk options as an object."))?;
    for (name, value) in map {
        let valid = match name.as_str() {
            "endpoint" | "root" | "port" if value.is_null() => true,
            "key" | "secret" | "region" | "bucket" | "endpoint" | "host" | "port" | "username"
            | "password" | "private_key" | "passphrase" | "root" => value
                .as_str()
                .is_some_and(|text| !text.trim().is_empty() && text.chars().count() <= 16_384),
            _ => false,
        };
        if !valid {
            return Err(invalid(
                "config",
                "A storage option is unsupported or invalid.",
            ));
        }
    }
    Ok(map.clone())
}

fn config(row: &WorkspaceDisk) -> laravel::Result<Map<String, Value>> {
    let Some(ciphertext) = &row.config else {
        return Ok(Map::new());
    };
    let plaintext = laravel::crypt::decrypt_string(ciphertext)?;
    let value: Value = serde_json::from_str(&plaintext)?;
    if value.as_array().is_some_and(Vec::is_empty) {
        return Ok(Map::new());
    }
    value
        .as_object()
        .cloned()
        .ok_or_else(|| laravel::Error::msg("Invalid stored disk settings."))
}

fn option<'a>(config: &'a Map<String, Value>, key: &str) -> laravel::Result<&'a str> {
    config
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            InvalidInput::new()
                .with("config", format!("The {key} setting is required."))
                .into()
        })
}

/// Validate S3 routing before the storage SDK sees any user-supplied values.
/// Known DNS components are bounded and customized endpoints are exact operator entries.
fn s3(settings: &FileSettings, config: &Map<String, Value>) -> laravel::Result<S3Disk> {
    let bucket = option(config, "bucket")?;
    let region = option(config, "region")?;
    let key = option(config, "key")?;
    let secret = option(config, "secret")?;
    let dns_label = |text: &str, dots: bool| {
        (1..=63).contains(&text.len())
            && text.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || byte == b'-'
                    || (dots && byte == b'.')
            })
    };
    if !dns_label(bucket, true) || !dns_label(region, false) {
        return Err(invalid("config", "Supply a valid S3 bucket and region."));
    }
    let endpoint = if let Some(endpoint) = config.get("endpoint").and_then(Value::as_str) {
        let endpoint = endpoint.trim_end_matches('/');
        if !settings
            .s3_endpoints
            .iter()
            .any(|allowed| allowed == endpoint)
        {
            return Err(invalid("config", "The S3 endpoint is unavailable."));
        }
        let url = url::Url::parse(endpoint)
            .map_err(|_| invalid("config", "The S3 endpoint is invalid."))?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid("config", "The S3 endpoint is invalid."));
        }
        endpoint.to_owned()
    } else {
        return Ok(S3Disk::new(bucket, region).credentials(key, secret));
    };
    // Use the framework's AWS SDK adapter and explicit credentials. The
    // operator-registered endpoints can serve S3-compatible private buckets.
    Ok(S3Disk::new(bucket, region)
        .credentials(key, secret)
        .endpoint(endpoint)
        .path_style())
}

fn validate(
    settings: &FileSettings,
    driver: &str,
    config: &Map<String, Value>,
) -> laravel::Result<()> {
    match driver {
        "local" => Ok(()),
        "s3" => s3(settings, config).map(|_| ()),
        "sftp" => {
            option(config, "host")?;
            option(config, "username")?;
            Ok(())
        }
        _ => Err(invalid("driver", "The selected storage driver is invalid.")),
    }
}

/// Open a tenant's disk without allowing the config to select a public mount.
pub(super) fn open(settings: &FileSettings, row: &WorkspaceDisk) -> laravel::Result<Disk> {
    match row.driver.as_str() {
        "local" => storage::disk("local"),
        // Old rows remain readable through authorization. The app never mounts this disk.
        "public" => storage::disk("public"),
        "s3" => storage::build(s3(settings, &config(row)?)?),
        _ => Err(invalid("disk", "This storage driver is unavailable.")),
    }
}

async fn create_locked(
    scope: &WorkspaceScope,
    name: &str,
    driver: &str,
    options: &Map<String, Value>,
) -> laravel::Result<WorkspaceDisk> {
    let disks = rows::disks(scope).await?;
    if disks.iter().any(|disk| disk.name == name) {
        return Err(conflict("A storage disk with that name already exists."));
    }
    let config = laravel::crypt::encrypt_string(&serde_json::to_string(options)?)?;
    rows::insert_disk(
        scope,
        DiskChanges {
            name: Some(name),
            driver: Some(driver),
            enabled: Some(true),
            is_default: Some(disks.is_empty()),
            config: Some(config),
        },
    )
    .await
}

/// Create a disk after validating driver input and protecting credentials.
pub(crate) async fn create_disk(
    scope: &WorkspaceScope,
    settings: &FileSettings,
    name: &str,
    driver: &str,
    options: &Map<String, Value>,
) -> laravel::Result<WorkspaceDisk> {
    validate(settings, driver, options)?;
    super::mutate(scope, || async {
        create_locked(scope, name, driver, options).await
    })
    .await
}

/// Merge supplied settings, preserve masked legacy values and protect the default.
pub(crate) async fn update_disk(
    scope: &WorkspaceScope,
    settings: &FileSettings,
    id: &str,
    name: Option<&str>,
    enabled: Option<bool>,
    options: Option<Map<String, Value>>,
) -> laravel::Result<WorkspaceDisk> {
    super::mutate(scope, || async {
        let row = disk(scope, id).await?;
        let mut changes = DiskChanges::default();
        if let Some(name) = name {
            if rows::disks(scope)
                .await?
                .iter()
                .any(|disk| disk.id != id && disk.name == name)
            {
                return Err(conflict("A storage disk with that name already exists."));
            }
            changes.name = Some(name);
        }
        if let Some(enabled) = enabled {
            if !enabled && row.is_default {
                return Err(conflict("Cannot disable the default disk."));
            }
            changes.enabled = Some(enabled);
        }
        if let Some(options) = options {
            let mut merged = config(&row)?;
            for (key, value) in options {
                if !value.as_str().is_some_and(|value| value.contains("****")) {
                    merged.insert(key, value);
                }
            }
            validate(settings, &row.driver, &merged)?;
            changes.config = Some(laravel::crypt::encrypt_string(&serde_json::to_string(
                &merged,
            )?)?);
        }
        rows::change_disk(scope, id, changes).await?;
        disk(scope, id).await
    })
    .await
}

/// Set an enabled disk as the sole workspace default.
pub(crate) async fn make_default(scope: &WorkspaceScope, id: &str) -> laravel::Result<()> {
    super::mutate(scope, || async {
        let row = disk(scope, id).await?;
        if !row.enabled {
            return Err(conflict("Cannot set a disabled disk as default."));
        }
        for previous in rows::disks(scope)
            .await?
            .into_iter()
            .filter(|disk| disk.is_default && disk.id != id)
        {
            rows::change_disk(
                scope,
                &previous.id,
                DiskChanges {
                    is_default: Some(false),
                    ..Default::default()
                },
            )
            .await?;
        }
        rows::change_disk(
            scope,
            id,
            DiskChanges {
                is_default: Some(true),
                ..Default::default()
            },
        )
        .await
    })
    .await
}

/// Remove only a non-default disk with no live or trashed references.
pub(crate) async fn remove_disk(scope: &WorkspaceScope, id: &str) -> laravel::Result<()> {
    super::mutate(scope, || async {
        let row = disk(scope, id).await?;
        if row.is_default || rows::disk_count(scope, id, true).await? != 0 {
            return Err(conflict(
                "The default disk or a disk containing files cannot be removed.",
            ));
        }
        rows::delete_disk(scope, id).await
    })
    .await
}

/// Check the framework's disk connection and return a fixed error on failure.
pub(crate) async fn test(settings: &FileSettings, disk: &WorkspaceDisk) -> laravel::Result<()> {
    use futures_util::StreamExt as _;
    let failure = || invalid("disk", "Could not connect to this storage disk.");
    let disk = open(settings, disk).map_err(|_| failure())?;
    if disk
        .directories("")
        .next()
        .await
        .is_some_and(|result| result.is_err())
    {
        return Err(failure());
    }
    Ok(())
}
