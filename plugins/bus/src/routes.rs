//! Bus service routes for a plugin that offers them: the plugin implements a trait and attaches the
//! router to its own local API ([`crate::local_api::serve`]).

use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query as UrlQuery, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use kinovna_plugin_sdk::{ExtResult, async_trait};
use serde::Deserialize;

use crate::download::{AddRequest, BackendInfo, Item};
use crate::local_api::ApiResult;
use crate::search::{ProviderInfo, Query, Results};
use crate::tracks::{StripOutcome, StripRequest};

/// Backend of the [`crate::download`] service.
#[async_trait]
pub trait DownloadBackend: Send + Sync + 'static {
    fn info(&self) -> BackendInfo;
    async fn list(&self) -> ExtResult<Vec<Item>>;
    async fn get(&self, id: &str) -> ExtResult<Item>;
    async fn add(&self, add: AddRequest) -> ExtResult<Item>;
    async fn pause(&self, id: &str) -> ExtResult<()>;
    async fn resume(&self, id: &str) -> ExtResult<()>;
    async fn remove(&self, id: &str, delete_files: bool) -> ExtResult<()>;
}

/// Provider of the [`crate::search`] service.
#[async_trait]
pub trait SearchProvider: Send + Sync + 'static {
    fn info(&self) -> ProviderInfo;
    async fn search(&self, query: Query) -> ExtResult<Results>;
}

type Backend = Arc<dyn DownloadBackend>;
type Provider = Arc<dyn SearchProvider>;

#[derive(Deserialize)]
struct RemoveQuery {
    #[serde(default)]
    delete_files: bool,
}

async fn backend_info(State(b): State<Backend>) -> Json<BackendInfo> {
    Json(b.info())
}

async fn list(State(b): State<Backend>) -> ApiResult<Vec<Item>> {
    Ok(Json(b.list().await?))
}

async fn item(State(b): State<Backend>, UrlPath(id): UrlPath<String>) -> ApiResult<Item> {
    Ok(Json(b.get(&id).await?))
}

async fn add(State(b): State<Backend>, Json(add): Json<AddRequest>) -> ApiResult<Item> {
    Ok(Json(b.add(add).await?))
}

async fn pause(State(b): State<Backend>, UrlPath(id): UrlPath<String>) -> ApiResult<()> {
    b.pause(&id).await?;
    Ok(Json(()))
}

async fn resume(State(b): State<Backend>, UrlPath(id): UrlPath<String>) -> ApiResult<()> {
    b.resume(&id).await?;
    Ok(Json(()))
}

async fn remove(
    State(b): State<Backend>,
    UrlPath(id): UrlPath<String>,
    UrlQuery(q): UrlQuery<RemoveQuery>,
) -> ApiResult<()> {
    b.remove(&id, q.delete_files).await?;
    Ok(Json(()))
}

/// Routes of the `download` service (`/bus/v1/download...`).
pub fn download_routes(backend: Arc<dyn DownloadBackend>) -> Router {
    Router::new()
        .route("/bus/v1/download", get(backend_info))
        .route("/bus/v1/download/items", get(list).post(add))
        .route("/bus/v1/download/items/{id}", get(item).delete(remove))
        .route("/bus/v1/download/items/{id}/pause", post(pause))
        .route("/bus/v1/download/items/{id}/resume", post(resume))
        .with_state(backend)
}

async fn provider_info(State(p): State<Provider>) -> Json<ProviderInfo> {
    Json(p.info())
}

async fn search(State(p): State<Provider>, Json(query): Json<Query>) -> ApiResult<Results> {
    Ok(Json(p.search(query).await?))
}

/// Routes of the `search` service (`/bus/v1/search`).
pub fn search_routes(provider: Arc<dyn SearchProvider>) -> Router {
    Router::new()
        .route("/bus/v1/search", get(provider_info).post(search))
        .with_state(provider)
}

/// Provider of the [`crate::tracks`] service.
#[async_trait]
pub trait TrackEditor: Send + Sync + 'static {
    async fn strip(&self, request: StripRequest) -> ExtResult<StripOutcome>;
}

type Editor = Arc<dyn TrackEditor>;

async fn strip(
    State(e): State<Editor>,
    Json(request): Json<StripRequest>,
) -> ApiResult<StripOutcome> {
    Ok(Json(e.strip(request).await?))
}

/// Routes of the `tracks` service (`/bus/v1/tracks...`).
pub fn tracks_routes(editor: Arc<dyn TrackEditor>) -> Router {
    Router::new()
        .route("/bus/v1/tracks/strip", post(strip))
        .with_state(editor)
}
