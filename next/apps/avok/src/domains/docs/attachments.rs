//! Govern attachment placements over the shared workspace Files repository.

use laravel::http::UploadedFile;

use crate::{
    config::files::FileSettings,
    domains::files::attachments::{self, Placement},
};

use crate::models::{
    docs::{self, Attachment},
    files::{self, NewFile, WorkspaceFile},
};

use super::{Documents, Tree};

/// A placement's metadata and byte location, available after document policy.
pub(crate) struct DocumentAttachment {
    pub row: Attachment,
    pub disk: String,
    pub path: String,
}

impl Documents {
    /// List placements belonging to one readable active document.
    pub(crate) async fn attachments(&self, id: &str) -> laravel::Result<Vec<Attachment>> {
        docs::inspect(&self.scope, async || {
            self.read(id).await?;
            docs::attachments(&self.scope, id).await
        })
        .await
    }

    /// Resolve a placement and the underlying workspace File after authorization.
    pub(crate) async fn attachment(
        &self,
        id: &str,
        attachment: &str,
    ) -> laravel::Result<DocumentAttachment> {
        docs::inspect(&self.scope, async || {
            self.read(id).await?;
            let row = docs::attachment(&self.scope, id, attachment).await?;
            self.attachment_file(row).await
        })
        .await
    }

    /// Authorize before writing bytes and recheck in the metadata transaction.
    /// Compensate a failed transaction by removing the staged file.
    pub(crate) async fn upload_attachment(
        &self,
        id: &str,
        upload: &UploadedFile,
        settings: &FileSettings,
    ) -> laravel::Result<Attachment> {
        self.attachment_write(id).await?;
        let mut staged = None;
        let result = docs::mutate(&self.scope, async || {
            self.attachment_write(id).await?;
            let file = attachments::stage(
                &self.scope,
                settings,
                &self.actor,
                Placement::Document,
                upload,
                &mut staged,
            )
            .await?;
            let path = file
                .storage_path
                .as_deref()
                .ok_or_else(|| laravel::abort(404))?;
            let placement = docs::attach_file(&self.scope, id, &file, path).await?;
            self.event("document.attachment_created", id, &placement.id)
                .await?;
            Ok(placement)
        })
        .await;
        if result.is_err()
            && let Some(object) = staged
        {
            object.discard().await;
        }
        result
    }

    /// Revoke the placement and trash the owned File. Historical PHP bytes
    /// are entered into the same Files trash lifecycle without copying them.
    pub(crate) async fn delete_attachment(
        &self,
        id: &str,
        attachment: &str,
    ) -> laravel::Result<()> {
        docs::mutate(&self.scope, async || {
            self.attachment_write(id).await?;
            let row = docs::attachment(&self.scope, id, attachment).await?;
            self.trash_attachment_file(row).await?;
            docs::delete_attachment(&self.scope, attachment).await?;
            self.event("document.attachment_deleted", id, attachment)
                .await
        })
        .await
    }

    /// Validate document authority through the engine before any file mutation.
    async fn attachment_write(&self, id: &str) -> laravel::Result<()> {
        let tree = Tree::scoped(&self.scope).await?;
        let doc = tree.find(id, Some(false))?;
        self.authorize(&tree, doc, "document.write")
    }

    /// Put the Files record in trash, making legacy attachments participate in
    /// the same retention lifecycle when their last placement is removed.
    pub(super) async fn trash_attachment_file(&self, row: Attachment) -> laravel::Result<()> {
        let id = if let Some(id) = row.file_id {
            id
        } else {
            let path = self.legacy_path(&row)?;
            let disk =
                attachments::legacy_disk(&self.scope, Placement::Document, &path, "public").await?;
            files::insert_document_file(
                &self.scope,
                NewFile {
                    owner_id: &row.uploaded_by_id,
                    name: &row.original_name,
                    mime_type: &row.mime_type,
                    size: row.size,
                    storage_disk: &disk,
                    storage_path: &path,
                    chat_attachment_only: false,
                },
            )
            .await?
            .id
        };
        files::trash_document_file(&self.scope, &id, &self.actor).await
    }

    async fn attachment_file(&self, mut row: Attachment) -> laravel::Result<DocumentAttachment> {
        if let Some(id) = &row.file_id {
            let file = files::file(&self.scope, id)
                .await?
                .filter(|file| file.document_attachment_only)
                .ok_or_else(|| laravel::abort(404))?;
            let WorkspaceFile {
                storage_disk,
                storage_path,
                name,
                mime_type,
                size,
                ..
            } = file;
            row.original_name = name;
            row.mime_type = mime_type.unwrap_or_else(|| "application/octet-stream".into());
            row.size = size.unwrap_or_default();
            return Ok(DocumentAttachment {
                row,
                disk: storage_disk.ok_or_else(|| laravel::abort(404))?,
                path: storage_path.ok_or_else(|| laravel::abort(404))?,
            });
        }
        let path = self.legacy_path(&row)?;
        let disk =
            attachments::legacy_disk(&self.scope, Placement::Document, &path, "public").await?;
        Ok(DocumentAttachment { row, disk, path })
    }

    /// Only authorize the known PHP workspace path. Never read an arbitrary
    /// persisted URL or allow a stored filename to escape the attachment prefix.
    fn legacy_path(&self, row: &Attachment) -> laravel::Result<String> {
        if row.filename.is_empty()
            || matches!(row.filename.as_str(), "." | "..")
            || row.filename.contains(['/', '\\'])
        {
            return Err(laravel::abort(404));
        }
        let path = format!("{}/document-attachments/{}", self.scope.id(), row.filename);
        if row.url != path && row.url.strip_prefix("/storage/") != Some(path.as_str()) {
            return Err(laravel::abort(404));
        }
        Ok(path)
    }
}
