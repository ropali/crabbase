use axum::{
    Json, Router,
    body::Body,
    extract::{
        Multipart, Path, Query, State,
        multipart::{Field, MultipartError},
    },
    http::header,
    response::Response,
    routing::{get, post},
};
use serde_json::{Value, json};

use std::{collections::HashMap, path::PathBuf};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::{
    middleware::auth::{RequestContext, resolve_file_token},
    routes::files::{FileQuery, content_disposition, is_truthy},
    state::AppState,
};
use crabbase_core::{
    errors::APIError,
    models::{
        CreateRecordRequest, DataTypes, PaginationParams, Record, RecordListResponse,
        UpdateRecordRequest,
    },
};

pub fn get_routes(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/", get(list_records).post(create_record))
        .route("/upload", post(upload_record_file))
        .route(
            "/{id}",
            get(get_record).patch(update_record).delete(delete_record),
        )
        .with_state(state)
}

/// Collection-scoped file routes. Uploading goes through the records API
/// (`/{name}/records/upload`); here files can only be listed or downloaded.
pub fn get_file_routes(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/{name}/files", get(list_collection_files))
        .route("/{name}/files/{*file_id}", get(download_collection_file))
        .with_state(state)
}

async fn list_records(
    Path(name): Path<String>,
    Query(params): Query<PaginationParams>,
    state: axum::extract::State<AppState>,
    RequestContext(sql_context): RequestContext,
) -> Result<Json<RecordListResponse>, APIError> {
    match state.records_repo().list(&name, sql_context, params).await {
        Ok(values) => Ok(Json(values)),
        Err(err) => Err(err.into()),
    }
}

async fn get_record(
    Path((name, id)): Path<(String, String)>,
    Query(params): Query<PaginationParams>,
    state: State<AppState>,
    RequestContext(sql_context): RequestContext,
) -> Result<Json<Record>, APIError> {
    match state
        .records_repo()
        .get_record(&name, &id, params.expand.as_deref(), &sql_context)
        .await
    {
        Ok(res) => Ok(Json(res)),
        Err(err) => Err(err.into()),
    }
}

async fn create_record(
    Path(name): Path<String>,
    state: State<AppState>,
    RequestContext(mut sql_context): RequestContext,
    Json(body): Json<CreateRecordRequest>,
) -> Result<Json<Record>, APIError> {
    sql_context.data = Some(Value::Object(body.data.clone()));
    match state
        .records_repo()
        .create_record(name, body, sql_context)
        .await
    {
        Ok(res) => Ok(Json(res)),
        Err(err) => Err(err.into()),
    }
}

async fn update_record(
    Path((name, id)): Path<(String, String)>,
    state: State<AppState>,
    RequestContext(sql_context): RequestContext,
    Json(body): Json<UpdateRecordRequest>,
) -> Result<Json<Record>, APIError> {
    let updated = state
        .records_repo()
        .update_record(&name, &id, body, &sql_context)
        .await
        .map_err(APIError::from)?;

    Ok(Json(updated))
}

async fn delete_record(
    Path((name, id)): Path<(String, String)>,
    state: State<AppState>,
    RequestContext(sql_context): RequestContext,
) -> Result<Json<Value>, APIError> {
    state
        .records_repo()
        .delete_record(&name, &id, &sql_context)
        .await
        .map_err(APIError::from)?;

    Ok(Json(json!({"details": "record deleted successfully."})))
}

/// Keeps the distinction multer already makes between a malformed request
/// (400) and one that exceeded the configured body limit (413). Collapsing
/// both into a generic validation error hides the actionable part: how large
/// an upload is allowed to be.
fn multipart_error(error: MultipartError, max_request_body_bytes: usize) -> APIError {
    if error.status() == axum::http::StatusCode::PAYLOAD_TOO_LARGE {
        return APIError::PayloadTooLarge {
            message: format!(
                "upload exceeds the {} MiB request body limit",
                max_request_body_bytes / (1024 * 1024)
            ),
        };
    }

    APIError::Validation {
        message: format!("invalid multipart form data: {}", error.body_text()),
        details: Value::Null,
    }
}

/// A multipart part spooled to disk for streaming into storage.
///
/// Dropping it removes the temp file, so both success and every error path
/// leave the staging directory clean.
struct StagedUpload {
    path: PathBuf,
    file_name: String,
    content_type: String,
    size_bytes: usize,
}

impl Drop for StagedUpload {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Reads a multipart part in chunks into a temp file. Memory use stays bounded
/// regardless of the part size, which is what makes multi-GB uploads possible.
async fn stage_upload(
    mut field: Field<'_>,
    max_request_body_bytes: usize,
) -> Result<StagedUpload, APIError> {
    let path = std::env::temp_dir().join(format!("crabbase-upload-{}.part", Uuid::new_v4()));
    let mut staged = StagedUpload {
        path,
        file_name: field.file_name().unwrap_or("unnamed").to_string(),
        content_type: field
            .content_type()
            .unwrap_or("application/octet-stream")
            .to_string(),
        size_bytes: 0,
    };

    let mut file = tokio::fs::File::create(&staged.path)
        .await
        .map_err(|e| APIError::Internal {
            message: "failed to create upload staging file".to_string(),
            details: Value::String(e.to_string()),
        })?;

    while let Some(chunk) = field
        .chunk()
        .await
        .map_err(|e| multipart_error(e, max_request_body_bytes))?
    {
        file.write_all(&chunk)
            .await
            .map_err(|e| APIError::Internal {
                message: "failed to write upload staging file".to_string(),
                details: Value::String(e.to_string()),
            })?;
        staged.size_bytes = staged.size_bytes.saturating_add(chunk.len());
    }

    file.flush().await.map_err(|e| APIError::Internal {
        message: "failed to flush upload staging file".to_string(),
        details: Value::String(e.to_string()),
    })?;

    Ok(staged)
}

async fn upload_record_file(
    Path(name): Path<String>,
    State(state): State<AppState>,
    RequestContext(sql_context): RequestContext,
    mut multipart: Multipart,
) -> Result<Json<Value>, APIError> {
    let collection = state
        .records_repo()
        .authorize_upload(&name, &sql_context)
        .await
        .map_err(APIError::from)?;

    let max_request_body_bytes = state.max_request_body_bytes;

    // Multipart parts named after a file column get that column's constraints.
    // Parts that do not match a file column keep the generic upload behavior.
    let file_columns: Vec<&crabbase_core::models::Column> = collection
        .fields
        .iter()
        .filter(|c| c.data_type == DataTypes::File)
        .collect();

    let mut staged_inputs = Vec::new();
    let mut part_counts: HashMap<String, usize> = HashMap::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| multipart_error(e, max_request_body_bytes))?
    {
        let part_name = field.name().unwrap_or("file").to_string();
        let column = file_columns.iter().copied().find(|c| c.name == part_name);

        if let Some(col) = column {
            let seen = part_counts.entry(col.name.clone()).or_insert(0);
            *seen += 1;
            // How many parts this field takes comes straight from min/max:
            // unset max keeps the legacy single-file rule, unless min already
            // describes a range above one.
            let max_parts = col.max.unwrap_or(if col.min.is_some_and(|m| m > 1) {
                usize::MAX
            } else {
                1
            });
            if *seen > max_parts {
                let message = if max_parts == 1 {
                    format!("field '{}' accepts a single file", col.name)
                } else {
                    format!("field '{}' accepts at most {} file(s)", col.name, max_parts)
                };
                return Err(APIError::Validation {
                    message,
                    details: Value::Null,
                });
            }
        }

        let staged = stage_upload(field, max_request_body_bytes).await?;

        if let Some(col) = column {
            col.validate_file_upload(&staged.file_name, &staged.content_type, staged.size_bytes)
                .map_err(|message| APIError::Validation {
                    message,
                    details: Value::Null,
                })?;
        }

        staged_inputs.push(staged);
    }

    if staged_inputs.is_empty() {
        return Err(APIError::Validation {
            message: "No file was uploaded".to_string(),
            details: Value::Null,
        });
    }

    let mut uploaded_results = Vec::with_capacity(staged_inputs.len());
    for staged in &staged_inputs {
        uploaded_results.push(
            state
                .file_service()
                .upload_from_path(&name, &staged.file_name, &staged.content_type, &staged.path)
                .await?,
        );
    }

    // Response mirrors the stored `_files` metadata rows. The rare case where an
    // object was stored but its metadata row could not be written falls back to
    // the storage key so callers can still reference the uploaded object.
    let files: Vec<Value> = uploaded_results
        .into_iter()
        .map(|uploaded| match uploaded.record {
            Some(record) => serde_json::to_value(record).unwrap_or(Value::Null),
            None => json!({
                "id": Value::Null,
                "key": uploaded.key,
                "backend": uploaded.backend,
                "collectionName": name,
            }),
        })
        .collect();

    Ok(Json(json!({ "files": files })))
}

pub async fn list_collection_files(
    Path(name): Path<String>,
    State(state): State<AppState>,
    RequestContext(sql_context): RequestContext,
) -> Result<Json<Value>, APIError> {
    // 1. Authorize list_rule for collection
    state
        .records_repo()
        .authorize_list(&name, &sql_context)
        .await
        .map_err(APIError::from)?;

    // 2. Fetch all files for this collection
    let files = state.file_service().list_by_collection(&name).await?;

    let items: Vec<Value> = files
        .into_iter()
        .map(|f| {
            let path = format!("/api/collections/{}/files/{}", name, f.id);
            json!({
                "id": f.id,
                "key": f.key,
                "name": f.original_name,
                "size": f.size_bytes,
                "contentType": f.content_type,
                "collectionName": f.collection_name,
                "created": f.created,
                "updated": f.updated,
                "path": path,
            })
        })
        .collect();

    let total = items.len();

    Ok(Json(json!({
        "items": items,
        "totalItems": total,
    })))
}

pub async fn download_collection_file(
    Path((name, file_id)): Path<(String, String)>,
    State(state): State<AppState>,
    Query(query): Query<FileQuery>,
    RequestContext(sql_context): RequestContext,
) -> Result<Response, APIError> {
    let file_rec = state
        .file_service()
        .get_record_by_id_or_key(&file_id)
        .await?
        .ok_or_else(|| APIError::NotFound {
            resource: format!("File {file_id}"),
        })?;

    // A file id/key is globally unique; never let it be fetched through a
    // different collection's path.
    if file_rec.collection_name != name {
        return Err(APIError::NotFound {
            resource: format!("File {file_id}"),
        });
    }

    let sql_context = resolve_file_token(&state, query.token.as_deref(), sql_context).await?;

    state
        .records_repo()
        .authorize_view(&name, &sql_context)
        .await
        .map_err(APIError::from)?;

    let bytes = state.file_service().download(&file_rec.key).await?;
    let kind = if is_truthy(query.download.as_deref()) {
        "attachment"
    } else {
        "inline"
    };

    Response::builder()
        .header(header::CONTENT_TYPE, file_rec.content_type)
        .header(
            header::CONTENT_DISPOSITION,
            content_disposition(kind, &file_rec.original_name),
        )
        .body(Body::from(bytes))
        .map_err(|e| APIError::Internal {
            message: format!("failed to build response: {e}"),
            details: serde_json::Value::Null,
        })
}
