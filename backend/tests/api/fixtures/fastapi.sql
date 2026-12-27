-- A database of the former FastAPI version, exactly as that program wrote it: its Alembic
-- revision 0001_initial created the tables, and two synthetic accounts were filled through
-- its HTTP API. (As committed, the program failed on its first query. For this fixture,
-- User.shares was given the argument foreign_keys="Share.owner_id".)
--
-- The contents of the four files are in legacy.rs. Both passwords are the one used there.
CREATE TABLE public.activity_logs (
    id integer NOT NULL,
    user_id integer,
    action character varying(100) NOT NULL,
    resource_type character varying(50),
    resource_id integer,
    created_at timestamp without time zone DEFAULT CURRENT_TIMESTAMP
);
CREATE SEQUENCE public.activity_logs_id_seq
    AS integer
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;
ALTER SEQUENCE public.activity_logs_id_seq OWNED BY public.activity_logs.id;
CREATE TABLE public.alembic_version (
    version_num character varying(32) NOT NULL
);
CREATE TABLE public.files (
    id integer NOT NULL,
    owner_id integer NOT NULL,
    parent_id integer,
    name character varying(255) NOT NULL,
    storage_key character varying(255) NOT NULL,
    mime_type character varying(100),
    size_bytes bigint NOT NULL,
    checksum character varying(64) NOT NULL,
    version integer DEFAULT 1 NOT NULL,
    created_at timestamp without time zone DEFAULT CURRENT_TIMESTAMP,
    updated_at timestamp without time zone DEFAULT CURRENT_TIMESTAMP,
    deleted_at timestamp without time zone
);
CREATE SEQUENCE public.files_id_seq
    AS integer
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;
ALTER SEQUENCE public.files_id_seq OWNED BY public.files.id;
CREATE TABLE public.sessions (
    id integer NOT NULL,
    user_id integer NOT NULL,
    token_hash character varying(255) NOT NULL,
    device_name character varying(100),
    created_at timestamp without time zone DEFAULT CURRENT_TIMESTAMP,
    expires_at timestamp without time zone NOT NULL,
    revoked_at timestamp without time zone
);
CREATE SEQUENCE public.sessions_id_seq
    AS integer
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;
ALTER SEQUENCE public.sessions_id_seq OWNED BY public.sessions.id;
CREATE TABLE public.shares (
    id integer NOT NULL,
    file_id integer NOT NULL,
    owner_id integer NOT NULL,
    recipient_user_id integer,
    share_token_hash character varying(255) NOT NULL,
    permissions character varying(50) DEFAULT 'read'::character varying NOT NULL,
    expires_at timestamp without time zone,
    created_at timestamp without time zone DEFAULT CURRENT_TIMESTAMP
);
CREATE SEQUENCE public.shares_id_seq
    AS integer
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;
ALTER SEQUENCE public.shares_id_seq OWNED BY public.shares.id;
CREATE TABLE public.user_storage (
    id integer NOT NULL,
    user_id integer NOT NULL,
    quota_bytes bigint DEFAULT '0'::bigint NOT NULL,
    used_bytes bigint DEFAULT '0'::bigint NOT NULL,
    created_at timestamp without time zone DEFAULT CURRENT_TIMESTAMP,
    updated_at timestamp without time zone DEFAULT CURRENT_TIMESTAMP
);
CREATE SEQUENCE public.user_storage_id_seq
    AS integer
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;
ALTER SEQUENCE public.user_storage_id_seq OWNED BY public.user_storage.id;
CREATE TABLE public.users (
    id integer NOT NULL,
    username character varying(50) NOT NULL,
    email character varying(255) NOT NULL,
    password_hash character varying(255) NOT NULL,
    role character varying(20) DEFAULT 'user'::character varying NOT NULL,
    is_active boolean DEFAULT true NOT NULL,
    created_at timestamp without time zone DEFAULT CURRENT_TIMESTAMP,
    updated_at timestamp without time zone DEFAULT CURRENT_TIMESTAMP
);
CREATE SEQUENCE public.users_id_seq
    AS integer
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;
ALTER SEQUENCE public.users_id_seq OWNED BY public.users.id;
ALTER TABLE ONLY public.activity_logs ALTER COLUMN id SET DEFAULT nextval('public.activity_logs_id_seq'::regclass);
ALTER TABLE ONLY public.files ALTER COLUMN id SET DEFAULT nextval('public.files_id_seq'::regclass);
ALTER TABLE ONLY public.sessions ALTER COLUMN id SET DEFAULT nextval('public.sessions_id_seq'::regclass);
ALTER TABLE ONLY public.shares ALTER COLUMN id SET DEFAULT nextval('public.shares_id_seq'::regclass);
ALTER TABLE ONLY public.user_storage ALTER COLUMN id SET DEFAULT nextval('public.user_storage_id_seq'::regclass);
ALTER TABLE ONLY public.users ALTER COLUMN id SET DEFAULT nextval('public.users_id_seq'::regclass);
INSERT INTO public.alembic_version VALUES
	('0001_initial');
INSERT INTO public.files VALUES
	(1, 1, NULL, 'Reports', 'folder', 'application/vnd.ar3mis.folder', 0, 'none', 1, '2026-12-27 18:11:18.982386', '2026-12-27 18:11:18.982386', NULL),
	(3, 1, 1, 'known.bin', '590f7f14-a138-492a-a196-4c2561799a1f', 'application/octet-stream', 2097289, '7037a47034b9802bd40eb4dd014a42e95a0a4532b8e90942a6e7086764238dbb', 1, '2026-12-27 18:11:19.144877', '2026-12-27 18:11:19.144877', NULL),
	(4, 1, NULL, 'notes.txt', '0d9d3b6b-8dc3-400c-99e1-412835ebdd33', 'text/plain', 14, '0533c80dc85756cf8cd5181e68d6520f5ffc4585def452d26f59756a5c2548b1', 1, '2026-12-27 18:11:19.165425', '2026-12-27 18:11:19.165425', NULL),
	(5, 1, NULL, 'notes.txt', '96a7f5ed-4d2a-4ae1-82c0-5ff08c7ffd52', 'text/plain', 15, '66ed1142ab3b2f1cdb29e8b81c9471444a5d9e6fb657a54d089073ab8bd34e27', 1, '2026-12-27 18:11:19.179251', '2026-12-27 18:11:19.179251', NULL),
	(6, 2, 1, 'in ada''s folder.txt', '2d250d86-4597-42a3-a79d-7bb21bf654a3', 'text/plain', 40, 'bdbf250d81e9371e78ba12277cb61c22552f9f7a1e8da5972d9d512f08ad662f', 1, '2026-12-27 18:11:19.192446', '2026-12-27 18:11:19.192446', NULL);
INSERT INTO public.sessions VALUES
	(1, 1, '$argon2id$v=19$m=65536,t=3,p=4$n9M6pxTC+F/rnXPufU+pVQ$jk3/Ga8LNmYZ0QHtGHxG6lk7bOThDHEpOkkFjxxLRbs', 'python-httpx/0.29.0', '2026-12-27 18:11:18.571347', '2027-01-26 18:11:18.729453', NULL),
	(2, 2, '$argon2id$v=19$m=65536,t=3,p=4$XKvV2ru3NuZcy/k/55wTIg$WRec53x+avFSdv3vXiBVoeXRraRxRkcTb6nWiLApdps', 'python-httpx/0.29.0', '2026-12-27 18:11:18.828022', '2027-01-26 18:11:18.973343', NULL);
INSERT INTO public.shares VALUES
	(1, 3, 1, 2, '2897de1be8676b507155f7091a68174082cf84c4eadaaf3cf1eed450cb89e6f1', 'read', NULL, '2026-12-27 18:11:19.200619'),
	(2, 4, 1, NULL, '5eb6f24362565b76dccf957d4d4c6e364fc8435f15b123240d4e7d476a38bf5b', 'read', NULL, '2026-12-27 18:11:19.209232'),
	(3, 4, 1, 2, '5582c1d72d36c163f406063ad46dcc6ad2f50c45af96651280d8db22a355bed4', 'write', NULL, '2026-12-27 18:11:19.2143'),
	(4, 5, 1, 2, '7699e6f85ec654f0d9e6d24ea34b48515feb8054015cd60d51b0126a67f5ef6a', 'read', '2026-01-01 00:00:00', '2026-12-27 18:11:19.220311');
INSERT INTO public.user_storage VALUES
	(1, 1, 107374182400, 2097318, '2026-12-27 18:11:18.559895', '2026-12-27 18:11:19.179251'),
	(2, 2, 107374182400, 40, '2026-12-27 18:11:18.823231', '2026-12-27 18:11:19.192446');
INSERT INTO public.users VALUES
	(1, 'ada', 'Ada@example.com', '$argon2id$v=19$m=65536,t=3,p=4$tDYmxJiz1pozJkQIYexdqw$YbyKo03/UWgJol8Ekd+Z8H4HhkKR0oUIs+9g8Dh2qq0', 'user', true, '2026-12-27 18:11:18.47122', '2026-12-27 18:11:18.47122'),
	(2, 'grace', 'Grace@example.com', '$argon2id$v=19$m=65536,t=3,p=4$2zsn5Py/F4KQ0vpf652TUg$/UNVXoqkQpEE5OwNTen6SqtkpeYxJI1/u9zNl1W1kNU', 'user', true, '2026-12-27 18:11:18.73981', '2026-12-27 18:11:18.73981');
SELECT pg_catalog.setval('public.activity_logs_id_seq', 1, false);
SELECT pg_catalog.setval('public.files_id_seq', 6, true);
SELECT pg_catalog.setval('public.sessions_id_seq', 2, true);
SELECT pg_catalog.setval('public.shares_id_seq', 4, true);
SELECT pg_catalog.setval('public.user_storage_id_seq', 2, true);
SELECT pg_catalog.setval('public.users_id_seq', 2, true);
ALTER TABLE ONLY public.activity_logs
    ADD CONSTRAINT activity_logs_pkey PRIMARY KEY (id);
ALTER TABLE ONLY public.alembic_version
    ADD CONSTRAINT alembic_version_pkc PRIMARY KEY (version_num);
ALTER TABLE ONLY public.files
    ADD CONSTRAINT files_pkey PRIMARY KEY (id);
ALTER TABLE ONLY public.sessions
    ADD CONSTRAINT sessions_pkey PRIMARY KEY (id);
ALTER TABLE ONLY public.shares
    ADD CONSTRAINT shares_pkey PRIMARY KEY (id);
ALTER TABLE ONLY public.user_storage
    ADD CONSTRAINT user_storage_pkey PRIMARY KEY (id);
ALTER TABLE ONLY public.users
    ADD CONSTRAINT users_pkey PRIMARY KEY (id);
CREATE INDEX ix_activity_logs_created_at ON public.activity_logs USING btree (created_at);
CREATE INDEX ix_activity_logs_user_id ON public.activity_logs USING btree (user_id);
CREATE INDEX ix_files_owner_id ON public.files USING btree (owner_id);
CREATE INDEX ix_files_parent_id ON public.files USING btree (parent_id);
CREATE UNIQUE INDEX ix_files_storage_key ON public.files USING btree (storage_key);
CREATE INDEX ix_sessions_token_hash ON public.sessions USING btree (token_hash);
CREATE INDEX ix_sessions_user_id ON public.sessions USING btree (user_id);
CREATE INDEX ix_shares_file_id ON public.shares USING btree (file_id);
CREATE INDEX ix_shares_owner_id ON public.shares USING btree (owner_id);
CREATE INDEX ix_shares_recipient_user_id ON public.shares USING btree (recipient_user_id);
CREATE UNIQUE INDEX ix_user_storage_user_id ON public.user_storage USING btree (user_id);
CREATE UNIQUE INDEX ix_users_email ON public.users USING btree (email);
CREATE UNIQUE INDEX ix_users_username ON public.users USING btree (username);
ALTER TABLE ONLY public.activity_logs
    ADD CONSTRAINT activity_logs_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id);
ALTER TABLE ONLY public.files
    ADD CONSTRAINT files_owner_id_fkey FOREIGN KEY (owner_id) REFERENCES public.users(id);
ALTER TABLE ONLY public.files
    ADD CONSTRAINT files_parent_id_fkey FOREIGN KEY (parent_id) REFERENCES public.files(id);
ALTER TABLE ONLY public.sessions
    ADD CONSTRAINT sessions_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id);
ALTER TABLE ONLY public.shares
    ADD CONSTRAINT shares_file_id_fkey FOREIGN KEY (file_id) REFERENCES public.files(id);
ALTER TABLE ONLY public.shares
    ADD CONSTRAINT shares_owner_id_fkey FOREIGN KEY (owner_id) REFERENCES public.users(id);
ALTER TABLE ONLY public.shares
    ADD CONSTRAINT shares_recipient_user_id_fkey FOREIGN KEY (recipient_user_id) REFERENCES public.users(id);
ALTER TABLE ONLY public.user_storage
    ADD CONSTRAINT user_storage_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id);
