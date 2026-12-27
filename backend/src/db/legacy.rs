//! Converts a database of the former FastAPI version.
//!
//! Everything happens in one transaction: the old tables move to a schema of their own,
//! the regular migrations create the new ones, and the rows are copied over with their
//! IDs, so the files stay where they are on the disk. A dry run does exactly the same
//! and then takes it back, so its report is not a guess.

use std::{borrow::Cow, path::Path, process::ExitCode};

use anyhow::{bail, Context};
use sqlx::{migrate::Migrator, PgConnection, PgPool};

use super::{SchemaState, MIGRATOR};
use crate::{
    auth_utils::random_token,
    commands::audit,
    config::Config,
    server,
    services::storage::{sudo_chown, Storage},
};

pub async fn upgrade(
    config: &Config,
    pool: &PgPool,
    apply: bool,
    verify_checksums: bool,
) -> anyhow::Result<ExitCode> {
    let mut transaction = pool.begin().await?;
    match super::inspect(&mut transaction).await? {
        SchemaState::LegacyFastApi => {}
        SchemaState::Managed => {
            println!("This database already has the current format. There is nothing to convert.");
            return Ok(ExitCode::SUCCESS);
        }
        SchemaState::Empty => bail!(
            "this database is empty, so there is nothing to convert. \
             Check that the database settings point to the old database."
        ),
        SchemaState::UntrackedInitial | SchemaState::Unknown(_) => bail!(
            "this database was not created by the FastAPI version. Nothing was changed. \
             If it belongs to Ar3mis Cloud, `ar3mis-cloud migrate` upgrades it or explains why not."
        ),
    }
    let storage = Storage::open(&config.storage_root, 0, 1)
        .context("cannot open the storage directory. Nothing was changed")?;

    let report = convert(&mut transaction, config.default_quota_bytes)
        .await
        .context("the database was not converted and is exactly as it was")?;
    let audit = audit(&storage, &mut transaction, verify_checksums).await?;
    let root = storage.root().display();
    if audit.checked > 0 && audit.missing.len() == audit.checked {
        bail!(
            "none of the {} files in the database is in {root}. Nothing was changed.\n\
             Check AR3MIS_STORAGE_ROOT and that the disk is mounted.",
            audit.checked
        );
    }
    if audit.checked == 0 && storage.read_marker()?.is_some() {
        bail!(
            "the storage directory {root} already belongs to another database. Nothing was changed.\n\
             Check AR3MIS_STORAGE_ROOT."
        );
    }
    let unusable = storage.unusable_dirs().await?;

    print!("{report}\nThe files stay where they are, in {root}.\n{audit}");
    let leftovers = unfinished_uploads(storage.root());
    if !leftovers.is_empty() {
        print_section(
            "Unfinished uploads of the old version, which can be deleted by hand",
            &leftovers,
        );
    }
    if !unusable.is_empty() {
        print_section("This program may not write to", &unusable);
        println!(
            "Correct that with: {}",
            sudo_chown(storage.root().display())
        );
    }

    if !apply {
        transaction.rollback().await?;
        println!(
            "\nThis was a trial run. Nothing was changed.\n\
             To convert the database, make a backup and run this again with --apply."
        );
        return Ok(ExitCode::SUCCESS);
    }
    if !unusable.is_empty() {
        bail!("nothing was changed, because new files could not be stored afterwards");
    }
    storage
        .prepare()
        .context("cannot write to the storage directory. Nothing was changed")?;
    transaction.commit().await?;
    storage
        .write_marker(&server::storage_id(pool).await?)
        .context(
            "the database was converted, but the storage directory cannot be written to. \
             Correct that and run: ar3mis-cloud adopt-storage",
        )?;
    println!(
        "\nThe database was converted. The old tables are still there, in the schema {OLD_SCHEMA}.\n\
         Everyone has to sign in again, with the same password as before."
    );
    Ok(ExitCode::SUCCESS)
}

/// Where the old tables are kept. Nothing reads them after the conversion.
const OLD_SCHEMA: &str = "legacy_fastapi";
const OLD_TABLES: [&str; 6] = [
    "users",
    "user_storage",
    "files",
    "shares",
    "sessions",
    "activity_logs",
];

struct Report {
    summary: String,
    sections: Vec<(&'static str, Vec<String>)>,
}

impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "{}", self.summary)?;
        for (title, entries) in &self.sections {
            if !entries.is_empty() {
                writeln!(f, "{title}: {}", entries.len())?;
                for entry in entries {
                    writeln!(f, "  {entry}")?;
                }
            }
        }
        Ok(())
    }
}

fn print_section(title: &str, entries: &[String]) {
    println!("{title}: {}", entries.len());
    for entry in entries {
        println!("  {entry}");
    }
}

async fn convert(connection: &mut PgConnection, default_quota: i64) -> anyhow::Result<Report> {
    // Both accounts would be signed in to with the same address from now on.
    let ambiguous = texts(
        connection,
        "SELECT format('%s: %s', lower(email), string_agg(username, ', ' ORDER BY id))
         FROM users GROUP BY lower(email) HAVING COUNT(*) > 1 ORDER BY 1",
    )
    .await?;
    if !ambiguous.is_empty() {
        bail!(
            "several accounts have the same email address, only in different letter case:\n  {}\n\
             Give all but one of each another address in the old database, then try again.",
            ambiguous.join("\n  ")
        );
    }

    sqlx::query(&format!("CREATE SCHEMA {OLD_SCHEMA}"))
        .execute(&mut *connection)
        .await
        .with_context(|| {
            format!("cannot create the schema {OLD_SCHEMA}, in which the old tables are kept")
        })?;
    // Running the first migration by hand on such a database skips the tables that exist
    // and only adds `activity_log`, which then belongs to the old accounts.
    let optional = texts(
        connection,
        "SELECT tablename::text FROM pg_tables
         WHERE schemaname = 'public' AND tablename IN ('alembic_version', 'activity_log')",
    )
    .await?;
    for table in OLD_TABLES
        .into_iter()
        .chain(optional.iter().map(String::as_str))
    {
        sqlx::query(&format!(
            "ALTER TABLE public.{table} SET SCHEMA {OLD_SCHEMA}"
        ))
        .execute(&mut *connection)
        .await
        .context("the old tables are in use. Stop the old API first")?;
    }

    // The later migrations convert rows of the first one: they put the content of deleted
    // folders into the trash, make names unique and count the used space.
    let first = MIGRATOR.iter().take(1).cloned().collect::<Vec<_>>();
    Migrator {
        migrations: Cow::Owned(first),
        ..Migrator::DEFAULT
    }
    .run(&mut *connection)
    .await?;
    sqlx::raw_sql(COPY_ACCOUNTS_AND_FILES)
        .execute(&mut *connection)
        .await?;
    sqlx::query(
        "INSERT INTO user_storage (user_id, quota_bytes) SELECT id, $1 FROM users
         ON CONFLICT (user_id) DO NOTHING",
    )
    .bind(default_quota)
    .execute(&mut *connection)
    .await?;
    MIGRATOR.run(&mut *connection).await?;

    copy_shares(connection).await?;
    sqlx::raw_sql(COPY_ACTIVITY_AND_FIX_SEQUENCES)
        .execute(&mut *connection)
        .await?;
    report(connection).await
}

/// The old version stored times in UTC without saying so. It could not move anything, so
/// a folder is always older than its content. Uploads did not check the folder they were
/// given, which is why some of them may be in a file or in a folder of somebody else.
const COPY_ACCOUNTS_AND_FILES: &str = "
INSERT INTO public.users (id, username, email, password_hash, role, is_active, created_at, updated_at)
SELECT id, username, email, password_hash,
       CASE WHEN role = 'admin' THEN 'admin' ELSE 'user' END, is_active,
       COALESCE(created_at AT TIME ZONE 'UTC', NOW()), COALESCE(updated_at AT TIME ZONE 'UTC', NOW())
FROM legacy_fastapi.users;

INSERT INTO public.user_storage (user_id, quota_bytes)
SELECT DISTINCT ON (user_id) user_id, quota_bytes FROM legacy_fastapi.user_storage ORDER BY user_id, id;

WITH old AS (
    SELECT *, storage_key = 'folder'
              OR (mime_type = 'application/vnd.ar3mis.folder' AND checksum = 'none') AS is_folder
    FROM legacy_fastapi.files
)
INSERT INTO public.files (id, owner_id, parent_id, name, storage_key, mime_type, size_bytes, checksum,
                          version, is_folder, deleted_at, created_at, updated_at)
SELECT old.id, old.owner_id, parent.id, old.name, old.storage_key,
       COALESCE(NULLIF(old.mime_type, ''), 'application/octet-stream'), old.size_bytes, old.checksum,
       old.version, old.is_folder, old.deleted_at AT TIME ZONE 'UTC',
       COALESCE(old.created_at AT TIME ZONE 'UTC', NOW()), COALESCE(old.updated_at AT TIME ZONE 'UTC', NOW())
FROM old
LEFT JOIN old parent ON parent.id = old.parent_id AND parent.id < old.id
                    AND parent.owner_id = old.owner_id AND parent.is_folder;
";

const COPY_ACTIVITY_AND_FIX_SEQUENCES: &str = "
INSERT INTO public.activity_log (id, user_id, action, resource_type, resource_id, created_at)
SELECT id, user_id, action, resource_type, resource_id, COALESCE(created_at AT TIME ZONE 'UTC', NOW())
FROM legacy_fastapi.activity_logs;

SELECT setval(pg_get_serial_sequence('public.users', 'id'), COALESCE(MAX(id), 0) + 1, false) FROM public.users;
SELECT setval(pg_get_serial_sequence('public.files', 'id'), COALESCE(MAX(id), 0) + 1, false) FROM public.files;
SELECT setval(pg_get_serial_sequence('public.shares', 'id'), COALESCE(MAX(id), 0) + 1, false)
FROM legacy_fastapi.shares;
SELECT setval(pg_get_serial_sequence('public.activity_log', 'id'), COALESCE(MAX(id), 0) + 1, false)
FROM public.activity_log;
";

/// Carries over what the owner decided: this person may read this file. The old version
/// stored an unrelated random value instead of a hash of the link, so there are new links,
/// which only the recipient can open. Everything else is left out rather than guessed.
async fn copy_shares(connection: &mut PgConnection) -> anyhow::Result<()> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT share.id::bigint FROM legacy_fastapi.shares share
         JOIN public.files file ON file.id = share.file_id AND file.owner_id = share.owner_id
         WHERE share.recipient_user_id <> share.owner_id AND share.permissions = 'read'
           AND (share.expires_at IS NULL OR share.expires_at AT TIME ZONE 'UTC' > NOW())
           AND NOT file.is_folder AND file.deleted_at IS NULL",
    )
    .fetch_all(&mut *connection)
    .await?;
    for id in ids {
        sqlx::query(
            "INSERT INTO public.shares (id, file_id, owner_id, access, recipient_user_id, recipient_email,
                                        permissions, share_token, expires_at, created_at)
             SELECT share.id, share.file_id, share.owner_id, 'recipient', recipient.id, recipient.email,
                    'read', $2, share.expires_at AT TIME ZONE 'UTC',
                    COALESCE(share.created_at AT TIME ZONE 'UTC', NOW())
             FROM legacy_fastapi.shares share
             JOIN public.users recipient ON recipient.id = share.recipient_user_id
             WHERE share.id = $1",
        )
        .bind(id)
        .bind(random_token()?)
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}

async fn report(connection: &mut PgConnection) -> anyhow::Result<Report> {
    let summary = texts(
        connection,
        "SELECT format('Accounts: %s. Folders: %s. Files: %s, together %s. Shares: %s.',
                       (SELECT COUNT(*) FROM public.users),
                       (SELECT COUNT(*) FROM public.files WHERE is_folder),
                       (SELECT COUNT(*) FROM public.files WHERE NOT is_folder),
                       (SELECT pg_size_pretty(COALESCE(SUM(size_bytes), 0)) FROM public.files),
                       (SELECT COUNT(*) FROM public.shares))",
    )
    .await?
    .concat();

    let queries = [
        (
            "Renamed, because a folder cannot hold two items with the same name anymore",
            "SELECT format('item %s: \"%s\" is now \"%s\"', new.id, old.name, new.name)
             FROM public.files new JOIN legacy_fastapi.files old USING (id)
             WHERE new.name <> old.name ORDER BY id",
        ),
        (
            "Moved to the top level, because they were not in a folder of their owner",
            "SELECT format('item %s: \"%s\"', new.id, new.name)
             FROM public.files new JOIN legacy_fastapi.files old USING (id)
             WHERE new.parent_id IS NULL AND old.parent_id IS NOT NULL ORDER BY id",
        ),
        (
            "In the trash",
            "SELECT format('item %s: \"%s\"', id, name) FROM public.files
             WHERE deleted_at IS NOT NULL ORDER BY id",
        ),
        (
            "Shares that are not carried over",
            "SELECT format('share %s of item %s: %s', share.id, share.file_id, CASE
                 WHEN share.recipient_user_id IS NULL THEN 'a public link, which never worked'
                 WHEN share.expires_at AT TIME ZONE 'UTC' <= NOW() THEN 'expired'
                 WHEN share.permissions <> 'read'
                     THEN format('there is no permission \"%s\" anymore', share.permissions)
                 ELSE 'the item cannot be shared' END)
             FROM legacy_fastapi.shares share
             WHERE NOT EXISTS (SELECT FROM public.shares new WHERE new.id = share.id) ORDER BY share.id",
        ),
        (
            "Accounts that need a new password, see `ar3mis-cloud reset-link`",
            "SELECT format('%s (%s)', username, email) FROM public.users
             WHERE password_hash NOT LIKE '$argon2%' ORDER BY id",
        ),
        (
            "Accounts with an unknown role, now ordinary users",
            "SELECT format('%s: %s', old.username, old.role) FROM legacy_fastapi.users old
             WHERE old.role NOT IN ('user', 'admin') ORDER BY id",
        ),
    ];
    let mut sections = Vec::new();
    for (title, query) in queries {
        sections.push((title, texts(connection, query).await?));
    }
    Ok(Report { summary, sections })
}

async fn texts(connection: &mut PgConnection, query: &str) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(query).fetch_all(connection).await
}

/// The old version forgot unfinished uploads when it was restarted, but not their chunks.
fn unfinished_uploads(root: &Path) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(root.join("users"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|user| {
            let temp = user.path().join("temp");
            let uploads = std::fs::read_dir(&temp).ok()?.count();
            (uploads > 0).then(|| format!("{}: {uploads}", temp.display()))
        })
        .collect();
    found.sort();
    found
}
