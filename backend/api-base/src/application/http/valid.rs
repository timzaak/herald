//! Validating Axum extractor (`Valid<Json<T>>` and `Valid<Query<T>>`) backed by
//! `validator::Validate`. Replaces the unmaintained `axum-valid` crate so
//! `validator` can upgrade independently without a third-party coupling point.

use axum::Json;
use axum::extract::{FromRequest, FromRequestParts, Query, Request};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;
use validator::{Validate, ValidationErrors};

/// Extracts an inner payload (`Json<T>` or `Query<T>`) and validates it via
/// [`Validate::validate`]. Rejects validation failures with `400 Bad Request`
/// and passes inner extraction rejections through unchanged.
#[derive(Debug, Clone, Copy, Default)]
pub struct Valid<E>(pub E);

#[derive(Debug)]
pub enum ValidationRejection<E> {
    Valid(ValidationErrors),
    Inner(E),
}

impl<E: IntoResponse> IntoResponse for ValidationRejection<E> {
    fn into_response(self) -> Response {
        match self {
            Self::Valid(err) => (StatusCode::BAD_REQUEST, err.to_string()).into_response(),
            Self::Inner(err) => err.into_response(),
        }
    }
}

impl<S, T> FromRequest<S> for Valid<Json<T>>
where
    S: Send + Sync,
    T: DeserializeOwned + Validate,
{
    type Rejection = ValidationRejection<axum::extract::rejection::JsonRejection>;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Json(value) = Json::<T>::from_request(req, state)
            .await
            .map_err(ValidationRejection::Inner)?;
        value.validate().map_err(ValidationRejection::Valid)?;
        Ok(Self(Json(value)))
    }
}

impl<S, T> FromRequestParts<S> for Valid<Query<T>>
where
    S: Send + Sync,
    T: DeserializeOwned + Validate,
{
    type Rejection = ValidationRejection<axum::extract::rejection::QueryRejection>;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let Query(value) = Query::<T>::from_request_parts(parts, state)
            .await
            .map_err(ValidationRejection::Inner)?;
        value.validate().map_err(ValidationRejection::Valid)?;
        Ok(Self(Query(value)))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::body::Body;
    use axum::http::header::CONTENT_TYPE;
    use axum::routing::{get, post};
    use serde::Deserialize;
    use tower::ServiceExt;

    #[derive(Deserialize, Validate)]
    struct SamplePayload {
        #[validate(length(min = 3))]
        name: String,
    }

    async fn json_handler(Valid(Json(p)): Valid<Json<SamplePayload>>) -> String {
        p.name
    }

    async fn query_handler(Valid(Query(p)): Valid<Query<SamplePayload>>) -> String {
        p.name
    }

    #[tokio::test]
    async fn valid_json_passes_and_invalid_returns_400() {
        let app = Router::new().route("/", post(json_handler));

        let ok_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"name":"alice"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_res.status(), StatusCode::OK);

        let bad_res = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"name":"ab"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_res.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn valid_query_passes_and_invalid_returns_400() {
        let app = Router::new().route("/", get(query_handler));

        let ok_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/?name=alice")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_res.status(), StatusCode::OK);

        let bad_res = app
            .oneshot(
                Request::builder()
                    .uri("/?name=a")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_res.status(), StatusCode::BAD_REQUEST);
    }
}
