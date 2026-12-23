//! Servidor web y CLI de rv32-studio.

pub mod api;
pub mod assets;
pub mod cli;
pub mod session;
mod soc_api;

use axum::Router;
use session::Sessions;
use std::sync::Arc;

/// Aplicación completa: API bajo `/api` e interfaz web en el resto de rutas.
pub fn app() -> Router {
    app_with(Arc::new(Sessions::default()))
}

/// Igual que [`app`], con un almacén de sesiones propio.
pub fn app_with(sessions: Arc<Sessions>) -> Router {
    Router::new()
        .nest("/api", api::router(sessions))
        .fallback(assets::serve)
        .layer(axum::middleware::map_response(assets::security_headers))
}
