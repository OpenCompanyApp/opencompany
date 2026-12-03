//! Evolve PHP's memory index for lexical-only rows and workspace-scoped cache keys.

use laravel::db::AnyTransaction;

/// Keep legacy vectors in place until reindex. The source fingerprint and
/// embedding space protect reads from obsolete document or provider content.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.document_chunks
            ALTER COLUMN embedding DROP NOT NULL,
            ADD COLUMN source_fingerprint text,
            ADD COLUMN embedding_space text,
            DROP CONSTRAINT document_chunks_document_id_foreign,
            ADD CONSTRAINT document_chunks_scoped_document
                FOREIGN KEY (workspace_id, document_id)
                REFERENCES public.documents (workspace_id, id) ON DELETE CASCADE;
         ALTER TABLE public.embedding_cache
            DROP CONSTRAINT embedding_cache_pkey,
            ADD PRIMARY KEY (workspace_id, id);
         ALTER TABLE public.workspaces ADD COLUMN memory_index_epoch uuid;
         CREATE INDEX document_chunks_content_trgm_idx ON public.document_chunks
             USING gin (content gin_trgm_ops);

         CREATE FUNCTION public.prepare_memory_vector(dims integer) RETURNS void
         LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
         DECLARE
            typmod integer;
            index_name text := 'document_chunks_vector_' || dims || '_idx';
         BEGIN
            IF dims < 1 OR dims > 16000 THEN
                RAISE EXCEPTION 'Invalid embedding dimensions';
            END IF;
            SELECT atttypmod INTO typmod FROM pg_attribute
             WHERE attrelid = 'public.document_chunks'::regclass AND attname = 'embedding';
            -- Constrain the first uniform index. If a second workspace uses a
            -- different width, preserve both widths with per-width expressions.
            IF typmod > 0 AND typmod <> dims THEN
                DROP INDEX IF EXISTS public.document_chunks_embedding_idx;
                ALTER TABLE public.document_chunks ALTER COLUMN embedding TYPE public.vector;
            ELSIF typmod = -1 AND dims <= 2000
                AND NOT EXISTS (SELECT 1 FROM public.document_chunks WHERE embedding IS NOT NULL)
                AND to_regclass('public.' || index_name) IS NULL THEN
                EXECUTE format('ALTER TABLE public.document_chunks ALTER COLUMN embedding TYPE public.vector(%s)', dims);
            END IF;
            IF dims <= 2000 AND to_regclass('public.' || index_name) IS NULL THEN
                EXECUTE format('CREATE INDEX %I ON public.document_chunks USING hnsw
                    (((CASE WHEN public.vector_dims(embedding) = %s THEN embedding END)::public.vector(%s))
                    public.vector_cosine_ops)', index_name, dims, dims);
            END IF;
         END $$;

         CREATE FUNCTION public.memory_vector_hits(
            tenant uuid, allowed jsonb, space text, input public.vector, cutoff double precision, cap bigint
         ) RETURNS TABLE(id uuid, document_id varchar, content text, collection varchar,
                         similarity double precision)
         LANGUAGE plpgsql STABLE SET search_path = pg_catalog, public AS $$
         DECLARE dims integer := public.vector_dims(input);
         BEGIN
            RETURN QUERY EXECUTE format('
                SELECT c.id, c.document_id, c.content, c.collection,
                       1 - ((CASE WHEN public.vector_dims(c.embedding) = %1$s
                                  THEN c.embedding END)::public.vector(%1$s) <=> $4)
                FROM public.document_chunks c
                JOIN public.documents d ON d.id = c.document_id AND d.workspace_id = c.workspace_id
                WHERE c.workspace_id = $1 AND c.embedding_space = $3
                  AND c.document_id IN (SELECT jsonb_array_elements_text($2))
                  AND d.deleted_at IS NULL AND NOT d.is_folder
                  AND c.source_fingerprint = md5(d.content_format || chr(31) || d.content)
                  AND ((CASE WHEN public.vector_dims(c.embedding) = %1$s
                             THEN c.embedding END)::public.vector(%1$s) <=> $4) <= 1 - $5
                ORDER BY (CASE WHEN public.vector_dims(c.embedding) = %1$s
                               THEN c.embedding END)::public.vector(%1$s) <=> $4
                LIMIT $6', dims)
            USING tenant, allowed, space, input, cutoff, cap;
         END $$;",
    )
    .unprepared()
    .await?;
    Ok(())
}
