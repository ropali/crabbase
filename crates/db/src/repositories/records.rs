use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;
use sqlx::{Column as _, Pool, Postgres, Row};
use tracing::warn;
use uuid::Uuid;

use crate::{
    binder::{bind_typed_value, bind_typed_value_to_query},
    repositories::collections::CollectionRepository,
};
use crabbase_core::outbox::{Op, Origin, RealtimeSink};
use crabbase_core::{
    errors::RepositoryError,
    models::{
        Collection, Column, CreateRecordRequest, DataTypes, PaginationParams, Record,
        RecordListResponse, TypedValue, UpdateRecordRequest,
    },
    rules::{
        compiler::{RulesSqlCompiler, SqlContext},
        parser::{RuleParser, tokenize},
    },
    utils::string_utils::{quote_ident, random_str},
};

use crate::repositories::files::FileResponse;
use bcrypt;

/// Trait implemented by file storage services to delete files on disk and in database.
#[async_trait::async_trait]
pub trait FileDeleter: Send + Sync {
    async fn delete_file(&self, id_or_key: &str) -> Result<(), String>;
}

pub fn coerce_field_value(
    fields: &[Column],
    col_name: &str,
    val: &Value,
) -> Result<TypedValue, RepositoryError> {
    let col_def = fields.iter().find(|c| c.name == col_name);
    match col_def {
        Some(definition) => definition
            .coerce_value(val)
            .map_err(|e| RepositoryError::Validation {
                message: e,
                field: Some(col_name.to_string()),
            }),
        None => {
            if col_name == "id" {
                match val {
                    Value::String(s) => {
                        let u = Uuid::parse_str(s).map_err(|e| RepositoryError::Validation {
                            message: format!("invalid UUID for id: {e}"),
                            field: Some("id".to_string()),
                        })?;
                        Ok(TypedValue::Uuid(u))
                    }
                    _ => Ok(TypedValue::Null(DataTypes::Relation)),
                }
            } else {
                Ok(TypedValue::Text(
                    val.as_str().unwrap_or(&val.to_string()).to_string(),
                ))
            }
        }
    }
}

fn column_types_of(col: &Collection) -> HashMap<String, DataTypes> {
    col.fields
        .iter()
        .map(|f| (f.name.clone(), f.data_type.clone()))
        .collect()
}

const RESERVED_RECORD_FIELDS: [&str; 3] = ["id", "created", "updated"];

/// All record payload keys must correspond to declared collection fields.
/// `id`, `created`, and `updated` are managed by the database and are never
/// writable through record create/update payloads.
fn validate_write_fields(
    col: &Collection,
    data: &serde_json::Map<String, Value>,
) -> Result<(), RepositoryError> {
    let allowed: HashSet<&str> = col.fields.iter().map(|f| f.name.as_str()).collect();

    for field_name in data.keys() {
        if RESERVED_RECORD_FIELDS.contains(&field_name.as_str()) {
            return Err(RepositoryError::Validation {
                message: format!("field '{}' is managed by the system", field_name),
                field: Some(field_name.clone()),
            });
        }
        if !allowed.contains(field_name.as_str()) {
            return Err(RepositoryError::Validation {
                message: format!("unknown field '{}'", field_name),
                field: Some(field_name.clone()),
            });
        }
    }

    Ok(())
}

#[derive(Clone)]
pub struct RecordsRepository {
    db: Pool<Postgres>,
    file_deleter: Option<Arc<dyn FileDeleter>>,
    realtime: RealtimeSink,
}

/// Flat row JSON stored in the outbox: system columns plus every declared
/// field, raw (hidden/auth columns included). Sanitization happens at render
/// time in `crabbase_realtime::auth::sanitize_event_record`.
fn row_as_json(row: &sqlx::postgres::PgRow) -> Value {
    let mut map = serde_json::Map::new();
    for col in row.columns() {
        let name = col.name();
        map.insert(name.to_string(), Record::column_to_value(row, name));
    }
    Value::Object(map)
}

pub struct CompiledRule {
    pub sql_clause: String,
    pub bindings: Vec<String>,
}

impl RecordsRepository {
    pub fn new(db: Pool<Postgres>) -> Self {
        Self {
            db,
            file_deleter: None,
            realtime: RealtimeSink::disabled(),
        }
    }

    pub fn with_file_deleter(mut self, deleter: Arc<dyn FileDeleter>) -> Self {
        self.file_deleter = Some(deleter);
        self
    }

    pub fn with_realtime(mut self, realtime: RealtimeSink) -> Self {
        self.realtime = realtime;
        self
    }

    // Compiles a collection rule expression into a parameterized SQL WHERE clause.
    /// Returns:
    /// - `Ok(Some(clause))` if a rule expression is present and compiled.
    /// - `Ok(None)` if the rule is empty/public or the user is an admin.
    /// - `Err(RepositoryError::Forbidden)` if rule is None and caller is not an admin.
    pub fn compile_rule(
        rule: &Option<String>,
        sql_context: &SqlContext,
        param_offset: usize,
        column_types: &HashMap<String, DataTypes>,
    ) -> Result<Option<CompiledRule>, RepositoryError> {
        if sql_context.is_admin() {
            return Ok(None);
        }

        match rule {
            None => Err(RepositoryError::Forbidden(
                "Only admin can perform this action".to_string(),
            )),
            Some(r) if r.trim().is_empty() => Ok(None),
            Some(expr) => {
                let tokens = tokenize(expr);
                let mut parser = RuleParser::new(tokens);

                let ast = parser.parse().map_err(|e| RepositoryError::Validation {
                    message: format!("Invalid rule expression: {}", e),
                    field: None,
                })?;

                let mut compiler = RulesSqlCompiler::new(sql_context.clone())
                    .with_column_types(column_types.clone());
                compiler.binding_offset = param_offset;

                let sql_clause =
                    compiler
                        .compile(&ast)
                        .map_err(|e| RepositoryError::Validation {
                            message: format!("Failed to compile rule: {}", e),
                            field: None,
                        })?;

                Ok(Some(CompiledRule {
                    sql_clause,
                    bindings: compiler.bindings,
                }))
            }
        }
    }

    /// Authorizes and prepares file upload for a collection.
    pub async fn authorize_upload(
        &self,
        collection_name: &str,
        sql_context: &SqlContext,
    ) -> Result<Collection, RepositoryError> {
        let col_repo = CollectionRepository::new(self.db.clone());
        let col = col_repo.get_by_name(collection_name).await?;
        self.check_upload_permission(&col, sql_context).await?;
        Ok(col)
    }

    /// Authorizes and prepares file viewing/downloading for a collection.
    pub async fn authorize_view(
        &self,
        collection_name: &str,
        sql_context: &SqlContext,
    ) -> Result<Collection, RepositoryError> {
        let col_repo = CollectionRepository::new(self.db.clone());
        let col = col_repo.get_by_name(collection_name).await?;
        self.check_view_permission(&col, sql_context).await?;
        Ok(col)
    }

    /// Authorizes and prepares listing files for a collection.
    pub async fn authorize_list(
        &self,
        collection_name: &str,
        sql_context: &SqlContext,
    ) -> Result<Collection, RepositoryError> {
        let col_repo = CollectionRepository::new(self.db.clone());
        let col = col_repo.get_by_name(collection_name).await?;
        self.check_list_permission(&col, sql_context).await?;
        Ok(col)
    }

    /// Checks if the caller has permission to list files for this collection
    /// based on the collection's list_rule directly.
    pub async fn check_list_permission(
        &self,
        col: &Collection,
        sql_context: &SqlContext,
    ) -> Result<(), RepositoryError> {
        self.check_rule_permission(col, &col.list_rule, sql_context)
            .await
    }

    /// Checks if the caller has permission to upload files for this collection
    /// based on the collection's create_rule directly.
    pub async fn check_upload_permission(
        &self,
        col: &Collection,
        sql_context: &SqlContext,
    ) -> Result<(), RepositoryError> {
        self.check_rule_permission(col, &col.create_rule, sql_context)
            .await
    }

    /// Checks if the caller has permission to view/download files for this collection
    /// based on the collection's view_rule directly.
    pub async fn check_view_permission(
        &self,
        col: &Collection,
        sql_context: &SqlContext,
    ) -> Result<(), RepositoryError> {
        self.check_rule_permission(col, &col.view_rule, sql_context)
            .await
    }

    /// Evaluates an access rule directly against the caller's SQL context.
    pub async fn check_rule_permission(
        &self,
        col: &Collection,
        rule: &Option<String>,
        sql_context: &SqlContext,
    ) -> Result<(), RepositoryError> {
        if sql_context.is_admin() {
            return Ok(());
        }

        let column_types = column_types_of(col);
        match Self::compile_rule(rule, sql_context, 0, &column_types)? {
            None => Ok(()),
            Some(compiled) => {
                let check_sql = format!("SELECT ({})", compiled.sql_clause);
                let mut query = sqlx::query_scalar::<_, bool>(&check_sql);
                for b in &compiled.bindings {
                    query = query.bind(b);
                }
                let allowed: bool = query.fetch_one(&self.db).await.unwrap_or(false);
                if allowed {
                    Ok(())
                } else {
                    Err(RepositoryError::Forbidden(
                        "Only admin can perform this action".to_string(),
                    ))
                }
            }
        }
    }

    /// Extracts all file keys/IDs from record data for fields of type DataTypes::File.
    pub fn extract_file_keys(
        col: &Collection,
        data: &serde_json::Map<String, Value>,
    ) -> Vec<String> {
        let mut keys = Vec::new();
        for field in col.fields.iter().filter(|f| f.data_type == DataTypes::File) {
            if let Some(val) = data.get(&field.name) {
                match val {
                    Value::String(s) => {
                        let trimmed = s.trim();
                        if !trimmed.is_empty() {
                            keys.push(trimmed.to_string());
                        }
                    }
                    Value::Array(arr) => {
                        for item in arr {
                            if let Some(s) = item.as_str() {
                                let trimmed = s.trim();
                                if !trimmed.is_empty() {
                                    keys.push(trimmed.to_string());
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        keys
    }

    /// Determines which file keys/IDs are orphaned (replaced or cleared) when updating record data.
    pub fn extract_replaced_file_keys(
        col: &Collection,
        old_data: &serde_json::Map<String, Value>,
        new_data: &serde_json::Map<String, Value>,
    ) -> Vec<String> {
        let mut files_to_delete = Vec::new();
        for field in col.fields.iter().filter(|f| f.data_type == DataTypes::File) {
            if new_data.contains_key(&field.name) {
                let old_val = old_data.get(&field.name);
                let new_val = new_data.get(&field.name);

                match (old_val, new_val) {
                    (Some(Value::String(old_key)), Some(Value::String(new_key))) => {
                        let old_trimmed = old_key.trim();
                        let new_trimmed = new_key.trim();
                        if !old_trimmed.is_empty() && old_trimmed != new_trimmed {
                            files_to_delete.push(old_trimmed.to_string());
                        }
                    }
                    (Some(Value::String(old_key)), Some(Value::Null)) => {
                        let old_trimmed = old_key.trim();
                        if !old_trimmed.is_empty() {
                            files_to_delete.push(old_trimmed.to_string());
                        }
                    }
                    (Some(Value::Array(old_arr)), Some(Value::Array(new_arr))) => {
                        for old_item in old_arr {
                            if let Some(old_str) = old_item.as_str() {
                                let old_trimmed = old_str.trim();
                                if !old_trimmed.is_empty()
                                    && !new_arr.iter().any(|n| n.as_str() == Some(old_str))
                                {
                                    files_to_delete.push(old_trimmed.to_string());
                                }
                            }
                        }
                    }
                    (Some(Value::Array(old_arr)), Some(Value::Null)) => {
                        for old_item in old_arr {
                            if let Some(old_str) = old_item.as_str() {
                                let old_trimmed = old_str.trim();
                                if !old_trimmed.is_empty() {
                                    files_to_delete.push(old_trimmed.to_string());
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        files_to_delete
    }

    /// Replaces each file field's stored id/key in-place with its `_files`
    /// record (an array of records for multi-file fields). Ids/keys with no
    /// metadata row are left as-is so the value is never silently lost.
    pub async fn enrich_file_fields(&self, records: &mut [Record], col: &Collection) {
        let file_fields: Vec<&Column> = col
            .fields
            .iter()
            .filter(|f| f.data_type == DataTypes::File)
            .collect();

        if file_fields.is_empty() || records.is_empty() {
            return;
        }

        let mut file_ids = Vec::new();
        for record in records.iter() {
            for field in &file_fields {
                match record.data.get(&field.name) {
                    Some(Value::String(s)) if !s.trim().is_empty() => {
                        file_ids.push(s.trim().to_string())
                    }
                    Some(Value::Array(arr)) => file_ids.extend(
                        arr.iter()
                            .filter_map(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string),
                    ),
                    _ => {}
                }
            }
        }

        if file_ids.is_empty() {
            return;
        }

        let uuids: Vec<Uuid> = file_ids
            .iter()
            .filter_map(|s| Uuid::parse_str(s).ok())
            .collect();

        // Records may store either the file id or its storage key.
        let Ok(rows) = sqlx::query_as::<_, FileResponse>(
            "SELECT * FROM _files WHERE id = ANY($1) OR key = ANY($2)",
        )
        .bind(&uuids)
        .bind(&file_ids)
        .fetch_all(&self.db)
        .await
        else {
            warn!("failed to load file metadata; leaving file references unexpanded");
            return;
        };

        let meta_map: HashMap<&str, &FileResponse> = rows
            .iter()
            .flat_map(|r| {
                [
                    (r.id.as_str(), r),
                    (r.key.as_str(), r),
                    (r.original_name.as_str(), r),
                ]
            })
            .collect();

        let to_value = |id: &str| -> Option<Value> {
            meta_map.get(id).and_then(|r| serde_json::to_value(r).ok())
        };

        for record in records.iter_mut() {
            for field in &file_fields {
                match record.data.get(&field.name).cloned() {
                    Some(Value::String(s)) => {
                        if let Some(file) = to_value(s.trim()) {
                            record.data.insert(field.name.clone(), file);
                        }
                    }
                    Some(Value::Array(arr)) => {
                        let expanded: Vec<Value> = arr
                            .iter()
                            .map(|item| match item.as_str() {
                                Some(s) => to_value(s.trim()).unwrap_or_else(|| item.clone()),
                                None => item.clone(),
                            })
                            .collect();
                        record
                            .data
                            .insert(field.name.clone(), Value::Array(expanded));
                    }
                    _ => {}
                }
            }
        }
    }

    /// Batch-expands relation columns in-place across a slice of records,
    /// strictly enforcing target collection view rules and redacting hidden fields.
    pub async fn expand_records(
        &self,
        records: &mut [Record],
        collection: &Collection,
        expand_param: Option<&str>,
        sql_context: &SqlContext,
    ) -> Result<(), RepositoryError> {
        let Some(expand_str) = expand_param.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(());
        };

        if records.is_empty() {
            return Ok(());
        }

        let is_admin = sql_context.is_admin();
        let col_repo = CollectionRepository::new(self.db.clone());

        //1. parse and deduplicate request field names (?expand=author,category)
        let requested_fields: HashSet<&str> = expand_str
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();

        // 2. Identify relation columns in parent collection
        let relation_columns: Vec<&Column> = requested_fields
            .into_iter()
            .filter_map(|field_name| {
                collection
                    .fields
                    .iter()
                    .find(|col| col.name == field_name && col.data_type == DataTypes::Relation)
            })
            .collect();

        // 3. Process each relation sequentially
        for col in relation_columns {
            let Some(target_table) = col.related_to.as_deref().filter(|s| !s.is_empty()) else {
                continue;
            };

            // Fetch target collection schema
            let target_col = match col_repo.get_by_name(target_table).await {
                Ok(c) => c,
                Err(e) => return Err(e),
            };

            // Collect unique foreign key UUIDs across all records on this page
            let mut unique_uuids: HashSet<Uuid> = HashSet::new();

            for record in records.iter() {
                if let Some(val) = record.data.get(&col.name) {
                    if col.is_multiple() {
                        if let Some(arr) = val.as_array() {
                            for item in arr {
                                if let Some(id_str) = item.as_str()
                                    && let Ok(parsed_uuid) = Uuid::parse_str(id_str)
                                {
                                    unique_uuids.insert(parsed_uuid);
                                }
                            }
                        }
                    } else if let Some(id_str) = val.as_str()
                        && let Ok(parsed_uuid) = Uuid::parse_str(id_str)
                    {
                        unique_uuids.insert(parsed_uuid);
                    }
                }
            }

            // Short-circuit: if no records have foreign keys, skip DB round-trip
            if unique_uuids.is_empty() {
                continue;
            }

            let uuid_list: Vec<Uuid> = unique_uuids.into_iter().collect();

            // Build query: WHERE id = ANY($1)
            let mut sql = format!(
                "SELECT * FROM {} WHERE id = ANY($1)",
                quote_ident(target_table)
            );

            // Compile target view_rule if not admin. A malformed rule must fail
            // closed: propagate the error instead of silently dropping the
            // clause and returning records the caller may not view.
            let mut bindings: Vec<String> = Vec::new();
            if !is_admin
                && let Some(compiled) = Self::compile_rule(
                    &target_col.view_rule,
                    sql_context,
                    1,
                    &column_types_of(&target_col),
                )?
            {
                sql.push_str(&format!(" AND ({})", compiled.sql_clause));
                bindings = compiled.bindings;
            }

            let mut query = sqlx::query(&sql).bind(&uuid_list);
            for b in &bindings {
                query = query.bind(b);
            }

            let rows = query.fetch_all(&self.db).await?;

            // Build lookup map and sanitize related records
            let mut lookup: HashMap<String, Record> = HashMap::with_capacity(rows.len());
            for row in rows {
                let mut rec = Record::from_row(&row)?;
                Self::sanitize_record(&mut rec, &target_col, sql_context);
                lookup.insert(rec.id.clone(), rec);
            }

            // Attach expanded records into record.expand["<col_name>"]
            for record in records.iter_mut() {
                if let Some(val) = record.data.get(&col.name) {
                    if col.is_multiple() {
                        if let Some(arr) = val.as_array() {
                            let related_records: Vec<Value> = arr
                                .iter()
                                .filter_map(|item| item.as_str())
                                .filter_map(|fk_str| lookup.get(fk_str))
                                .map(|rec| serde_json::to_value(rec).unwrap_or(Value::Null))
                                .collect();

                            let expand_obj = record.expand.get_or_insert_with(serde_json::Map::new);
                            expand_obj.insert(col.name.clone(), Value::Array(related_records));
                        }
                    } else if let Some(fk_str) = val.as_str()
                        && let Some(related_record) = lookup.get(fk_str)
                    {
                        let expand_obj = record.expand.get_or_insert_with(serde_json::Map::new);
                        let serialized =
                            serde_json::to_value(related_record).unwrap_or(Value::Null);
                        expand_obj.insert(col.name.clone(), serialized);
                    }
                }
            }
        }

        Ok(())
    }

    pub fn sanitize_record(record: &mut Record, col: &Collection, sql_context: &SqlContext) {
        // remove hidden fields
        for field in &col.fields {
            if field.hidden {
                record.data.remove(&field.name);
            }
        }

        // Remove sensitive fields like password and token key
        if col.collection_type.eq_ignore_ascii_case("auth") {
            record.data.remove("password");
            record.data.remove("token_key");
            record.data.remove("tokenKey");

            let is_email_public = record
                .data
                .get("emailVisibility")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            let if_admin = sql_context.is_admin();

            let is_owner = sql_context
                .auth
                .as_ref()
                .and_then(|v| v.get("id"))
                .and_then(|v| v.as_str())
                .map(|auth_id| auth_id == record.id)
                .unwrap_or(false);

            if !is_email_public && !if_admin && !is_owner {
                record.data.remove("email");
            }
        }
    }

    pub async fn list(
        &self,
        collection: &str,
        sql_context: SqlContext,
        params: PaginationParams,
    ) -> Result<RecordListResponse, RepositoryError> {
        let is_admin = sql_context.is_admin();
        let page = params.page.unwrap_or(1);
        let per_page = params.per_page.unwrap_or(20).clamp(1, 100);

        let col = CollectionRepository::new(self.db.clone())
            .get_by_name(collection)
            .await?;

        // Projection and sort are client input, so they must be checked
        // against the real schema. Otherwise a typo reaches Postgres and the
        // resulting "column does not exist" is reported as a 500.
        let allowed_fields: HashSet<&str> = ["id", "created", "updated"]
            .into_iter()
            .chain(col.fields.iter().map(|f| f.name.as_str()))
            .collect();

        let mut sql_columns: Vec<&str> = params
            .fields
            .as_deref()
            .map(|f| {
                f.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<&str>>()
            })
            .unwrap_or_default();
        sql_columns.sort_unstable();
        sql_columns.dedup();

        if let Some(unknown) = sql_columns
            .iter()
            .find(|field| !allowed_fields.contains(**field))
        {
            return Err(RepositoryError::Validation {
                message: format!("unknown field '{unknown}' in ?fields"),
                field: Some("fields".to_string()),
            });
        }

        let (order_dir, sort_key) = match params
            .sort
            .as_deref()
            .map(str::trim)
            .filter(|word| !word.is_empty())
        {
            Some(word) => {
                let (descending, key) = if let Some(rest) = word.strip_prefix('-') {
                    (true, rest.trim())
                } else if let Some(rest) = word.strip_prefix('+') {
                    (false, rest.trim())
                } else {
                    (false, word)
                };

                if key.is_empty() {
                    return Err(RepositoryError::Validation {
                        message: "?sort must name a field, optionally prefixed with - or +"
                            .to_string(),
                        field: Some("sort".to_string()),
                    });
                }
                if !allowed_fields.contains(key) {
                    return Err(RepositoryError::Validation {
                        message: format!("unknown field '{key}' in ?sort"),
                        field: Some("sort".to_string()),
                    });
                }

                (if descending { "DESC" } else { "ASC" }, key)
            }
            None => ("", ""),
        };

        let client_filter = params.filter.as_deref().filter(|s| !s.is_empty());

        let effective_rule: Option<String> = if is_admin {
            client_filter.map(|f| f.to_string())
        } else {
            match &col.list_rule {
                None => {
                    return Err(RepositoryError::Forbidden(
                        "Only admin can perform this action".to_string(),
                    ));
                }
                Some(rule) if rule.trim().is_empty() => client_filter.map(|f| f.to_string()),
                Some(rule) => match client_filter {
                    Some(cf) => Some(format!("({}) && ({})", rule, cf)),
                    None => Some(rule.clone()),
                },
            }
        };

        let select_sql_fields = if !sql_columns.is_empty() {
            // System columns are always fetched: Record::from_row needs them
            // for the envelope (id/created/updated), while projection only
            // controls which user fields land in `data`.
            let mut selected: HashSet<&str> = ["id", "created", "updated"].into_iter().collect();
            selected.extend(sql_columns.iter().copied());
            let mut selected: Vec<&str> = selected.into_iter().collect();
            selected.sort_unstable();
            selected
                .iter()
                .map(|f| quote_ident(f))
                .collect::<Vec<String>>()
                .join(",")
        } else {
            "*".to_string()
        };

        let mut base_query = format!(
            "SELECT {} FROM {}",
            select_sql_fields,
            quote_ident(collection)
        );
        let mut count_base_query = format!("SELECT COUNT(id) FROM {}", quote_ident(collection));
        let mut bindings: Vec<String> = vec![];

        if let Some(rule_expr) = effective_rule {
            let tokens = tokenize(&rule_expr);

            let mut parser = RuleParser::new(tokens);

            let ast = parser.parse().map_err(|e| RepositoryError::Validation {
                message: format!("Invalid filter expression: {}", e),
                field: None,
            })?;

            let mut compiler =
                RulesSqlCompiler::new(sql_context.clone()).with_column_types(column_types_of(&col));

            let sql_clause = compiler
                .compile(&ast)
                .map_err(|e| RepositoryError::Validation {
                    message: format!("failed to compile filter: {}", e),
                    field: None,
                })?;

            base_query.push_str(&format!(" WHERE {}", sql_clause));
            count_base_query.push_str(&format!(" WHERE {}", sql_clause));
            bindings = compiler.bindings;
        }

        if !order_dir.is_empty() {
            let sort_is_geopoint = col
                .fields
                .iter()
                .any(|f| f.name == sort_key && f.data_type == DataTypes::GeoPoint);
            if sort_is_geopoint {
                // Sort coordinates numerically by latitude, then longitude.
                // Plain text ordering would put "10,..." before "9,...".
                let quoted = quote_ident(sort_key);
                base_query.push_str(&format!(
                    " ORDER BY {} {}, {} {}",
                    crabbase_core::geo::lat_sql(&quoted),
                    order_dir,
                    crabbase_core::geo::lng_sql(&quoted),
                    order_dir
                ));
            } else {
                base_query.push_str(&format!(
                    " ORDER BY {} {}",
                    quote_ident(sort_key),
                    order_dir
                ));
            }
        }

        let limit_idx = bindings.len() + 1;
        let offset_idx = bindings.len() + 2;
        base_query.push_str(&format!(" LIMIT ${limit_idx} OFFSET ${offset_idx}"));

        let offset = (page - 1) * per_page;

        let mut query = sqlx::query(&base_query);
        let mut count_query = sqlx::query_scalar(&count_base_query);

        for bind_val in &bindings {
            query = query.bind(bind_val);
            count_query = count_query.bind(bind_val);
        }

        let query = query.bind(per_page as i64).bind(offset as i64);

        let result = query.fetch_all(&self.db).await?;

        let total_count: i64 = count_query.fetch_one(&self.db).await?;
        let mut items = result
            .iter()
            .filter_map(|r| Record::from_row(r).ok())
            .collect::<Vec<Record>>();

        // In-place expand
        self.expand_records(&mut items, &col, params.expand.as_deref(), &sql_context)
            .await?;

        self.enrich_file_fields(&mut items, &col).await;

        for item in &mut items {
            Self::sanitize_record(item, &col, &sql_context);
        }

        Ok(RecordListResponse {
            items,
            total: total_count as u64,
            page,
            per_page,
            per_page_camel: per_page,
        })
    }

    /// Fetches a record exactly as stored, without rule checks, expansion or
    /// file-field enrichment. Used internally where raw ids/keys are needed.
    async fn get_record_raw(&self, collection: &str, id: &str) -> Result<Record, RepositoryError> {
        let id_uuid = uuid::Uuid::parse_str(id).ok();
        let sql = format!("SELECT * FROM {} WHERE id = $1", quote_ident(collection));
        let mut query = sqlx::query(&sql);
        query = if let Some(uuid) = id_uuid {
            query.bind(uuid)
        } else {
            query.bind(id.to_string())
        };

        let row = query.fetch_one(&self.db).await?;
        Ok(Record::from_row(&row)?)
    }

    pub async fn get_record(
        &self,
        collection: &str,
        id: &str,
        expand: Option<&str>,
        sql_context: &SqlContext,
    ) -> Result<Record, RepositoryError> {
        let col_repo = CollectionRepository::new(self.db.clone());

        let col = col_repo.get_by_name(collection).await?;

        let id_uuid = uuid::Uuid::parse_str(id).ok();

        let mut sql = format!("SELECT * FROM {} WHERE id = $1", quote_ident(collection));
        let mut bindings: Vec<String> = Vec::new();

        if !sql_context.is_admin()
            && let Some(compiled) =
                Self::compile_rule(&col.view_rule, sql_context, 1, &column_types_of(&col))?
        {
            sql.push_str(&format!(" AND ({})", compiled.sql_clause));
            bindings = compiled.bindings;
        }

        let mut query = sqlx::query(&sql);
        if let Some(uuid) = id_uuid {
            query = query.bind(uuid);
        } else {
            query = query.bind(id.to_string());
        };

        for b in &bindings {
            query = query.bind(b)
        }

        let row = query.fetch_one(&self.db).await?;
        let mut record = Record::from_row(&row)?;

        // In place expand single record
        self.expand_records(std::slice::from_mut(&mut record), &col, expand, sql_context)
            .await?;

        self.enrich_file_fields(std::slice::from_mut(&mut record), &col)
            .await;

        Self::sanitize_record(&mut record, &col, sql_context);

        Ok(record)
    }

    pub async fn create_record(
        &self,
        collection: String,
        mut body: CreateRecordRequest,
        mut sql_context: SqlContext,
    ) -> Result<Record, RepositoryError> {
        let obj = &mut body.data;

        if obj.is_empty() {
            return Err(RepositoryError::NotFound("Empty Input".to_string()));
        }

        let col_repo = CollectionRepository::new(self.db.clone());
        let exist = col_repo.exists(&collection).await;

        if !exist {
            return Err(RepositoryError::NotFound(
                "Collection does not exist".to_string(),
            ));
        }

        let col = col_repo.get_by_name(&collection).await?;
        let is_admin = sql_context.is_admin();

        // Enforce create_rule
        if !is_admin {
            if sql_context.data.is_none() {
                sql_context.data = Some(serde_json::Value::Object(obj.clone()));
            }
            self.check_upload_permission(&col, &sql_context).await?;
        }

        if col.collection_type.eq_ignore_ascii_case("auth") {
            // Auth system fields are server-managed for non-admin callers:
            // public signup must not be able to self-verify or choose its
            // JWT token key.
            if !is_admin {
                obj.remove("verified");
                obj.remove("token_key");
                obj.remove("tokenKey");
            }

            if let Some(serde_json::Value::String(plain_pw)) = obj.get("password") {
                let hashed_pw = bcrypt::hash(plain_pw, bcrypt::DEFAULT_COST).map_err(|e| {
                    RepositoryError::OtherError(format!("Failed to hash password: {e}"))
                })?;

                obj.insert("password".to_string(), serde_json::Value::String(hashed_pw));
            }

            // Normalize "tokenKey" payload field to "token_key"
            if let Some(val) = obj.remove("tokenKey") {
                obj.insert("token_key".to_string(), val);
            }

            // IF token_key value is not present then generate one
            let is_missing_or_null = obj.get("token_key").is_none_or(|v| v.is_null());

            if is_missing_or_null {
                obj.insert(
                    "token_key".to_string(),
                    serde_json::Value::String(random_str(None)),
                );
            }

            if !obj.contains_key("emailVisibility") {
                obj.insert(
                    "emailVisibility".to_string(),
                    serde_json::Value::Bool(false),
                );
            }

            if !is_admin || !obj.contains_key("verified") {
                obj.insert("verified".to_string(), serde_json::Value::Bool(false));
            }
        }

        validate_write_fields(&col, obj)?;

        // Verify all required fields defined on the collection are present in the payload
        for field in &col.fields {
            if field.required && !matches!(field.name.as_str(), "id" | "created" | "updated") {
                match obj.get(&field.name) {
                    None | Some(Value::Null) => {
                        return Err(RepositoryError::Validation {
                            message: format!("field '{}' is required", field.name),
                            field: Some(field.name.clone()),
                        });
                    }
                    _ => {}
                }
            }
        }

        let entries: Vec<(&String, &Value)> = obj.iter().collect();

        let quoted_table = quote_ident(&collection);
        let mut query_builder =
            sqlx::QueryBuilder::<Postgres>::new(format!("INSERT INTO {} (", quoted_table));

        // Add columns with proper separation
        let mut separated_cols = query_builder.separated(",");
        for (col_name, _) in &entries {
            separated_cols.push(quote_ident(col_name));
        }

        separated_cols.push_unseparated(") VALUES (");

        // Add values as bound parameters
        let mut separated_values = query_builder.separated(",");
        for (col_name, val) in &entries {
            let typed = coerce_field_value(&col.fields, col_name, val)?;
            bind_typed_value(&mut separated_values, &typed);
        }
        separated_values.push_unseparated(")");

        query_builder.push(" RETURNING *");
        let query = query_builder.build();

        let mut tx = self.db.begin().await?;
        let row = match query.fetch_one(&mut *tx).await {
            Ok(row) => row,
            Err(err) => {
                tx.rollback().await.ok();
                return Err(RepositoryError::QueryFailed {
                    message: "failed to create the record".to_string(),
                    source: Some(err.to_string()),
                });
            }
        };

        let mut record = match Record::from_row(&row) {
            Ok(record) => record,
            Err(e) => {
                tx.rollback().await.ok();
                return Err(RepositoryError::QueryFailed {
                    message: "failed to decode record".to_string(),
                    source: Some(e.to_string()),
                });
            }
        };

        let event_record = row_as_json(&row);
        if let Err(err) = self
            .realtime
            .emit_tx(
                &mut tx,
                &collection,
                Op::Insert,
                Some(&record.id),
                Some(&event_record),
                None,
                Origin::Api,
            )
            .await
        {
            tx.rollback().await.ok();
            return Err(err.into());
        }

        tx.commit().await?;

        let mut create_ctx = sql_context.clone();
        if create_ctx.auth.is_none() {
            create_ctx.auth = Some(serde_json::json!({
                "id": record.id,
                "collectionName": col.name,
            }));
        }

        self.enrich_file_fields(std::slice::from_mut(&mut record), &col)
            .await;
        Self::sanitize_record(&mut record, &col, &create_ctx);

        Ok(record)
    }

    pub async fn update_record(
        &self,
        collection: &str,
        id: &str,
        mut payload: UpdateRecordRequest,
        sql_context: &SqlContext,
    ) -> Result<Record, RepositoryError> {
        let col_repo = CollectionRepository::new(self.db.clone());

        let exist = col_repo.exists(collection).await;

        if !exist {
            return Err(RepositoryError::NotFound(collection.to_string()));
        }

        if payload.data.is_empty() {
            return Err(RepositoryError::OtherError(
                "empty update payload".to_string(),
            ));
        }

        let col = col_repo.get_by_name(collection).await?;
        let is_admin = sql_context.is_admin();

        // Auth system fields are server-managed for non-admin callers. Strip
        // them before compiling the rule so `@request.data` sees the effective
        // payload and the rule's parameter offset stays correct.
        if !is_admin && col.collection_type.eq_ignore_ascii_case("auth") {
            payload.data.remove("verified");
            payload.data.remove("token_key");
            payload.data.remove("tokenKey");

            if payload.data.is_empty() {
                return Err(RepositoryError::Validation {
                    message: "no writable fields in update payload".to_string(),
                    field: None,
                });
            }
        }

        validate_write_fields(&col, &payload.data)?;

        // `@request.data.*` in the update rule refers to the incoming payload.
        let mut sql_context = sql_context.clone();
        if sql_context.data.is_none() {
            sql_context.data = Some(Value::Object(payload.data.clone()));
        }

        // The rule's placeholders must come after every SET parameter and the
        // id parameter. Enforcing it in the WHERE clause makes the rule apply
        // atomically to the row being updated.
        let rule_clause = Self::compile_rule(
            &col.update_rule,
            &sql_context,
            payload.data.len() + 1,
            &column_types_of(&col),
        )?;

        let mut tx = self.db.begin().await?;
        let id_uuid = uuid::Uuid::parse_str(id).ok();

        // Capture the old row in the SAME transaction that updates it. FOR
        // UPDATE prevents a torn read between this SELECT and the UPDATE.
        let old_sql = format!(
            "SELECT * FROM {} WHERE id = $1 FOR UPDATE",
            quote_ident(collection)
        );
        let mut old_query = sqlx::query(&old_sql);
        old_query = if let Some(uuid) = id_uuid {
            old_query.bind(uuid)
        } else {
            old_query.bind(id.to_string())
        };
        let old_row = match old_query.fetch_optional(&mut *tx).await {
            Ok(row) => row,
            Err(err) => {
                tx.rollback().await.ok();
                return Err(err.into());
            }
        };
        let Some(old_row) = old_row else {
            tx.rollback().await.ok();
            return Err(RepositoryError::NotFound(format!("record {id}")));
        };
        let existing_record = match Record::from_row(&old_row) {
            Ok(record) => record,
            Err(e) => {
                tx.rollback().await.ok();
                return Err(RepositoryError::QueryFailed {
                    message: "failed to decode existing record".to_string(),
                    source: Some(e.to_string()),
                });
            }
        };

        // Determine if any File fields are being replaced or cleared
        let files_to_delete = if self.file_deleter.is_some() {
            Self::extract_replaced_file_keys(&col, &existing_record.data, &payload.data)
        } else {
            Vec::new()
        };

        if col.collection_type.eq_ignore_ascii_case("auth")
            && let Some(serde_json::Value::String(plain_pw)) = payload.data.get("password")
        {
            let existing_pw_row: Option<(Option<String>,)> = match sqlx::query_as(&format!(
                "SELECT password FROM {} WHERE id = $1::uuid",
                quote_ident(collection)
            ))
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            {
                Ok(row) => row,
                Err(e) => {
                    tx.rollback().await.ok();
                    return Err(e.into());
                }
            };

            let existing_pw_hash = existing_pw_row.and_then(|r| r.0);

            if existing_pw_hash.as_deref() != Some(plain_pw.as_str()) {
                let hashed_pw = match bcrypt::hash(plain_pw, bcrypt::DEFAULT_COST) {
                    Ok(hash) => hash,
                    Err(e) => {
                        tx.rollback().await.ok();
                        return Err(RepositoryError::OtherError(format!(
                            "Failed to hash password: {e}"
                        )));
                    }
                };

                payload
                    .data
                    .insert("password".to_string(), serde_json::Value::String(hashed_pw));
            }
        }

        let quoted_table = quote_ident(collection);
        let mut sql = format!("UPDATE {} SET ", quoted_table);
        let mut typed_values = Vec::with_capacity(payload.data.len());

        for (idx, (col_name, val)) in payload.data.iter().enumerate() {
            if idx > 0 {
                sql.push_str(", ");
            }
            sql.push_str(&quote_ident(col_name));
            sql.push_str(&format!(" = ${}", idx + 1));
            match coerce_field_value(&col.fields, col_name, val) {
                Ok(value) => typed_values.push(value),
                Err(e) => {
                    tx.rollback().await.ok();
                    return Err(e);
                }
            }
        }

        sql.push_str(&format!(
            ", updated = now() WHERE id = ${}",
            typed_values.len() + 1
        ));

        if let Some(compiled) = &rule_clause {
            sql.push_str(&format!(" AND ({})", compiled.sql_clause));
        }
        sql.push_str(" RETURNING *");

        let mut query = sqlx::query(&sql);
        for typed in &typed_values {
            query = bind_typed_value_to_query(query, typed);
        }

        query = if let Some(uuid) = id_uuid {
            query.bind(uuid)
        } else {
            query.bind(id.to_string())
        };

        if let Some(compiled) = rule_clause {
            for binding in compiled.bindings {
                query = query.bind(binding);
            }
        }

        let new_row = match query.fetch_optional(&mut *tx).await {
            Ok(Some(row)) => row,
            Ok(None) => {
                tx.rollback().await.ok();
                return Err(RepositoryError::NotFound(format!("record {id}")));
            }
            Err(e) => {
                tx.rollback().await.ok();
                return Err(e.into());
            }
        };
        let new_record = match Record::from_row(&new_row) {
            Ok(record) => record,
            Err(e) => {
                tx.rollback().await.ok();
                return Err(RepositoryError::QueryFailed {
                    message: "failed to decode updated record".to_string(),
                    source: Some(e.to_string()),
                });
            }
        };

        let old_json = row_as_json(&old_row);
        let new_json = row_as_json(&new_row);
        if let Err(err) = self
            .realtime
            .emit_tx(
                &mut tx,
                collection,
                Op::Update,
                Some(id),
                Some(&new_json),
                Some(&old_json),
                Origin::Api,
            )
            .await
        {
            tx.rollback().await.ok();
            return Err(err.into());
        }

        tx.commit().await?;

        // Clean up orphaned files only after the transaction has committed.
        if let Some(deleter) = &self.file_deleter {
            for key in files_to_delete {
                let _ = deleter.delete_file(&key).await;
            }
        }

        let mut updated_rec = new_record;
        self.enrich_file_fields(std::slice::from_mut(&mut updated_rec), &col)
            .await;
        Self::sanitize_record(&mut updated_rec, &col, &sql_context);
        Ok(updated_rec)
    }

    pub async fn delete_record(
        &self,
        collection: &str,
        id: &str,
        sql_context: &SqlContext,
    ) -> Result<bool, RepositoryError> {
        let col_repo = CollectionRepository::new(self.db.clone());

        let exist = col_repo.exists(collection).await;

        if !exist {
            return Err(RepositoryError::NotFound(collection.to_string()));
        }

        let col = col_repo.get_by_name(collection).await?;

        // Enforce delete_rule
        let rule_clause =
            Self::compile_rule(&col.delete_rule, sql_context, 1, &column_types_of(&col))?;

        let id_uuid = uuid::Uuid::parse_str(id).ok();

        let mut sql = format!("DELETE FROM {} WHERE id = $1", quote_ident(collection));
        let mut bindings = Vec::new();

        if let Some(compiled) = rule_clause {
            sql.push_str(&format!(" AND ({})", compiled.sql_clause));
            bindings = compiled.bindings;
        }
        sql.push_str(" RETURNING *");

        let mut tx = self.db.begin().await?;
        let mut query = if let Some(uuid) = id_uuid {
            sqlx::query(&sql).bind(uuid)
        } else {
            sqlx::query(&sql).bind(id.to_string())
        };

        for b in bindings {
            query = query.bind(b);
        }

        let deleted_row = match query.fetch_optional(&mut *tx).await {
            Ok(Some(row)) => row,
            Ok(None) => {
                tx.rollback().await.ok();
                return Err(RepositoryError::NotFound(format!("record {id}")));
            }
            Err(e) => {
                tx.rollback().await.ok();
                return Err(e.into());
            }
        };
        let deleted_record = match Record::from_row(&deleted_row) {
            Ok(record) => record,
            Err(e) => {
                tx.rollback().await.ok();
                return Err(RepositoryError::QueryFailed {
                    message: "failed to decode deleted record".to_string(),
                    source: Some(e.to_string()),
                });
            }
        };

        let deleted_json = row_as_json(&deleted_row);
        if let Err(err) = self
            .realtime
            .emit_tx(
                &mut tx,
                collection,
                Op::Delete,
                Some(id),
                Some(&deleted_json),
                Some(&deleted_json),
                Origin::Api,
            )
            .await
        {
            tx.rollback().await.ok();
            return Err(err.into());
        }

        tx.commit().await?;

        // Clean up associated files only after the transaction has committed.
        if let Some(deleter) = &self.file_deleter {
            let files_to_delete = Self::extract_file_keys(&col, &deleted_record.data);
            for key in files_to_delete {
                let _ = deleter.delete_file(&key).await;
            }
        }

        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repositories::collections::CollectionRepository;
    use crabbase_core::models::{
        Column, CreateCollectionRequest, CreateRecordRequest, DataTypes, UpdateRecordRequest,
    };
    use serde_json::{Value, map::Map};
    use sqlx::postgres::PgPoolOptions;

    async fn setup_pool(schema: &str) -> sqlx::Pool<sqlx::Postgres> {
        let db_url = std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://postgres:postgres@localhost:5432/crabbase".to_string());

        let init_pool = PgPoolOptions::new()
            .max_connections(1)
            .connect(&db_url)
            .await
            .unwrap();

        let schema_ident = format!("\"{}\"", schema);
        let _ = sqlx::query(&format!("DROP SCHEMA IF EXISTS {} CASCADE;", schema_ident))
            .execute(&init_pool)
            .await;

        sqlx::query(&format!("CREATE SCHEMA {};", schema_ident))
            .execute(&init_pool)
            .await
            .unwrap();

        init_pool.close().await;

        let mut options: sqlx::postgres::PgConnectOptions = db_url.parse().unwrap();
        options = options.options([("search_path", schema)]);

        let pool = PgPoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();

        sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
        // Remove seeded _collections row inserted by migrations to avoid deserialize errors in tests
        sqlx::query("DELETE FROM _collections;")
            .execute(&pool)
            .await
            .unwrap();
        pool
    }

    #[tokio::test]
    async fn test_create_record() {
        let pool = setup_pool("rec_create_record").await;
        let col_repo = CollectionRepository::new(pool.clone());
        let columns = vec![
            Column {
                name: "title".into(),
                data_type: DataTypes::PlainText,
                index: false,
                related_to: None,
                ..Default::default()
            },
            Column {
                name: "views".into(),
                data_type: DataTypes::Number,
                index: false,
                related_to: None,
                ..Default::default()
            },
        ];
        let create_col = CreateCollectionRequest {
            name: "articles".into(),
            columns: columns.clone(),
            collection_type: None,
            ..Default::default()
        };
        col_repo.create(create_col).await.unwrap();

        let repo = RecordsRepository::new(pool.clone());
        let mut data = Map::new();
        data.insert("title".to_string(), Value::String("hello".to_string()));
        data.insert("views".to_string(), Value::Number(1.into()));
        let create_req = CreateRecordRequest { data: data.clone() };
        let created = repo
            .create_record("articles".to_string(), create_req, SqlContext::admin())
            .await
            .unwrap();
        assert_eq!(
            created.data.get("title").and_then(|v| v.as_str()),
            Some("hello")
        );
    }

    #[tokio::test]
    async fn test_get_record() {
        let pool = setup_pool("rec_get_record").await;
        let col_repo = CollectionRepository::new(pool.clone());
        let columns = vec![Column {
            name: "title".into(),
            data_type: DataTypes::PlainText,
            index: false,
            related_to: None,
            ..Default::default()
        }];
        let create_col = CreateCollectionRequest {
            name: "items".into(),
            columns: columns.clone(),
            collection_type: None,
            ..Default::default()
        };
        col_repo.create(create_col).await.unwrap();

        let repo = RecordsRepository::new(pool.clone());
        let mut data = Map::new();
        data.insert("title".to_string(), Value::String("hello".to_string()));
        let create_req = CreateRecordRequest { data: data.clone() };
        let created = repo
            .create_record("items".to_string(), create_req, SqlContext::admin())
            .await
            .unwrap();

        let got = repo
            .get_record("items", &created.id.to_string(), None, &SqlContext::admin())
            .await
            .unwrap();
        assert_eq!(got.id, created.id);
    }

    #[tokio::test]
    async fn test_update_record() {
        let pool = setup_pool("rec_update_record").await;
        let col_repo = CollectionRepository::new(pool.clone());
        let columns = vec![Column {
            name: "title".into(),
            data_type: DataTypes::PlainText,
            index: false,
            related_to: None,
            ..Default::default()
        }];
        let create_col = CreateCollectionRequest {
            name: "items".into(),
            columns: columns.clone(),
            collection_type: None,
            ..Default::default()
        };
        col_repo.create(create_col).await.unwrap();

        let repo = RecordsRepository::new(pool.clone());
        let mut data = Map::new();
        data.insert("title".to_string(), Value::String("hello".to_string()));
        let create_req = CreateRecordRequest { data: data.clone() };
        let created = repo
            .create_record("items".to_string(), create_req, SqlContext::admin())
            .await
            .unwrap();

        let mut upd_map = Map::new();
        upd_map.insert("title".to_string(), Value::String("updated".to_string()));
        let upd = UpdateRecordRequest { data: upd_map };
        let updated = repo
            .update_record("items", &created.id.to_string(), upd, &SqlContext::admin())
            .await
            .unwrap();
        assert_eq!(
            updated.data.get("title").and_then(|v| v.as_str()),
            Some("updated")
        );
    }

    #[tokio::test]
    async fn test_update_record_password_hashing() {
        let pool = setup_pool("rec_update_pw_hash").await;
        let col_repo = CollectionRepository::new(pool.clone());
        let columns = vec![
            Column {
                name: "email".into(),
                data_type: DataTypes::Email,
                index: true,
                ..Default::default()
            },
            Column {
                name: "password".into(),
                data_type: DataTypes::PlainText,
                ..Default::default()
            },
            Column {
                name: "token_key".into(),
                data_type: DataTypes::PlainText,
                ..Default::default()
            },
        ];
        let create_col = CreateCollectionRequest {
            name: "users".into(),
            columns,
            collection_type: Some("auth".to_string()),
            ..Default::default()
        };
        col_repo.create(create_col).await.unwrap();

        let repo = RecordsRepository::new(pool.clone());
        let mut data = Map::new();
        data.insert(
            "email".to_string(),
            Value::String("test@crabbase.io".to_string()),
        );
        data.insert(
            "password".to_string(),
            Value::String("mysecretpw".to_string()),
        );
        let create_req = CreateRecordRequest { data };
        let created = repo
            .create_record("users".to_string(), create_req, SqlContext::admin())
            .await
            .unwrap();

        // Sensitive fields like password are stripped from the Record response, verify directly from DB
        let row = sqlx::query("SELECT password FROM users WHERE id = $1::uuid")
            .bind(&created.id)
            .fetch_one(&pool)
            .await
            .unwrap();
        let first_pw_hash: String = row.get("password");
        assert_ne!(first_pw_hash, "mysecretpw");
        assert!(bcrypt::verify("mysecretpw", &first_pw_hash).unwrap());

        // Now update the password
        let mut upd_map = Map::new();
        upd_map.insert(
            "password".to_string(),
            Value::String("newsecretpw".to_string()),
        );
        let upd = UpdateRecordRequest { data: upd_map };
        let _updated = repo
            .update_record("users", &created.id.to_string(), upd, &SqlContext::admin())
            .await
            .unwrap();

        let row = sqlx::query("SELECT password FROM users WHERE id = $1::uuid")
            .bind(&created.id)
            .fetch_one(&pool)
            .await
            .unwrap();
        let second_pw_hash: String = row.get("password");
        assert_ne!(second_pw_hash, "newsecretpw");
        assert_ne!(second_pw_hash, first_pw_hash);
        assert!(bcrypt::verify("newsecretpw", &second_pw_hash).unwrap());

        // Now perform an update with the same hash
        let mut upd_same_map = Map::new();
        upd_same_map.insert(
            "password".to_string(),
            Value::String(second_pw_hash.clone()),
        );
        let upd_same = UpdateRecordRequest { data: upd_same_map };
        let _updated_same = repo
            .update_record(
                "users",
                &created.id.to_string(),
                upd_same,
                &SqlContext::admin(),
            )
            .await
            .unwrap();

        let row = sqlx::query("SELECT password FROM users WHERE id = $1::uuid")
            .bind(&created.id)
            .fetch_one(&pool)
            .await
            .unwrap();
        let third_pw_hash: String = row.get("password");
        assert_eq!(third_pw_hash, second_pw_hash);
        assert!(bcrypt::verify("newsecretpw", &third_pw_hash).unwrap());
    }

    #[tokio::test]
    async fn test_list_records() {
        let pool = setup_pool("rec_list_records").await;
        let col_repo = CollectionRepository::new(pool.clone());
        let columns = vec![
            Column {
                name: "title".into(),
                data_type: DataTypes::PlainText,
                index: false,
                related_to: None,
                ..Default::default()
            },
            Column {
                name: "views".into(),
                data_type: DataTypes::Number,
                index: false,
                related_to: None,
                ..Default::default()
            },
        ];
        let create_col = CreateCollectionRequest {
            name: "blogs".into(),
            columns: columns.clone(),
            collection_type: None,
            ..Default::default()
        };
        col_repo.create(create_col).await.unwrap();

        col_repo
            .update(
                "blogs".to_string(),
                crabbase_core::models::UpdateCollectionRequest {
                    list_rule: Some("".to_string()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        let repo = RecordsRepository::new(pool.clone());
        for i in 0..3 {
            let mut data = Map::new();
            data.insert("title".to_string(), Value::String(format!("t{}", i)));
            data.insert("views".to_string(), Value::Number((i as i64).into()));
            let create_req = CreateRecordRequest { data };
            repo.create_record("blogs".to_string(), create_req, SqlContext::admin())
                .await
                .unwrap();
        }

        let listed = repo
            .list(
                "blogs",
                SqlContext::default(),
                PaginationParams {
                    page: Some(1),
                    per_page: Some(10),
                    filter: None,
                    sort: None,
                    expand: None,
                    fields: None,
                },
            )
            .await
            .unwrap();
        assert!(listed.items.len() >= 3);
    }

    #[tokio::test]
    async fn test_expand_invalid_target_view_rule_fails_closed() {
        let pool = setup_pool("rec_expand_invalid_rule").await;
        let col_repo = CollectionRepository::new(pool.clone());

        // Rules are validated on save now, so simulate a legacy/malformed rule
        // written directly to the database. Expand must not silently ignore it
        // and leak the related records.
        col_repo
            .create(CreateCollectionRequest {
                name: "authors".into(),
                columns: vec![Column {
                    name: "name".into(),
                    data_type: DataTypes::PlainText,
                    ..Default::default()
                }],
                collection_type: None,
                ..Default::default()
            })
            .await
            .unwrap();

        sqlx::query("UPDATE _collections SET view_rule = $1 WHERE name = 'authors'")
            .bind("name ==")
            .execute(&pool)
            .await
            .unwrap();

        col_repo
            .create(CreateCollectionRequest {
                name: "posts".into(),
                columns: vec![
                    Column {
                        name: "title".into(),
                        data_type: DataTypes::PlainText,
                        ..Default::default()
                    },
                    Column {
                        name: "author".into(),
                        data_type: DataTypes::Relation,
                        related_to: Some("authors".to_string()),
                        ..Default::default()
                    },
                ],
                collection_type: None,
                // Let non-admins list posts so the failure can only come from
                // expand.
                list_rule: Some(String::new()),
                ..Default::default()
            })
            .await
            .unwrap();

        let repo = RecordsRepository::new(pool.clone());

        let mut author_data = Map::new();
        author_data.insert("name".to_string(), Value::String("Ada".to_string()));
        let author = repo
            .create_record(
                "authors".to_string(),
                CreateRecordRequest { data: author_data },
                SqlContext::admin(),
            )
            .await
            .unwrap();

        let mut post_data = Map::new();
        post_data.insert("title".to_string(), Value::String("Hello".to_string()));
        post_data.insert("author".to_string(), Value::String(author.id.clone()));
        repo.create_record(
            "posts".to_string(),
            CreateRecordRequest { data: post_data },
            SqlContext::admin(),
        )
        .await
        .unwrap();

        let result = repo
            .list(
                "posts",
                SqlContext::default(),
                PaginationParams {
                    page: Some(1),
                    per_page: Some(10),
                    filter: None,
                    sort: None,
                    expand: Some("author".to_string()),
                    fields: None,
                },
            )
            .await;

        assert!(
            matches!(
                result,
                Err(crabbase_core::errors::RepositoryError::Validation { .. })
            ),
            "expand must fail closed when the target view_rule is malformed, got: {result:?}"
        );
    }

    #[tokio::test]
    async fn test_delete_record() {
        let pool = setup_pool("rec_delete_record").await;
        let col_repo = CollectionRepository::new(pool.clone());
        let columns = vec![Column {
            name: "title".into(),
            data_type: DataTypes::PlainText,
            index: false,
            related_to: None,
            ..Default::default()
        }];
        let create_col = CreateCollectionRequest {
            name: "trash".into(),
            columns: columns.clone(),
            collection_type: None,
            ..Default::default()
        };
        col_repo.create(create_col).await.unwrap();

        let repo = RecordsRepository::new(pool.clone());
        let mut data = Map::new();
        data.insert("title".to_string(), Value::String("bye".to_string()));
        let create_req = CreateRecordRequest { data };
        let created = repo
            .create_record("trash".to_string(), create_req, SqlContext::admin())
            .await
            .unwrap();

        let deleted = repo
            .delete_record("trash", &created.id.to_string(), &SqlContext::admin())
            .await
            .unwrap();
        assert!(deleted);

        let res = repo
            .get_record("trash", &created.id.to_string(), None, &SqlContext::admin())
            .await;
        assert!(matches!(
            res,
            Err(crabbase_core::errors::RepositoryError::NotFound(_))
        ));
    }
}
