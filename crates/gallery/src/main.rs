use std::{net::SocketAddr, path::PathBuf};

use anyhow::{Context, Result};

#[tokio::main]
async fn main() -> Result<()> {
    let root = PathBuf::from(std::env::var_os("WISP_PUBLISHED_DIR").context("Set WISP_PUBLISHED_DIR")?);
    let origin = std::env::var("WISP_PUBLIC_URL").context("Set WISP_PUBLIC_URL to the gallery origin")?;
    let app = wisp_gallery::router(&root, &origin)?;

    #[cfg(unix)]
    if let Some(path) = std::env::var_os("WISP_UNIX_SOCKET") {
        let listener = tokio::net::UnixListener::bind(path).context("Bind the gallery test socket")?;
        axum::serve(listener, app).with_graceful_shutdown(shutdown()).await?;
        return Ok(());
    }

    #[cfg(windows)]
    anyhow::ensure!(std::env::var_os("WISP_UNIX_SOCKET").is_none(), "Use WISP_BIND on Windows");

    let addr: SocketAddr = std::env::var("WISP_BIND").unwrap_or_else(|_| "127.0.0.1:8080".into()).parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await.context("Bind the gallery HTTP port")?;
    eprintln!("Wisp gallery listening on {}", listener.local_addr()?);
    axum::serve(listener, app).with_graceful_shutdown(shutdown()).await?;
    Ok(())
}

#[cfg(unix)]
async fn shutdown() {
    use tokio::signal::unix::{signal, SignalKind};

    let mut terminate = signal(SignalKind::terminate()).expect("install SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {},
        _ = terminate.recv() => {},
    }
}

#[cfg(windows)]
async fn shutdown() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        eprintln!("Gallery shutdown signal: {error}");
    }
}
