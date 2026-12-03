//! Fixed PostgreSQL operations for the derived memory index. Every data query
//! binds WorkspaceScope. Only the physical vector index/type is global.

use laravel::{
    db::{self, FromRow},
    str::Uuid,
};
use memory_core::chunking::IndexedChunk;

use crate::models::{docs::Document, memory::Epoch, workspace_scope::WorkspaceScope};

/// Search candidates are internal until the caller returns or reranks a
/// currently authorized document. The database never returns stored vectors.
pub(crate) struct Hit {
    pub id: String,
    pub document_id: String,
    pub content: String,
    pub collection: String,
    pub similarity: f64,
}

impl FromRow for Hit {
    fn from_row(row: &db::AnyRow) -> laravel::Result<Self> {
        Ok(Self {
            id: row.try_get::<Uuid>("id")?.to_string(),
            document_id: row.try_get("document_id")?,
            content: row.try_get("content")?,
            collection: row.try_get("collection")?,
            similarity: row.try_get("similarity")?,
        })
    }
}

/// Workspace generation shared by a queued delivery and its commit check.
pub(crate) async fn epoch(scope: &WorkspaceScope) -> laravel::Result<Epoch> {
    let workspace = scope.id();
    let row = db::query!("SELECT memory_index_epoch FROM public.workspaces WHERE id = {workspace}")
        .select_one()
        .await?;
    row.map(|row| row.try_get("memory_index_epoch"))
        .transpose()
        .map(Option::flatten)
}

/// Called under the workspace root lock before deleting derived state.
pub(crate) async fn advance_epoch(scope: &WorkspaceScope) -> laravel::Result<()> {
    let workspace = scope.id();
    let next = Uuid::new_v4();
    db::query!("UPDATE public.workspaces SET memory_index_epoch = {next} WHERE id = {workspace}")
        .statement()
        .await?;
    Ok(())
}

/// Read a single tenant's cache entry. The key also binds provider, model,
/// configured dimensions and the provider endpoint.
pub(crate) async fn cached(scope: &WorkspaceScope, key: &str) -> laravel::Result<Option<Vec<f32>>> {
    let workspace = scope.id();
    let row = db::query!(
        "SELECT embedding::text AS vector FROM public.embedding_cache
          WHERE workspace_id = {workspace} AND id = {key}"
    )
    .select_one()
    .await?;
    row.map(|row| {
        let value: String = row.try_get("vector")?;
        serde_json::from_str(&value).map_err(|_| laravel::Error::msg("Invalid cached embedding."))
    })
    .transpose()
}

/// Add a finite, validated vector idempotently within the publication transaction.
pub(crate) async fn remember(
    scope: &WorkspaceScope,
    key: &str,
    provider: &str,
    model: &str,
    vector: &[f32],
) -> laravel::Result<()> {
    let workspace = scope.id();
    let encoded = serde_json::to_string(vector)?;
    db::query!(
        "INSERT INTO public.embedding_cache (id, workspace_id, provider, model, embedding, created_at, updated_at)
         VALUES ({key}, {workspace}, {provider}, {model}, {encoded}::text::public.vector, now(), now())
         ON CONFLICT (workspace_id, id) DO NOTHING"
    ).statement().await?;
    Ok(())
}

/// Replace one document's chunks atomically under its workspace lock. A
/// mismatched parent would produce zero inserts even if called incorrectly.
pub(crate) async fn replace(
    scope: &WorkspaceScope,
    document: &Document,
    collection: &str,
    agent: Option<&str>,
    space: Option<&str>,
    chunks: &[(IndexedChunk, Option<Vec<f32>>)],
    preserve_vectors: bool,
) -> laravel::Result<()> {
    let workspace = scope.id();
    let id = document.id.as_str();
    if let Some(vector) = chunks.iter().find_map(|(_, vector)| vector.as_ref()) {
        let dims = i32::try_from(vector.len())?;
        // Serialize the rare installation-wide DDL with other vector writers.
        db::query!("SELECT pg_advisory_xact_lock(1329810720, 2875)")
            .select_one()
            .await?;
        db::query!("SELECT public.prepare_memory_vector({dims})")
            .select_one()
            .await?;
    }

    // Do not pay for replacement writes after an equivalent queue retry.
    // On provider failure, preserve vectors for the unchanged source/space.
    let fingerprint_source = &document.content;
    let format = &document.content_format;
    let expected = i64::try_from(chunks.len())?;
    let hashes = serde_json::to_string(
        &chunks
            .iter()
            .map(|(chunk, _)| &chunk.content_hash)
            .collect::<Vec<_>>(),
    )?;
    let row = db::query!(
        "SELECT count(*) = {expected} AND COALESCE(bool_and(
             COALESCE(source_fingerprint = md5({format}::text || chr(31) || {fingerprint_source}::text)
             AND collection = {collection}
             AND agent_id IS NOT DISTINCT FROM {agent}
             AND embedding_space IS NOT DISTINCT FROM {space}
             AND content_hash = ({hashes}::text::jsonb ->> chunk_index)
             AND ({preserve_vectors} OR (embedding IS NOT NULL) = ({space}::text IS NOT NULL)), false)
         ), true) AS unchanged
         FROM public.document_chunks WHERE workspace_id = {workspace} AND document_id = {id}"
    ).select_one().await?;
    if row.is_some_and(|row| row.try_get::<bool>("unchanged").unwrap_or(false)) {
        return Ok(());
    }
    db::query!(
        "DELETE FROM public.document_chunks WHERE workspace_id = {workspace} AND document_id = {id}"
    )
    .statement()
    .await?;
    for (chunk, vector) in chunks {
        let key = Uuid::new_v4();
        let ordinal = i32::try_from(chunk.chunk_index)?;
        let vector = vector.as_ref().map(serde_json::to_string).transpose()?;
        let text = &chunk.content;
        let hash = &chunk.content_hash;
        db::query!(
            "INSERT INTO public.document_chunks
             (id, workspace_id, document_id, content, content_hash, embedding, collection,
              agent_id, chunk_index, source_fingerprint, embedding_space, metadata, created_at, updated_at)
             SELECT {key}, d.workspace_id, d.id, {text}, {hash}, {vector}::text::public.vector,
                    {collection}, {agent}, {ordinal},
                    md5(d.content_format || chr(31) || d.content), {space},
                    jsonb_build_object('title', d.title, 'updated_at', to_char(d.updated_at, 'YYYY-MM-DD')), now(), now()
             FROM public.documents d WHERE d.workspace_id = {workspace} AND d.id = {id}"
        ).statement().await?;
    }
    Ok(())
}

/// Rank authorized candidate IDs by FTS and literal keyword matches. The
/// ILIKE pattern escapes wildcard input and uses the content trigram index.
pub(crate) async fn lexical(
    scope: &WorkspaceScope,
    allowed: &str,
    query: &str,
    limit: i64,
) -> laravel::Result<Vec<Hit>> {
    let workspace = scope.id();
    let tsquery = memory_core::search::ts_query(query);
    let query = literal_pattern(query);
    db::query!(
        "SELECT c.id, c.document_id, c.content, c.collection,
                GREATEST(ts_rank(c.search_vector, to_tsquery('english', {tsquery})),
                    CASE WHEN c.content ILIKE {query} THEN 0.01 ELSE 0 END)::float8 AS similarity
         FROM public.document_chunks c
         JOIN public.documents d ON d.id = c.document_id AND d.workspace_id = c.workspace_id
         WHERE c.workspace_id = {workspace}
           AND c.document_id IN (SELECT jsonb_array_elements_text({allowed}::text::jsonb))
           AND d.deleted_at IS NULL AND NOT d.is_folder
           AND (c.source_fingerprint = md5(d.content_format || chr(31) || d.content)
                OR (c.source_fingerprint IS NULL AND d.content_format = 'markdown'
                    AND position(c.content in d.content) > 0))
           AND (c.search_vector @@ to_tsquery('english', {tsquery}) OR c.content ILIKE {query})
         ORDER BY similarity DESC, c.id
         LIMIT {limit}"
    )
    .select_as()
    .await
}

/// Return deduplicated IDs from current chunks only. Callers must bound the
/// allowed IDs to their readable subtree and verify matches against live bytes.
pub(crate) async fn literal_documents(
    scope: &WorkspaceScope,
    allowed: &[&str],
    needle: &str,
    ignore_case: bool,
    limit: usize,
) -> laravel::Result<Vec<String>> {
    if allowed.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let workspace = scope.id();
    let allowed = serde_json::to_string(allowed)?;
    let pattern = literal_pattern(needle);
    let limit = i64::try_from(limit)?;
    db::query!(
        "SELECT DISTINCT c.document_id
           FROM public.document_chunks c
           JOIN public.documents d ON d.id = c.document_id AND d.workspace_id = c.workspace_id
          WHERE c.workspace_id = {workspace}
            AND c.document_id IN (SELECT jsonb_array_elements_text({allowed}::text::jsonb))
            AND d.deleted_at IS NULL AND NOT d.is_folder AND NOT d.is_system
            AND c.source_fingerprint = md5(d.content_format || chr(31) || d.content)
            AND (({ignore_case} AND c.content ILIKE {pattern})
              OR (NOT {ignore_case} AND c.content LIKE {pattern}))
          ORDER BY c.document_id
          LIMIT {limit}"
    )
    .select()
    .await?
    .into_iter()
    .map(|row| row.try_get("document_id"))
    .collect()
}

fn literal_pattern(query: &str) -> String {
    format!(
        "%{}%",
        query
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    )
}

/// Compare only vectors created in the resolved embedding space, and use
/// native cosine order so PostgreSQL can choose the expression HNSW index.
pub(crate) async fn vector(
    scope: &WorkspaceScope,
    allowed: &str,
    space: &str,
    vector: &[f32],
    minimum: f64,
    limit: i64,
) -> laravel::Result<Vec<Hit>> {
    let workspace = scope.id();
    let encoded = serde_json::to_string(vector)?;
    db::query!(
        "SELECT * FROM public.memory_vector_hits({workspace}, {allowed}::text::jsonb,
                  {space}, {encoded}::text::public.vector, {minimum}, {limit})
         ORDER BY similarity DESC, id"
    )
    .select_as()
    .await
}
