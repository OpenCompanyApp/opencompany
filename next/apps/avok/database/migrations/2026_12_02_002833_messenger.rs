//! Add durable chat ownership, trash and File-backed attachment references.

use laravel::db::AnyTransaction;

/// Backfill the adopted PHP rows before enforcing same-workspace references.
/// The historical attachment table remains available for rollback and audit.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        r#"
        ALTER TABLE public.channels ADD UNIQUE (id, workspace_id);
        ALTER TABLE public.channels ALTER COLUMN last_message_at TYPE timestamp(6);
        ALTER TABLE public.channel_members ALTER COLUMN joined_at TYPE timestamp(6);
        ALTER TABLE public.channel_members ALTER COLUMN last_read_at TYPE timestamp(6);

        ALTER TABLE public.messages ADD COLUMN workspace_id uuid;
        UPDATE public.messages m SET workspace_id = c.workspace_id,
            created_at = coalesce(m.created_at, m."timestamp")
            FROM public.channels c WHERE m.channel_id = c.id;
        ALTER TABLE public.messages
            ALTER COLUMN workspace_id SET NOT NULL,
            ADD FOREIGN KEY (channel_id, workspace_id)
                REFERENCES public.channels (id, workspace_id) ON DELETE CASCADE,
            ADD UNIQUE (id, channel_id),
            ALTER COLUMN "timestamp" TYPE timestamp(6),
            ALTER COLUMN created_at TYPE timestamp(6),
            ALTER COLUMN created_at SET NOT NULL,
            ADD COLUMN edited_at timestamp(6),
            ADD COLUMN deleted_at timestamp(6),
            ADD COLUMN deleted_by varchar(255) REFERENCES public.users (id) ON DELETE SET NULL;

        -- Earlier runtime writers supply the channel and message timestamp.
        -- Fill only omitted values. The composite FK still rejects a supplied
        -- workspace that differs from the channel's owner.
        CREATE FUNCTION public.chat_fill_message_scope() RETURNS trigger
            LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
        BEGIN
            IF NEW.workspace_id IS NULL THEN
                SELECT c.workspace_id INTO NEW.workspace_id
                    FROM public.channels c WHERE c.id = NEW.channel_id;
            END IF;
            NEW.created_at := coalesce(NEW.created_at, NEW."timestamp");
            RETURN NEW;
        END;
        $$;
        CREATE TRIGGER chat_fill_message_scope BEFORE INSERT ON public.messages
            FOR EACH ROW WHEN (NEW.workspace_id IS NULL OR NEW.created_at IS NULL)
            EXECUTE FUNCTION public.chat_fill_message_scope();

        -- Invalid historical reply pointers must never expose another channel's IDs.
        UPDATE public.messages m SET reply_to_id = NULL FROM public.messages r
            WHERE m.reply_to_id = r.id AND m.channel_id <> r.channel_id;
        ALTER TABLE public.messages
            ADD FOREIGN KEY (reply_to_id, channel_id)
                REFERENCES public.messages (id, channel_id) ON DELETE SET NULL (reply_to_id);

        -- The nullable legacy copy is not trusted as the DM ownership source.
        UPDATE public.direct_messages d SET workspace_id = c.workspace_id
            FROM public.channels c
            WHERE d.channel_id = c.id AND d.workspace_id IS DISTINCT FROM c.workspace_id;
        ALTER TABLE public.direct_messages
            ADD FOREIGN KEY (channel_id, workspace_id)
                REFERENCES public.channels (id, workspace_id);

        CREATE INDEX chat_messages_history ON public.messages
            (workspace_id, channel_id, created_at DESC, id DESC) WHERE deleted_at IS NULL;
        CREATE INDEX chat_messages_thread ON public.messages
            (workspace_id, channel_id, reply_to_id, created_at DESC, id DESC)
            WHERE deleted_at IS NULL AND reply_to_id IS NOT NULL;

        ALTER TABLE public.workspace_files
            ADD UNIQUE (id, workspace_id),
            ADD COLUMN chat_attachment_only boolean NOT NULL DEFAULT false;
        CREATE TABLE public.chat_attachments (
            id varchar(255) PRIMARY KEY,
            workspace_id uuid NOT NULL,
            channel_id varchar(255) NOT NULL,
            file_id varchar(255) NOT NULL,
            message_id varchar(255),
            FOREIGN KEY (channel_id, workspace_id)
                REFERENCES public.channels (id, workspace_id) ON DELETE CASCADE,
            FOREIGN KEY (file_id, workspace_id)
                REFERENCES public.workspace_files (id, workspace_id) ON DELETE CASCADE,
            FOREIGN KEY (message_id, channel_id)
                REFERENCES public.messages (id, channel_id) ON DELETE CASCADE
        );
        CREATE INDEX chat_attachments_message ON public.chat_attachments (workspace_id, message_id);
        CREATE INDEX chat_attachments_file ON public.chat_attachments (workspace_id, file_id);

        -- Reuse existing Files references. For old chat-only uploads, create the
        -- Files metadata with its original disk/path. Unrecognized or unsafe
        -- locations keep their historical row but are never served.
        WITH legacy AS (
            -- PHP also stores a channel for staged attachments. Use the
            -- posted message's channel to scope the imported file link.
            SELECT a.id, a.message_id, a.original_name, a.url, a.mime_type,
                a.size, a.uploaded_by_id, a.created_at, a.updated_at,
                m.workspace_id, m.channel_id, gen_random_uuid()::text AS file_id
            FROM public.message_attachments a JOIN public.messages m ON m.id = a.message_id
            WHERE a.size >= 0 AND a.filename NOT IN ('.', '..')
                AND a.filename ~ '^[A-Za-z0-9._-]+$'
                AND a.url IN (m.workspace_id || '/message-attachments/' || a.filename,
                            '/storage/' || m.workspace_id || '/message-attachments/' || a.filename)
        ), adopted AS (
            INSERT INTO public.workspace_files AS f
                (id, workspace_id, name, storage_disk, storage_path, mime_type,
                size, owner_id, created_at, updated_at, chat_attachment_only)
            SELECT l.file_id, l.workspace_id, l.original_name,
                CASE WHEN l.url LIKE '/storage/%' THEN 'public' ELSE 'local' END,
                regexp_replace(l.url, '^/storage/', ''),
                l.mime_type, l.size, l.uploaded_by_id, l.created_at, l.updated_at, true
            FROM legacy l RETURNING f.id
        )
        INSERT INTO public.chat_attachments (id, workspace_id, channel_id, file_id, message_id)
            SELECT l.id, l.workspace_id, l.channel_id, l.file_id, l.message_id
            FROM legacy l JOIN adopted a ON a.id = l.file_id;

        INSERT INTO public.chat_attachments (id, workspace_id, channel_id, file_id, message_id)
        SELECT a.id, m.workspace_id, m.channel_id, f.id, m.id
        FROM public.message_attachments a JOIN public.messages m ON m.id = a.message_id
        JOIN public.workspace_files f ON f.workspace_id = m.workspace_id AND NOT f.is_folder
            AND a.url = '/api/files/' || f.id || '/download';
        "#,
    )
    .unprepared()
    .await?;
    Ok(())
}
