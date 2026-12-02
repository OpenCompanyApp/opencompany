-- Compare database objects by definition, independent of OIDs, ownership and data.
-- Normalize NOT NULL to pg_attribute across PostgreSQL 17 and 18.
WITH local_namespaces AS (
    SELECT oid, nspname FROM pg_namespace
    WHERE nspname NOT IN ('pg_catalog', 'information_schema')
      AND nspname NOT LIKE 'pg_toast%'
      AND nspname NOT LIKE 'pg_temp_%'
),
extension_members AS (
    SELECT classid, objid FROM pg_depend WHERE deptype = 'e'
),
relations AS (
    SELECT c.*, n.nspname AS namespace
    FROM pg_class c JOIN local_namespaces n ON c.relnamespace = n.oid
    WHERE NOT EXISTS (
        SELECT FROM extension_members e WHERE e.classid = 'pg_class'::regclass AND e.objid = c.oid
    )
),
objects(category, namespace, relation, definition) AS (
    SELECT 'schema', nspname, '', jsonb_build_array(nspname)
    FROM local_namespaces
    UNION ALL
    SELECT 'extension', n.nspname, '', jsonb_build_array(e.extname)
    FROM pg_extension e JOIN pg_namespace n ON e.extnamespace = n.oid
    WHERE e.extname <> 'plpgsql'
    UNION ALL
    SELECT 'relation', c.namespace, c.relname,
        jsonb_build_array(c.relkind, c.relpersistence, c.relrowsecurity, c.relforcerowsecurity,
                          c.relreplident, c.reloptions, pg_get_partkeydef(c.oid),
                          pg_get_expr(c.relpartbound, c.oid),
                          CASE WHEN c.relkind IN ('v', 'm') THEN pg_get_viewdef(c.oid) END)
    FROM relations c
    WHERE c.relkind NOT IN ('i', 'I', 'S')
    UNION ALL
    SELECT 'column', c.namespace, c.relname,
        jsonb_build_array(a.attname, row_number() OVER (PARTITION BY c.oid ORDER BY a.attnum),
                          format_type(a.atttypid, a.atttypmod), a.attnotnull, a.attidentity,
                          a.attgenerated, a.attcollation::regcollation::text,
                          pg_get_expr(d.adbin, d.adrelid))
    FROM relations c JOIN pg_attribute a ON c.oid = a.attrelid
    LEFT JOIN pg_attrdef d ON d.adrelid = c.oid AND d.adnum = a.attnum
    WHERE c.relkind NOT IN ('i', 'I', 'S') AND a.attnum > 0 AND NOT a.attisdropped
    UNION ALL
    SELECT 'constraint', c.namespace, c.relname,
        jsonb_build_array(k.conname,
            -- Dump/restore can move a cast to text[] into each constant
            -- array element. Normalize these equivalent forms for known checks.
            CASE WHEN (c.relname, k.conname) IN (
                ('channel_members', 'channel_members_v2_role_check'),
                ('approval_requests', 'approval_requests_status_check'),
                ('approval_requests', 'approval_requests_type_check'),
                ('users', 'users_status_check')
            ) THEN regexp_replace(
                regexp_replace(pg_get_constraintdef(k.oid),
                    $$\(\((ARRAY\['[a-z_]+'::character varying(?:, '[a-z_]+'::character varying)*\])\)::text\[\]\)$$,
                    $$(\1)$$),
                $$\(('[a-z_]+'::character varying)\)::text$$, $$\1$$, 'g')
                ELSE pg_get_constraintdef(k.oid)
            END,
            k.convalidated)
    FROM relations c JOIN pg_constraint k ON c.oid = k.conrelid
    WHERE k.contype <> 'n'
    UNION ALL
    SELECT 'index', c.namespace, c.relname,
        jsonb_build_array(pg_get_indexdef(i.indexrelid), i.indisvalid, i.indisready)
    FROM relations c JOIN pg_index i ON c.oid = i.indrelid
    UNION ALL
    SELECT 'trigger', c.namespace, c.relname,
        jsonb_build_array(pg_get_triggerdef(t.oid), t.tgenabled)
    FROM relations c JOIN pg_trigger t ON c.oid = t.tgrelid
    WHERE NOT t.tgisinternal
    UNION ALL
    SELECT 'rule', c.namespace, c.relname, jsonb_build_array(pg_get_ruledef(r.oid), r.ev_enabled)
    FROM relations c JOIN pg_rewrite r ON c.oid = r.ev_class
    WHERE r.rulename <> '_RETURN'
    UNION ALL
    SELECT 'policy', c.namespace, c.relname,
        jsonb_build_array(p.polname, p.polcmd, p.polpermissive, p.polroles,
                          pg_get_expr(p.polqual, c.oid), pg_get_expr(p.polwithcheck, c.oid))
    FROM relations c JOIN pg_policy p ON c.oid = p.polrelid
    UNION ALL
    SELECT 'sequence', c.namespace, COALESCE(owner.relname, ''),
        jsonb_build_array(c.relname, s.seqtypid::regtype::text, s.seqstart, s.seqincrement,
                          s.seqmax, s.seqmin, s.seqcache, s.seqcycle, a.attname)
    FROM relations c JOIN pg_sequence s ON c.oid = s.seqrelid
    LEFT JOIN pg_depend d ON d.classid = 'pg_class'::regclass AND d.objid = c.oid
                         AND d.refclassid = 'pg_class'::regclass AND d.deptype IN ('a', 'i')
    LEFT JOIN relations owner ON owner.oid = d.refobjid
    LEFT JOIN pg_attribute a ON a.attrelid = owner.oid AND a.attnum = d.refobjsubid
    UNION ALL
    SELECT 'routine', n.nspname, '', jsonb_build_array(pg_get_functiondef(p.oid))
    FROM pg_proc p JOIN local_namespaces n ON p.pronamespace = n.oid
    WHERE p.prokind <> 'a' AND NOT EXISTS (
        SELECT FROM extension_members e WHERE e.classid = 'pg_proc'::regclass AND e.objid = p.oid
    )
    UNION ALL
    SELECT 'named object', n.nspname, '', jsonb_build_array(object.type, object.identity)
    FROM pg_depend d JOIN local_namespaces n ON d.refobjid = n.oid
    CROSS JOIN LATERAL pg_identify_object(d.classid, d.objid, d.objsubid) object
    WHERE d.refclassid = 'pg_namespace'::regclass
      AND d.classid NOT IN ('pg_class'::regclass, 'pg_proc'::regclass, 'pg_constraint'::regclass)
      AND NOT EXISTS (
          SELECT FROM extension_members e WHERE e.classid = d.classid AND e.objid = d.objid
      )
)
SELECT category, namespace, relation, definition::text AS definition
FROM objects
ORDER BY category COLLATE "C", namespace COLLATE "C", relation COLLATE "C", definition::text COLLATE "C"
