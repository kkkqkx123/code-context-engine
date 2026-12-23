//! JSON-returning request extractors.
//!
//! Axum's built-in `Json`, `Query` and `Path` rejections return plain text, which
//! breaks callers expecting every failure in the shared `ErrorResponse` envelope.
//! These wrappers delegate to Axum's extractors and render rejections as JSON with
//! the shared `INVALID_REQUEST` code and HTTP 400 status. Their type names match
//! the Axum names on purpose so utoipa's axum extension still recognizes them.

use axum::{
    Json as AxumJson,
    extract::{FromRequest, FromRequestParts, Path as AxumPath, Query as AxumQuery, Request},
    http::{StatusCode, request::Parts},
    response::{IntoResponse, Response},
};
use cce_api::models::ErrorResponse;
use cce_types::error_codes;
use serde::{Serialize, de::DeserializeOwned};

/// Request body extractor that renders parse and content-type failures as `ErrorResponse`.
pub struct Json<T>(pub T);

impl<T, S> FromRequest<S> for Json<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match AxumJson::<T>::from_request(req, state).await {
            Ok(AxumJson(value)) => Ok(Self(value)),
            Err(rejection) => {
                let status = rejection.status();
                Err(json_error(
                    status,
                    rejection.body_text(),
                    "body",
                    error_codes::INVALID_REQUEST,
                ))
            }
        }
    }
}

impl<T: Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> Response {
        AxumJson(self.0).into_response()
    }
}

/// Query extractor that renders parameter decoding failures as `ErrorResponse`.
pub struct Query<T>(pub T);

impl<T, S> FromRequestParts<S> for Query<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        match AxumQuery::<T>::from_request_parts(parts, state).await {
            Ok(AxumQuery(value)) => Ok(Self(value)),
            Err(rejection) => Err(json_error(
                StatusCode::BAD_REQUEST,
                rejection.body_text(),
                "query",
                error_codes::INVALID_REQUEST,
            )),
        }
    }
}

/// Path extractor that renders parameter decoding failures as `ErrorResponse`.
pub struct Path<T>(pub T);

impl<T, S> FromRequestParts<S> for Path<T>
where
    T: DeserializeOwned + Send,
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        match AxumPath::<T>::from_request_parts(parts, state).await {
            Ok(AxumPath(value)) => Ok(Self(value)),
            Err(rejection) => Err(json_error(
                StatusCode::BAD_REQUEST,
                rejection.body_text(),
                "path",
                error_codes::INVALID_REQUEST,
            )),
        }
    }
}

impl<T> Json<T> {
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> From<T> for Json<T> {
    fn from(value: T) -> Self {
        Self(value)
    }
}

impl<T> Query<T> {
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> Path<T> {
    pub fn into_inner(self) -> T {
        self.0
    }
}

fn json_error(status: StatusCode, message: String, field: &str, code: &str) -> Response {
    let error = ErrorResponse::new(code, message).with_field(field);
    (status, AxumJson(error)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        routing::{get, post},
    };
    use serde::Deserialize;
    use tower::ServiceExt;

    #[derive(Deserialize)]
    struct Body {
        value: usize,
    }

    #[derive(Deserialize)]
    struct Params {
        limit: usize,
    }

    async fn body_handler(Json(body): Json<Body>) -> String {
        body.value.to_string()
    }

    async fn query_handler(Query(params): Query<Params>) -> String {
        params.limit.to_string()
    }

    fn app() -> Router {
        Router::new()
            .route("/body", post(body_handler))
            .route("/query", get(query_handler))
            .layer(axum::extract::DefaultBodyLimit::max(64))
    }

    #[tokio::test]
    async fn malformed_json_returns_json_error_envelope() {
        let response = app()
            .oneshot(
                axum::http::Request::post("/body")
                    .header("content-type", "application/json")
                    .body(axum::body::Body::from("{not-json"))
                    .expect("request builds"),
            )
            .await
            .expect("router responds");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        assert!(content_type.starts_with("application/json"));
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body reads");
        let value: serde_json::Value = serde_json::from_slice(&bytes).expect("json body");
        assert_eq!(value["success"], false);
        assert_eq!(value["error"]["code"], error_codes::INVALID_REQUEST);
        assert_eq!(value["error"]["field"], "body");
    }

    #[tokio::test]
    async fn body_limit_exceeded_returns_413_json() {
        let large = format!("{{\"value\":1,\"pad\":\"{}\"}}", "x".repeat(128));
        let response = app()
            .oneshot(
                axum::http::Request::post("/body")
                    .header("content-type", "application/json")
                    .body(axum::body::Body::from(large))
                    .expect("request builds"),
            )
            .await
            .expect("router responds");
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body reads");
        let value: serde_json::Value = serde_json::from_slice(&bytes).expect("json body");
        assert_eq!(value["error"]["code"], error_codes::INVALID_REQUEST);
    }

    #[tokio::test]
    async fn invalid_query_type_returns_json_error_envelope() {
        let response = app()
            .oneshot(
                axum::http::Request::get("/query?limit=abc")
                    .body(axum::body::Body::empty())
                    .expect("request builds"),
            )
            .await
            .expect("router responds");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body reads");
        let value: serde_json::Value = serde_json::from_slice(&bytes).expect("json body");
        assert_eq!(value["error"]["code"], error_codes::INVALID_REQUEST);
        assert_eq!(value["error"]["field"], "query");
    }
}
