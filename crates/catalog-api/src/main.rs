use std::env;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let app = game_translation_catalog_api::app_from_env().await?;
    let host = env::var("HOST").unwrap_or_else(|_| "127.0.0.1".into());
    let port = env::var("PORT").unwrap_or_else(|_| "3000".into());
    let listener = tokio::net::TcpListener::bind(format!("{host}:{port}")).await?;
    println!("catalog is listening on http://{}", listener.local_addr()?);
    axum::serve(listener, app).await?;
    Ok(())
}
