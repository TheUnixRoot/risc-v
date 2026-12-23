//! Cliente HTTP contra el router real, sin abrir puertos.
#![allow(dead_code, clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

pub struct Client {
    app: Router,
    session: &'static str,
}

impl Client {
    pub fn new() -> Self {
        Self::with_session("sesion-de-prueba")
    }
    pub fn with_session(session: &'static str) -> Self {
        Client {
            app: rv32_server::app(),
            session,
        }
    }
    async fn send(&self, req: Request<Body>) -> (StatusCode, Value) {
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let body = res.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&body).expect("respuesta JSON"),
        )
    }
    pub async fn get(&self, path: &str) -> (StatusCode, Value) {
        let req = Request::get(path).header("x-session-id", self.session);
        self.send(req.body(Body::empty()).unwrap()).await
    }
    pub async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let req = Request::post(path)
            .header("x-session-id", self.session)
            .header("content-type", "application/json");
        self.send(req.body(Body::from(body.to_string())).unwrap())
            .await
    }
    pub async fn ok(&self, path: &str, body: Value) -> Value {
        let (s, v) = self.post(path, body).await;
        assert_eq!(s, StatusCode::OK, "{path}: {v}");
        assert_eq!(v["ok"], true);
        v
    }
    pub async fn asm(&self, src: &str) -> Value {
        self.ok("/api/load/asm", json!({ "source": src })).await
    }
}

/// Decodifica los píxeles de una respuesta con la pantalla.
pub fn pixels(fb: &Value) -> Vec<u32> {
    assert_eq!(fb["encoding"], "rgb24-base64");
    let digit = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => panic!("base64 no válido"),
    } as u32;
    let text = fb["pixels"].as_str().expect("con píxeles").as_bytes();
    text.chunks(4)
        .map(|c| c.iter().fold(0, |v, d| v << 6 | digit(*d)))
        .collect()
}
