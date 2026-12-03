//! The simulated computer's entire disk. It contains only the bridge image
//! and private scratch files, and never opens a host path.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::Arc,
};

use serde_json::json;
use vfs_shell::{
    Content, Entry, FileKind, Filesystem, Mutation, MutationResult, ShellError, WriteAuthorization,
    normalize_path,
};

pub(super) const HOME: &str = "/home/agent";
pub(super) const MOUNT: &str = "/mnt/oc";
pub(super) const CONTENT_BYTES: usize = 2_000_000;
type Result<T> = std::result::Result<T, ShellError>;

/// The exact bytes and version recorded together at pull time. Copies keep
/// this base even after the snapshot is refreshed.
pub(super) struct Origin {
    pub path: String,
    pub version: Option<String>,
    pub bytes: Vec<u8>,
}

#[derive(Clone)]
pub(super) struct File {
    pub bytes: Vec<u8>,
    pub origin: Option<Arc<Origin>>,
}

#[derive(Default)]
pub(super) struct Image {
    pub directories: BTreeSet<String>,
    pub files: Vec<Origin>,
}

#[derive(Default)]
pub(super) struct Disk {
    files: BTreeMap<String, File>,
    dirs: BTreeSet<String>,
    reads: BTreeMap<String, Arc<Origin>>,
    pub pulled_at: String,
}

impl Disk {
    pub fn new() -> Self {
        let mut disk = Self::default();
        for path in ["/tmp", MOUNT, "/home/agent/work"] {
            disk.mkdir(path);
        }
        disk
    }

    pub fn refresh(&mut self, roots: &[String], image: Image, time: String) {
        self.files.retain(|path, _| !covered(path, roots));
        self.dirs.retain(|path| !covered(path, roots));
        self.mkdir(MOUNT);
        for dir in image.directories {
            self.mkdir(&format!("{MOUNT}{dir}"));
        }
        for origin in image.files {
            let path = format!("{MOUNT}{}", origin.path);
            self.mkdir(parent(&path));
            self.files.insert(
                path,
                File {
                    bytes: origin.bytes.clone(),
                    origin: Some(Arc::new(origin)),
                },
            );
        }
        self.pulled_at = time;
    }

    pub fn take_reads(&mut self) -> Vec<Arc<Origin>> {
        std::mem::take(&mut self.reads).into_values().collect()
    }

    pub fn snapshot(&self) -> impl Iterator<Item = Arc<Origin>> + '_ {
        self.files
            .iter()
            .filter(|(path, _)| within(path, MOUNT))
            .filter_map(|(_, file)| file.origin.clone())
    }

    pub fn current(&self, path: &str) -> Option<File> {
        self.files.get(path).cloned()
    }

    fn mkdir(&mut self, path: &str) {
        let mut current = path;
        while self.dirs.insert(current.to_owned()) && current != "/" {
            current = parent(current);
        }
    }

    fn entry(&self, path: &str) -> Result<Entry> {
        let (kind, size) = if self.dirs.contains(path) {
            (FileKind::Directory, None)
        } else {
            let file = self.files.get(path).ok_or_else(|| missing(path))?;
            (FileKind::File, Some(file.bytes.len()))
        };
        Ok(Entry {
            name: path.rsplit('/').next().unwrap_or(path).into(),
            path: path.into(),
            kind,
            size,
            canonical_path: None,
            version: None,
            capabilities: if within(path, MOUNT) {
                vec!["read".into(), "browse".into()]
            } else {
                vec!["read".into(), "browse".into(), "write".into()]
            },
            metadata: Default::default(),
            alias: false,
        })
    }
}

/// Map the shell's normalized tilde path to PHP's fixed virtual home.
pub(super) fn path(raw: &str, cwd: &str) -> String {
    let normalized = normalize_path(raw, cwd);
    if let Some((_, relative)) = normalized.split_once("/~/") {
        return format!("{HOME}/{relative}");
    }
    if normalized.ends_with("/~") {
        return HOME.into();
    }
    normalized
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or(
        "/",
        |(parent, _)| if parent.is_empty() { "/" } else { parent },
    )
}

fn within(path: &str, dir: &str) -> bool {
    path == dir
        || path
            .strip_prefix(dir)
            .is_some_and(|tail| tail.starts_with('/'))
}

fn covered(path: &str, roots: &[String]) -> bool {
    roots.iter().any(|root| {
        let dir = format!("{MOUNT}{}", root.trim_end_matches('/'));
        within(path, &dir)
    })
}

fn missing(path: &str) -> ShellError {
    ShellError::new(
        "not_found",
        format!("{path}: No such file or directory"),
        json!({}),
    )
}

fn writable(path: &str) -> Result<()> {
    if path == "/dev/null"
        || (within(path, HOME) && path != HOME)
        || (within(path, "/tmp") && path != "/tmp")
    {
        return Ok(());
    }
    let message = if within(path, MOUNT) {
        "Read-only file system (the /mnt/oc snapshot cannot be edited; copy it to /home/agent and use `oc vfs push`)"
    } else {
        "Permission denied"
    };
    Err(ShellError::new(
        "permission_denied",
        format!("{path}: {message}"),
        json!({}),
    ))
}

/// Local callbacks share the disk with `oc` for this shell invocation only.
pub(super) struct LocalFs(pub Rc<RefCell<Disk>>);

impl Filesystem for LocalFs {
    fn assert_bound_workspace(&mut self) -> Result<()> {
        Ok(())
    }

    fn check_directory(&mut self, target: &str) -> Result<()> {
        let target = path(target, "/");
        self.0
            .borrow()
            .dirs
            .contains(&target)
            .then_some(())
            .ok_or_else(|| missing(&target))
    }

    fn stat(&mut self, target: &str) -> Result<Entry> {
        self.0.borrow().entry(&path(target, "/"))
    }

    fn list_bounded(&mut self, target: &str, entries: usize, scanned: usize) -> Result<Vec<Entry>> {
        let target = path(target, "/");
        self.check_directory(&target)?;
        let disk = self.0.borrow();
        let children: BTreeSet<_> = disk
            .dirs
            .iter()
            .chain(disk.files.keys())
            .filter(|child| **child != target && parent(child) == target)
            .collect();
        children
            .into_iter()
            .take(entries.min(scanned))
            .map(|child| disk.entry(child))
            .collect()
    }

    fn read_content(&mut self, target: &str, limit: usize) -> Result<Content> {
        let target = path(target, "/");
        let mut disk = self.0.borrow_mut();
        let file = disk.current(&target).ok_or_else(|| missing(&target))?;
        if file.bytes.len() > limit {
            return Err(ShellError::invalid(
                "Local file exceeds the shell read limit.",
            ));
        }
        if within(&target, MOUNT)
            && let Some(origin) = file.origin
        {
            disk.reads.insert(target, origin);
        }
        Ok(Content {
            bytes: file.bytes,
            version: None,
        })
    }

    fn authorize_write(&mut self, request: WriteAuthorization<'_>) -> Result<()> {
        writable(&path(request.path, "/"))
    }

    fn is_plain_file_path(&self, _: &str) -> bool {
        true
    }

    fn overwrite(&mut self, target: &str, bytes: &[u8], _: Option<&str>) -> Result<()> {
        let target = path(target, "/");
        writable(&target)?;
        if target == "/dev/null" {
            return Ok(());
        }
        let mut disk = self.0.borrow_mut();
        if disk.dirs.contains(&target) || bytes.len() > CONTENT_BYTES {
            return Err(ShellError::invalid(
                "Local target is a directory or exceeds the file limit.",
            ));
        }
        disk.mkdir(parent(&target));
        let file = disk.files.entry(target).or_insert(File {
            bytes: Vec::new(),
            origin: None,
        });
        file.bytes = bytes.to_vec();
        Ok(())
    }

    fn patch_text(&mut self, _: &str, _: &str, _: Option<&str>) -> Result<()> {
        Err(ShellError::unsupported(
            "Edit local files with sed, or use `oc vfs patch`.",
        ))
    }

    fn mutate(&mut self, operation: Mutation<'_>) -> Result<MutationResult> {
        let (target, status) = match operation {
            Mutation::Directory(target) => {
                let target = path(target, "/");
                writable(&target)?;
                self.0.borrow_mut().mkdir(&target);
                (target, "created")
            }
            Mutation::Create(target) | Mutation::Touch(target) => {
                let target = path(target, "/");
                writable(&target)?;
                if self.0.borrow().current(&target).is_none() {
                    self.overwrite(&target, b"", None)?;
                }
                (target, "created")
            }
            Mutation::Truncate(target) => {
                self.overwrite(target, b"", None)?;
                (path(target, "/"), "updated")
            }
            Mutation::Copy {
                source,
                destination,
            } => (self.transfer(source, destination, false)?, "copied"),
            Mutation::Move {
                source,
                destination,
                ..
            } => (self.transfer(source, destination, true)?, "moved"),
            Mutation::Remove {
                path: target,
                recursive,
            } => {
                let target = path(target, "/");
                writable(&target)?;
                let mut disk = self.0.borrow_mut();
                if disk.dirs.contains(&target) && !recursive {
                    return Err(ShellError::invalid("Use rm -r for local directories."));
                }
                disk.dirs.retain(|entry| !within(entry, &target));
                disk.files.retain(|entry, _| !within(entry, &target));
                (target, "removed")
            }
        };
        Ok(MutationResult {
            status: status.into(),
            path: target,
        })
    }
}

impl LocalFs {
    fn transfer(&mut self, source: &str, destination: &str, moving: bool) -> Result<String> {
        let source = path(source, "/");
        let destination = path(destination, "/");
        writable(&destination)?;
        if moving {
            writable(&source)?;
        }
        let mut disk = self.0.borrow_mut();
        let file = disk.current(&source).ok_or_else(|| missing(&source))?;
        if source != destination {
            if moving {
                disk.files.remove(&source);
            }
            disk.mkdir(parent(&destination));
            disk.files.insert(destination.clone(), file);
        }
        Ok(destination)
    }
}
