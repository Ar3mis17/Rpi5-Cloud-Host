//! Starting and stopping the server.

use std::{future::Future, net::SocketAddr, time::Duration};

use anyhow::{bail, Context};
use axum::{extract::Request, ServiceExt};
use sqlx::PgPool;
use tokio::{net::TcpListener, sync::oneshot};
use tower::Layer;
use tower_http::normalize_path::NormalizePathLayer;

use crate::{
    api,
    config::Config,
    db,
    services::{
        janitor,
        storage::{sudo_chown, Storage},
    },
    state::AppState,
};

/// How long requests may still run after the server was asked to stop. Docker waits ten
/// seconds before it kills the process. Interrupted uploads can be continued.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(8);

pub async fn serve(config: Config) -> anyhow::Result<()> {
    let pool = db::pool(&config);
    db::wait_until_ready(&pool, Duration::from_secs(60)).await?;
    db::migrate(&pool).await?;
    let storage = open_storage(&config, &pool).await?;
    let state = AppState::new(config, pool, storage)?;

    let address = state.config.listen;
    let listener = TcpListener::bind(address)
        .await
        .with_context(|| format!("cannot listen on {address}"))?;
    let shutdown = shutdown_signal().context("cannot wait for signals")?;
    tracing::info!(
        address = %listener.local_addr()?,
        storage = %state.storage.root().display(),
        registration = state.config.registration_enabled,
        password_recovery = state.mailer.is_some(),
        "Ar3mis Cloud API is running"
    );
    let housekeeping = tokio::spawn(janitor::run_forever(state.clone()));
    let result = run(listener, state, shutdown).await;
    housekeeping.abort();
    result
}

/// Answers requests until `shutdown` completes.
pub async fn run(
    listener: TcpListener,
    state: AppState,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> anyhow::Result<()> {
    // Has to wrap the router: inside of it, the route has already been chosen.
    let app = NormalizePathLayer::trim_trailing_slash().layer(api::router(state));
    let app = ServiceExt::<Request>::into_make_service_with_connect_info::<SocketAddr>(app);

    let (stopping, stopped) = oneshot::channel();
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        shutdown.await;
        tracing::info!("stopping");
        let _ = stopping.send(());
    });
    let out_of_patience = async {
        if stopped.await.is_err() {
            std::future::pending::<()>().await;
        }
        tokio::time::sleep(SHUTDOWN_GRACE).await;
    };
    tokio::select! {
        result = server => result.context("the server failed")?,
        () = out_of_patience => tracing::warn!("closing connections that are still in use"),
    }
    Ok(())
}

/// Completes when the process is asked to stop. Until this is called, that ends the process
/// immediately, which does no harm while it is still starting.
fn shutdown_signal() -> std::io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{signal, SignalKind};
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    })
}

/// Opens the storage directory after making sure that it is the one that belongs to this
/// database. A new installation gets connected here.
pub async fn open_storage(config: &Config, pool: &PgPool) -> anyhow::Result<Storage> {
    let storage = Storage::open(
        &config.storage_root,
        config.storage_min_free_bytes,
        config.max_concurrent_uploads,
    )
    .context("cannot open the storage directory")?;
    let root = config.storage_root.display();
    let storage_id = storage_id(pool).await?;
    match storage.read_marker().context("cannot read the storage directory")? {
        Some(id) if id == storage_id => {}
        Some(_) => bail!(
            "the storage directory {root} belongs to a different database. Nothing was changed.\n\
             Check AR3MIS_STORAGE_ROOT and the database settings. After restoring only one of the two\n\
             from a backup, confirm that they belong together with: ar3mis-cloud adopt-storage"
        ),
        None => {
            let has_files = sqlx::query_scalar!(
                r#"SELECT EXISTS (SELECT FROM files WHERE storage_key IS NOT NULL) AS "exists!""#
            )
            .fetch_one(pool)
            .await?;
            if has_files {
                bail!(
                    "the database lists files, but {root} is not marked as their storage directory.\n\
                     Nothing was changed. Most likely the disk is not mounted. If it is the right directory,\n\
                     for example restored from a backup, confirm that with: ar3mis-cloud adopt-storage"
                );
            }
            storage.prepare().context("cannot write to the storage directory")?;
            storage.write_marker(&storage_id).context("cannot write to the storage directory")?;
            tracing::info!(%root, "set up a new storage directory");
        }
    }
    storage
        .prepare()
        .context("cannot write to the storage directory")?;
    let unusable = storage.unusable_dirs().await?;
    if !unusable.is_empty() {
        bail!(
            "files could not be stored, because this program may not write to:\n  {}\n\
             Correct that with: {}",
            unusable.join("\n  "),
            sudo_chown(root)
        );
    }
    Ok(storage)
}

pub async fn storage_id(pool: &PgPool) -> anyhow::Result<String> {
    sqlx::query_scalar!("SELECT value FROM app_meta WHERE key = 'storage_id'")
        .fetch_one(pool)
        .await
        .context("the database does not say which storage belongs to it")
}
