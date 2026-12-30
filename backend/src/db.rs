use std::sync::Arc;
use tokio::sync::Mutex;
use tokio_postgres::{Client, NoTls};

/// Simple auto-reconnecting PostgreSQL client wrapper matching Passi microservices.
#[derive(Clone)]
pub struct PgPool {
    url: String,
    client: Arc<Mutex<Option<Arc<Client>>>>,
}

impl PgPool {
    pub async fn connect(url: String) -> Result<Self, tokio_postgres::Error> {
        let client = connect_once(&url).await?;
        Ok(Self {
            url,
            client: Arc::new(Mutex::new(Some(client))),
        })
    }

    pub async fn get(&self) -> Result<Arc<Client>, tokio_postgres::Error> {
        let mut guard = self.client.lock().await;
        if let Some(existing) = guard.as_ref()
            && !existing.is_closed()
        {
            return Ok(Arc::clone(existing));
        }
        let fresh = connect_once(&self.url).await?;
        *guard = Some(Arc::clone(&fresh));
        Ok(fresh)
    }

    pub async fn health_check(&self) -> Result<(), tokio_postgres::Error> {
        let client = self.get().await?;
        client.simple_query("SELECT 1").await?;
        Ok(())
    }
}

async fn connect_once(url: &str) -> Result<Arc<Client>, tokio_postgres::Error> {
    let (client, connection) = tokio_postgres::connect(url, NoTls).await?;
    tokio::spawn(async move {
        if let Err(err) = connection.await {
            eprintln!("[passi-git] postgres connection closed: {err}");
        }
    });
    Ok(Arc::new(client))
}
