-- Match Laravel for Rust 0.1.4's session, cache and queue migration macros.
-- These stores use different payloads from PHP even where the column names agree.
-- OpenCompany account IDs are strings, including the user_id the session store binds.
CREATE TABLE public.web_sessions (
    id varchar(255) PRIMARY KEY,
    user_id varchar(255),
    ip_address varchar(45),
    user_agent text,
    payload text NOT NULL,
    last_activity timestamp NOT NULL
);
CREATE INDEX web_sessions_user_id_index ON public.web_sessions (user_id);
CREATE INDEX web_sessions_last_activity_index ON public.web_sessions (last_activity);

CREATE TABLE public.web_cache (
    key varchar(255) PRIMARY KEY,
    value text NOT NULL,
    expiration timestamp NOT NULL
);
CREATE INDEX web_cache_expiration_index ON public.web_cache (expiration);

CREATE TABLE public.web_cache_locks (
    key varchar(255) PRIMARY KEY,
    owner varchar(255) NOT NULL,
    expiration timestamp NOT NULL
);
CREATE INDEX web_cache_locks_expiration_index ON public.web_cache_locks (expiration);

CREATE TABLE public.web_jobs (
    id bigserial PRIMARY KEY,
    queue varchar(255) NOT NULL,
    payload text NOT NULL,
    attempts integer NOT NULL DEFAULT 0,
    reserved_at timestamp,
    available_at timestamp NOT NULL,
    created_at timestamp NOT NULL
);
CREATE INDEX web_jobs_queue_index ON public.web_jobs (queue);

CREATE TABLE public.web_failed_jobs (
    id bigserial PRIMARY KEY,
    job_id varchar(36) NOT NULL UNIQUE,
    connection varchar(255) NOT NULL,
    queue varchar(255) NOT NULL,
    payload text NOT NULL,
    error text NOT NULL,
    failed_at timestamp NOT NULL
);
CREATE INDEX web_failed_jobs_connection_queue_failed_at_index ON public.web_failed_jobs (connection, queue, failed_at);

CREATE TABLE public.web_job_batches (
    id varchar(36) PRIMARY KEY,
    name varchar(255),
    total_jobs integer NOT NULL,
    pending_jobs integer NOT NULL,
    failed_jobs integer NOT NULL,
    options text NOT NULL,
    created_at timestamp NOT NULL,
    cancelled_at timestamp,
    finished_at timestamp
);

CREATE TABLE public.web_job_batch_jobs (
    batch_id varchar(36) NOT NULL,
    job_id varchar(36) NOT NULL,
    status varchar(16) NOT NULL,
    PRIMARY KEY (batch_id, job_id)
);
