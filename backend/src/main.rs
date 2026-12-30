use passi_git::{AppState, build_router, config::Config, mirror_worker, store::Store};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("[passi-git] fatal: {err}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let config = Config::from_env()?;

    // Ensure data/repos and data/tmp directories exist
    tokio::fs::create_dir_all(config.data_dir.join("repos"))
        .await
        .map_err(|e| format!("Failed to create repos directory: {e}"))?;
    let _ = tokio::fs::create_dir_all(config.data_dir.join("tmp")).await;

    let store = if config.memory_store {
        eprintln!("[passi-git] running with in-memory store (development/test mode)");
        Store::memory()
    } else {
        let url = config
            .postgres_url
            .clone()
            .ok_or_else(|| "PASSI_GIT_POSTGRES_URL is required".to_owned())?;
        Store::connect_postgres(url)
            .await
            .map_err(|e| format!("Failed to connect to PostgreSQL: {e:?}"))?
    };

    let state = AppState::new(config.clone(), store)?;
    mirror_worker::spawn_background_worker(state.clone());

    let app = build_router(state);
    let listener = TcpListener::bind(&config.listen)
        .await
        .map_err(|e| format!("Failed to bind {}: {e}", config.listen))?;
    eprintln!(
        "[passi-git] listening on {} (public_url={}, auth_enabled={})",
        config.listen, config.public_url, config.auth_enabled
    );

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|e| format!("Server error: {e}"))?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}
