use std::collections::HashMap;

use chrono::Utc;
use sqlx::{Pool, Postgres};
use uuid::Uuid;

use crabbase_core::{
    errors::RepositoryError,
    models::{
        Collection, CollectionListResponse, CollectionOptions, Column, CreateCollectionRequest,
        DataTypes, UpdateCollectionRequest,
    },
    outbox::RealtimeSink,
    rules::{
        compiler::{RulesSqlCompiler, SqlContext},
        parser::{RuleParser, tokenize},
    },
    utils::string_utils::{quote_ident, random_str},
};

/// Compiles an access rule with a synthetic request context so syntax errors
/// are rejected when the rule is saved, not when it is later used in a query.
fn validate_rule(
    name: &str,
    rule: &Option<String>,
    column_types: &HashMap<String, DataTypes>,
) -> Result<(), RepositoryError> {
    let Some(expr) = rule
        .as_deref()
        .map(str::trim)
        .filter(|expr| !expr.is_empty())
    else {
        return Ok(());
    };

    let mut parser = RuleParser::new(tokenize(expr));
    let ast = parser
        .parse()
        .map_err(|err| RepositoryError::RuleValidation {
            message: format!("invalid {name}: {err}"),
            field: Some(name.to_string()),
        })?;

    let mut compiler =
        RulesSqlCompiler::new(SqlContext::default()).with_column_types(column_types.clone());
    compiler
        .compile(&ast)
        .map_err(|err| RepositoryError::RuleValidation {
            message: format!("invalid {name}: {err}"),
            field: Some(name.to_string()),
        })?;

    Ok(())
}

fn rule_column_types(columns: &[Column]) -> HashMap<String, DataTypes> {
    columns
        .iter()
        .map(|column| (column.name.clone(), column.data_type.clone()))
        .collect()
}

#[derive(Debug, Clone)]
pub struct CollectionRepository {
    db: Pool<Postgres>,
    realtime: RealtimeSink,
}

impl CollectionRepository {
    pub fn new(db: Pool<Postgres>) -> Self {
        Self {
            db,
            realtime: RealtimeSink::disabled(),
        }
    }

    pub fn with_realtime(mut self, realtime: RealtimeSink) -> Self {
        self.realtime = realtime;
        self
    }

    pub async fn exists(&self, name: &str) -> bool {
        sqlx::query("SELECT name from _collections WHERE name = $1")
            .bind(name)
            .fetch_optional(&self.db)
            .await
            .map(|row| row.is_some())
            .unwrap_or(false)
    }

    pub async fn create(
        &self,
        collection: CreateCollectionRequest,
    ) -> Result<Collection, RepositoryError> {
        validate_identifier(&collection.name)?;
        validate_columns(&collection.columns)?;

        let column_types = rule_column_types(&collection.columns);
        validate_rule("list_rule", &collection.list_rule, &column_types)?;
        validate_rule("view_rule", &collection.view_rule, &column_types)?;
        validate_rule("create_rule", &collection.create_rule, &column_types)?;
        validate_rule("update_rule", &collection.update_rule, &column_types)?;
        validate_rule("delete_rule", &collection.delete_rule, &column_types)?;

        let required_cols_for_auth_col = vec![
            Column {
                name: "password".to_string(),
                data_type: DataTypes::PlainText,
                hidden: false,
                required: true,
                related_to: None,
                index: false,
                min: Some(8),
                max: Some(255),
                pattern: None,
                presentable: false,
                max_size: None,
                mime_types: None,
            },
            Column {
                name: "email".to_string(),
                data_type: DataTypes::Email,
                hidden: false,
                required: true,
                related_to: None,
                index: true,
                min: Some(3),
                max: Some(150),
                pattern: None,
                presentable: true,
                max_size: None,
                mime_types: None,
            },
            Column {
                name: "token_key".to_string(),
                data_type: DataTypes::PlainText,
                hidden: false,
                required: true,
                related_to: None,
                index: false,
                min: None,
                max: None,
                pattern: None,
                presentable: false,
                max_size: None,
                mime_types: None,
            },
            Column {
                name: "emailVisibility".to_string(),
                data_type: DataTypes::Bool,
                hidden: false,
                required: true,
                related_to: None,
                index: false,
                min: None,
                max: None,
                pattern: None,
                presentable: false,
                max_size: None,
                mime_types: None,
            },
            Column {
                name: "verified".to_string(),
                data_type: DataTypes::Bool,
                hidden: false,
                required: true,
                related_to: None,
                index: false,
                min: None,
                max: None,
                pattern: None,
                presentable: false,
                max_size: None,
                mime_types: None,
            },
        ];

        for col in &collection.columns {
            if col.data_type == DataTypes::Relation
                && let Some(ref target) = col.related_to
                && target != &collection.name
                && !self.exists(target).await
            {
                return Err(RepositoryError::OtherError(format!(
                    "related collection '{}' does not exist",
                    target
                )));
            }
        }

        let mut collection = collection;

        let col_type = collection
            .collection_type
            .clone()
            .unwrap_or_else(|| "base".to_string());

        // Inject the default auth collection columns
        if col_type == "auth" {
            for req_col in required_cols_for_auth_col {
                if !collection.columns.iter().any(|c| c.name == req_col.name) {
                    collection.columns.push(req_col);
                }
            }
        }

        let mut tx = self.db.begin().await?;

        let columns = collection
            .columns
            .iter()
            .map(|c| c.to_sql_definition())
            .collect::<Vec<String>>()
            .join(", ");

        let table_sql = format!(
            r#"
                CREATE TABLE IF NOT EXISTS "{}"
                (
                    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                    {},
                    created TIMESTAMPTZ NOT NULL DEFAULT now(),
                    updated TIMESTAMPTZ NOT NULL DEFAULT now()
                );
            "#,
            collection.name, columns
        );

        sqlx::query(&table_sql).execute(&mut *tx).await?;

        for c in collection.columns.iter().filter(|c| c.index) {
            let index_sql = format!(
                "CREATE INDEX IF NOT EXISTS idx_{0}_{1} ON \"{0}\" (\"{1}\");",
                collection.name, c.name
            );
            sqlx::query(&index_sql).execute(&mut *tx).await?;
        }

        let columns_json =
            serde_json::to_string(&collection.columns).expect("Failed to serialize columns");
        let indexs_json = serde_json::to_string(
            &collection
                .columns
                .iter()
                .filter(|c| c.index)
                .cloned()
                .collect::<Vec<_>>(),
        )
        .expect("Failed to serialize indexes");

        let auth_token = {
            let mut token = serde_json::Map::new();
            token.insert("secret".to_string(), random_str(None).into());
            token.insert("duration".to_string(), 432000.into());
            token
        };

        // The collection's `options` column uses the same shape as the seeded
        // `_superusers` entry: `{ "authToken": { "secret": ..., "duration": ... } }`.
        let options_json = serde_json::json!({
            "authToken": serde_json::Value::Object(auth_token.clone()),
        })
        .to_string();

        let col_id = Uuid::new_v4().to_string();

        let sql = r#"
            INSERT INTO _collections(id, system, name, type, fields, indexes, options, list_rule, view_rule, create_rule, update_rule, delete_rule)
            VALUES ($1, $2, $3, $4, $5::jsonb, $6::jsonb, $7::jsonb, $8, $9, $10, $11, $12)
        "#;

        sqlx::query(sql)
            .bind(&col_id)
            .bind(0)
            .bind(&collection.name)
            .bind(&col_type)
            .bind(&columns_json)
            .bind(&indexs_json)
            .bind(&options_json)
            .bind(&collection.list_rule)
            .bind(&collection.view_rule)
            .bind(&collection.create_rule)
            .bind(&collection.update_rule)
            .bind(&collection.delete_rule)
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;

        Ok(Collection {
            id: col_id,
            name: collection.name.clone(),
            system: collection.name.starts_with("_"),
            fields: collection.columns.clone(),
            indexes: collection
                .columns
                .iter()
                .filter(|c| c.index)
                .cloned()
                .collect(),
            options: CollectionOptions {
                auth_token: Some(auth_token),
            },
            created: Utc::now(),
            updated: Utc::now(),
            list_rule: collection.list_rule,
            view_rule: collection.view_rule,
            create_rule: collection.create_rule,
            update_rule: collection.update_rule,
            delete_rule: collection.delete_rule,
            collection_type: col_type,
        })
    }

    pub async fn get_by_name(&self, name: &str) -> Result<Collection, RepositoryError> {
        let sql = "SELECT * FROM _collections WHERE name = $1;";

        sqlx::query_as::<_, Collection>(sql)
            .bind(name)
            .fetch_one(&self.db)
            .await
            .map_err(|_| RepositoryError::NotFound(name.to_string()))
    }

    pub async fn get_by_id(&self, id: &str) -> Result<Collection, RepositoryError> {
        let sql = "SELECT * FROM _collections WHERE id = $1;";

        sqlx::query_as::<_, Collection>(sql)
            .bind(id)
            .fetch_one(&self.db)
            .await
            .map_err(|_| RepositoryError::NotFound(id.to_string()))
    }
    pub async fn list(
        &self,
        page: u64,
        per_page: u64,
    ) -> Result<CollectionListResponse, RepositoryError> {
        let q = r#"SELECT * FROM _collections LIMIT $1 OFFSET $2"#;

        let offset = (page - 1) * per_page;

        let result = sqlx::query_as::<_, Collection>(q)
            .bind(per_page as i64)
            .bind(offset as i64)
            .fetch_all(&self.db)
            .await?;

        let total_cols: i64 = sqlx::query_scalar("SELECT COUNT(id) FROM _collections;")
            .fetch_one(&self.db)
            .await?;

        Ok(CollectionListResponse {
            items: result,
            total: total_cols as u64,
            page,
            per_page,
        })
    }

    pub async fn update(
        &self,
        current_name: String,
        payload: UpdateCollectionRequest,
    ) -> Result<Collection, RepositoryError> {
        let mut tx = self.db.begin().await?;

        // Run the whole update in an inner block so every early return rolls
        // back explicitly instead of relying on a deferred drop rollback.
        let result: Result<String, RepositoryError> = async {
            let current = sqlx::query_as::<_, Collection>("SELECT * FROM _collections WHERE name = $1")
                .bind(&current_name)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or(RepositoryError::NotFound(
                    "Table does not exist".to_string(),
                ))?;

            ensure_not_system_collection(&current)?;

            let next_name = payload.name.unwrap_or_else(|| current.name.clone());
            validate_identifier(&next_name)?;

            let next_fields = payload.columns.unwrap_or_else(|| current.fields.clone());
            validate_columns(&next_fields)?;

            let next_list_rule = payload.list_rule.or(current.list_rule);
            let next_view_rule = payload.view_rule.or(current.view_rule);
            let next_create_rule = payload.create_rule.or(current.create_rule);
            let next_update_rule = payload.update_rule.or(current.update_rule);
            let next_delete_rule = payload.delete_rule.or(current.delete_rule);

            let column_types = rule_column_types(&next_fields);
            validate_rule("list_rule", &next_list_rule, &column_types)?;
            validate_rule("view_rule", &next_view_rule, &column_types)?;
            validate_rule("create_rule", &next_create_rule, &column_types)?;
            validate_rule("update_rule", &next_update_rule, &column_types)?;
            validate_rule("delete_rule", &next_delete_rule, &column_types)?;

            for col in &next_fields {
                if col.data_type == DataTypes::Relation
                    && let Some(ref target) = col.related_to
                    && target != &next_name
                    && !self.exists(target).await
                {
                    return Err(RepositoryError::OtherError(format!(
                        "related collection '{}' does not exist",
                        target
                    )));
                }
            }

            let next_indexes: Vec<Column> = next_fields.iter().filter(|c| c.index).cloned().collect();

            if current.name != next_name || current.fields != next_fields {
                migrate_collection_table(
                    &mut tx,
                    &current.name,
                    &next_name,
                    &current.fields,
                    &next_fields,
                )
                .await?;
            }

            let next_fields_json = serde_json::to_string(&next_fields)
                .map_err(|e| RepositoryError::OtherError(format!("unable to serialize fields: {e}")))?;
            let next_indexes_json = serde_json::to_string(&next_indexes).map_err(|e| {
                RepositoryError::OtherError(format!("unable to serialize indexes: {e}"))
            })?;

            sqlx::query(
                "UPDATE _collections SET name = $1, fields = $2::jsonb, indexes = $3::jsonb, list_rule = $4, view_rule = $5, create_rule = $6, update_rule = $7, delete_rule = $8, updated = now() WHERE id = $9",
            )
            .bind(&next_name)
            .bind(&next_fields_json)
            .bind(&next_indexes_json)
            .bind(next_list_rule)
            .bind(next_view_rule)
            .bind(next_create_rule)
            .bind(next_update_rule)
            .bind(next_delete_rule)
            .bind(&current.id)
            .execute(&mut *tx)
            .await?;
            Ok(next_name)
        }
        .await;

        match result {
            Ok(next_name) => {
                tx.commit().await?;
                self.get_by_name(&next_name).await
            }
            Err(err) => {
                let _ = tx.rollback().await;
                Err(err)
            }
        }
    }

    pub async fn delete(&self, name: String) -> Result<bool, RepositoryError> {
        let sql = "DELETE FROM _collections WHERE name = $1";

        // Begin a transaction and run all mutating queries within it using the same connection
        let mut tx = self.db.begin().await?;

        // Retrieve collection metadata before delete to check type
        let col = sqlx::query_as::<_, Collection>("SELECT * FROM _collections WHERE name = $1")
            .bind(&name)
            .fetch_optional(&mut *tx)
            .await?;

        if let Some(c) = &col {
            ensure_not_system_collection(c)?;
        }
        if name.starts_with('_') {
            return Err(RepositoryError::Forbidden(
                "cannot modify or delete system collection".to_string(),
            ));
        }

        // Execute the delete within the transaction
        let affected = sqlx::query(sql).bind(&name).execute(&mut *tx).await?;

        if affected.rows_affected() == 0 {
            // rollback and return not found
            tx.rollback().await.ok();
            return Err(RepositoryError::NotFound(name));
        }

        if let Some(c) = col {
            if c.collection_type == "view" {
                let drop_sql = format!("DROP VIEW IF EXISTS \"{}\"", name);
                sqlx::query(&drop_sql).execute(&mut *tx).await?;
            } else {
                let drop_sql = format!("DROP TABLE \"{}\"", name);
                sqlx::query(&drop_sql).execute(&mut *tx).await?;
            }
        }

        tx.commit().await?;

        Ok(true)
    }

    pub async fn truncate(&self, name: String) -> Result<bool, RepositoryError> {
        validate_identifier(&name)?;

        let collection = self.get_by_name(&name).await?;
        ensure_not_system_collection(&collection)?;

        let quoted_table = quote_ident(&name);

        let mut tx = self.db.begin().await?;
        sqlx::query(&format!("DELETE FROM {};", quoted_table))
            .execute(&mut *tx)
            .await?;

        // Synthetic resync marker instead of one DELETE event per row.
        if let Err(e) = self.realtime.resync(&mut *tx, &name).await {
            tx.rollback().await.ok();
            return Err(e.into());
        }

        tx.commit().await?;
        Ok(true)
    }

    /// Best-effort row count for destructive audit rows. Both tables and views
    /// support `count(*)`; a missing or broken object returns an error.
    pub async fn count_rows(&self, name: &str) -> Result<u64, RepositoryError> {
        validate_identifier(name)?;
        let quoted_table = quote_ident(name);
        let count: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {}", quoted_table))
            .fetch_one(&self.db)
            .await?;
        Ok(count.max(0) as u64)
    }
}

fn ensure_not_system_collection(collection: &Collection) -> Result<(), RepositoryError> {
    if collection.system || collection.name.starts_with('_') {
        return Err(RepositoryError::Forbidden(
            "cannot modify or delete system collection".to_string(),
        ));
    }
    Ok(())
}

fn validate_identifier(identifier: &str) -> Result<(), RepositoryError> {
    let mut chars = identifier.chars();
    let Some(first) = chars.next() else {
        return Err(RepositoryError::Validation {
            message: "identifier cannot be empty".to_string(),
            field: Some("some".to_string()),
        });
    };

    if !(first.is_ascii_alphabetic() || first == '_') {
        return Err(RepositoryError::Validation {
            message: format!("identifier '{identifier}' must start with a letter or underscore"),
            field: Some("name".to_string()),
        });
    }

    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(RepositoryError::Validation {
            message: format!(
                "identifier '{identifier}' can contain only letters, numbers, and underscores"
            ),
            field: Some("name".to_string()),
        });
    }

    Ok(())
}

fn validate_columns(columns: &[Column]) -> Result<(), RepositoryError> {
    if columns.is_empty() {
        return Err(RepositoryError::OtherError(
            "at least one column is required".to_string(),
        ));
    }

    let mut seen = std::collections::HashSet::new();

    for column in columns {
        validate_identifier(&column.name)?;

        if matches!(column.name.as_str(), "id" | "created" | "updated") {
            return Err(RepositoryError::OtherError(format!(
                "column '{}' is reserved",
                column.name
            )));
        }

        if !seen.insert(column.name.clone()) {
            return Err(RepositoryError::OtherError(format!(
                "duplicate column '{}'",
                column.name
            )));
        }

        if column.data_type == DataTypes::Relation {
            match &column.related_to {
                None => {
                    return Err(RepositoryError::OtherError(format!(
                        "relation column '{}' must specify a related collection",
                        column.name
                    )));
                }
                Some(target) if target.trim().is_empty() => {
                    return Err(RepositoryError::OtherError(format!(
                        "relation column '{}' must specify a related collection",
                        column.name
                    )));
                }
                _ => {}
            }
        }
    }

    Ok(())
}

async fn migrate_collection_table(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    current_name: &str,
    next_name: &str,
    current_fields: &[Column],
    next_fields: &[Column],
) -> Result<(), RepositoryError> {
    if current_name != next_name {
        let rename_sql = format!(
            "ALTER TABLE \"{}\" RENAME TO \"{}\"",
            current_name, next_name
        );

        sqlx::query(&rename_sql).execute(&mut **tx).await?;
    }

    let current_map: HashMap<&str, &Column> = current_fields
        .iter()
        .map(|c| (c.name.as_str(), c))
        .collect();

    let next_map: HashMap<&str, &Column> =
        next_fields.iter().map(|c| (c.name.as_str(), c)).collect();

    // Drop columns that are no longer presents in the updated schema

    for cur_col in current_fields {
        if !next_map.contains_key(cur_col.name.as_str()) {
            // Drop index if exist
            let drop_idx = format!(
                "DROP INDEX IF EXISTS \"idx_{}_{}\"",
                current_name, cur_col.name
            );

            sqlx::query(&drop_idx).execute(&mut **tx).await?;

            // Drop column
            let drop_col = format!(
                "ALTER TABLE \"{}\" DROP COLUMN \"{}\"",
                next_name, cur_col.name
            );

            sqlx::query(&drop_col).execute(&mut **tx).await?;
        }
    }

    for next_col in next_fields {
        match current_map.get(next_col.name.as_str()) {
            None => {
                // Column is new: Add it
                let add_col = format!(
                    "ALTER TABLE \"{}\" ADD COLUMN {}",
                    next_name,
                    next_col.to_sql_definition()
                );

                sqlx::query(&add_col).execute(&mut **tx).await?;

                // Create the index if enabled
                if next_col.index {
                    let create_idx = format!(
                        "CREATE INDEX IF NOT EXISTS \"idx_{}_{}\" ON \"{}\" (\"{}\")",
                        next_name, next_col.name, next_name, next_col.name
                    );

                    sqlx::query(&create_idx).execute(&mut **tx).await?;
                }
            }
            Some(current_col) => {
                // Check if data type or relation constraint changed
                let type_changed = current_col.data_type != next_col.data_type
                    || current_col.related_to != next_col.related_to
                    || current_col.is_multiple() != next_col.is_multiple();

                if type_changed {
                    // Drop old index
                    if current_col.index {
                        let drop_idx = format!(
                            "DROP INDEX IF EXISTS \"idx_{}_{}\"",
                            current_name, current_col.name
                        );

                        sqlx::query(&drop_idx).execute(&mut **tx).await?;
                    }

                    // Drop and recreate the column to handle the type mapping and FK ref cleanly
                    let drop_col = format!(
                        "ALTER TABLE \"{}\" DROP COLUMN \"{}\"",
                        next_name, next_col.name
                    );

                    sqlx::query(&drop_col).execute(&mut **tx).await?;

                    let add_col = format!(
                        "ALTER TABLE \"{}\" ADD COLUMN {}",
                        next_name,
                        next_col.to_sql_definition()
                    );

                    sqlx::query(&add_col).execute(&mut **tx).await?;

                    // Recreate index if needed
                    if next_col.index {
                        let create_idx = format!(
                            "CREATE INDEX IF NOT EXISTS \"idx_{}_{}\" ON \"{}\" (\"{}\")",
                            next_name, next_col.name, next_name, next_col.name
                        );

                        sqlx::query(&create_idx).execute(&mut **tx).await?;
                    }
                } else {
                    // Check if only index status changed
                    if current_col.index != next_col.index {
                        if next_col.index {
                            let create_idx = format!(
                                "CREATE INDEX IF NOT EXISTS \"idx_{}_{}\" ON \"{}\" (\"{}\")",
                                next_name, next_col.name, next_name, next_col.name
                            );
                            sqlx::query(&create_idx).execute(&mut **tx).await?;
                        } else {
                            let drop_idx = format!(
                                "DROP INDEX IF EXISTS \"idx_{}_{}\"",
                                current_name, next_col.name
                            );
                            sqlx::query(&drop_idx).execute(&mut **tx).await?;

                            let drop_idx_new = format!(
                                "DROP INDEX IF EXISTS \"idx_{}_{}\"",
                                next_name, next_col.name
                            );
                            sqlx::query(&drop_idx_new).execute(&mut **tx).await?;
                        }
                    }

                    // If table name changed but index remains active, recreate index with the new table name
                    if current_name != next_name && next_col.index {
                        let drop_idx = format!(
                            "DROP INDEX IF EXISTS \"idx_{}_{}\"",
                            current_name, next_col.name
                        );
                        sqlx::query(&drop_idx).execute(&mut **tx).await?;

                        let create_idx = format!(
                            "CREATE INDEX IF NOT EXISTS \"idx_{}_{}\" ON \"{}\" (\"{}\")",
                            next_name, next_col.name, next_name, next_col.name
                        );
                        sqlx::query(&create_idx).execute(&mut **tx).await?;
                    }
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crabbase_core::errors::RepositoryError;
    use crabbase_core::models::{
        Column, CreateCollectionRequest, DataTypes, UpdateCollectionRequest,
    };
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
        // Clean seeded collections (migrations insert a default 'users' entry) to keep tests deterministic
        sqlx::query("DELETE FROM _collections;")
            .execute(&pool)
            .await
            .unwrap();
        pool
    }

    #[tokio::test]
    async fn test_create_collection() {
        let pool = setup_pool("col_create_collection").await;
        let repo = CollectionRepository::new(pool.clone());

        let columns = vec![Column {
            name: "title".to_string(),
            data_type: DataTypes::PlainText,
            index: false,
            related_to: None,
            ..Default::default()
        }];

        let req = CreateCollectionRequest {
            name: "testcol".to_string(),
            columns: columns.clone(),
            collection_type: None,
            ..Default::default()
        };

        let created = repo.create(req).await.unwrap();
        assert_eq!(created.name, "testcol");
        assert_eq!(created.fields, columns);
    }

    #[tokio::test]
    async fn test_get_by_name() {
        let pool = setup_pool("col_get_by_name").await;
        let repo = CollectionRepository::new(pool.clone());

        let columns = vec![Column {
            name: "title".to_string(),
            data_type: DataTypes::PlainText,
            index: false,
            related_to: None,
            ..Default::default()
        }];

        let req = CreateCollectionRequest {
            name: "getcol".to_string(),
            columns: columns.clone(),
            collection_type: None,
            ..Default::default()
        };

        repo.create(req).await.unwrap();

        let fetched = repo.get_by_name("getcol").await.unwrap();
        assert_eq!(fetched.name, "getcol");
    }

    #[tokio::test]
    async fn test_list_collections() {
        let pool = setup_pool("col_list_collections").await;
        let repo = CollectionRepository::new(pool.clone());

        let columns = vec![Column {
            name: "title".to_string(),
            data_type: DataTypes::PlainText,
            index: false,
            related_to: None,
            ..Default::default()
        }];

        let req = CreateCollectionRequest {
            name: "listcol".to_string(),
            columns: columns.clone(),
            collection_type: None,
            ..Default::default()
        };

        repo.create(req).await.unwrap();

        let list = repo.list(1, 10).await.unwrap();
        assert!(list.items.iter().any(|c| c.name == "listcol"));
    }

    #[tokio::test]
    async fn test_update_collection_rename() {
        let pool = setup_pool("col_update_collection_rename").await;
        let repo = CollectionRepository::new(pool.clone());

        let columns = vec![Column {
            name: "title".to_string(),
            data_type: DataTypes::PlainText,
            index: false,
            related_to: None,
            ..Default::default()
        }];

        let req = CreateCollectionRequest {
            name: "oldname".to_string(),
            columns: columns.clone(),
            collection_type: None,
            ..Default::default()
        };

        repo.create(req).await.unwrap();

        let update_req = UpdateCollectionRequest {
            name: Some("newname".to_string()),
            columns: None,
            ..Default::default()
        };

        let updated = repo
            .update("oldname".to_string(), update_req)
            .await
            .unwrap();
        assert_eq!(updated.name, "newname");
    }

    #[tokio::test]
    async fn test_delete_collection() {
        let pool = setup_pool("col_delete_collection").await;
        let repo = CollectionRepository::new(pool.clone());

        let columns = vec![Column {
            name: "title".to_string(),
            data_type: DataTypes::PlainText,
            index: false,
            related_to: None,
            ..Default::default()
        }];

        let req = CreateCollectionRequest {
            name: "todelete".to_string(),
            columns: columns.clone(),
            collection_type: None,
            ..Default::default()
        };

        repo.create(req).await.unwrap();

        let deleted = repo.delete("todelete".to_string()).await.unwrap();
        assert!(deleted);

        let res = repo.get_by_name("todelete").await;
        assert!(matches!(res, Err(RepositoryError::NotFound(_))));
    }

    #[tokio::test]
    async fn test_create_with_various_data_types() {
        let pool = setup_pool("col_create_with_various_data_types").await;
        let repo = CollectionRepository::new(pool.clone());

        // Create the related collection first
        let related_columns = vec![Column {
            name: "title".to_string(),
            data_type: DataTypes::PlainText,
            index: false,
            related_to: None,
            ..Default::default()
        }];
        let req_related = CreateCollectionRequest {
            name: "other_table".to_string(),
            columns: related_columns,
            collection_type: None,
            ..Default::default()
        };
        repo.create(req_related).await.unwrap();

        let columns = vec![
            Column {
                name: "text_field".into(),
                data_type: DataTypes::PlainText,
                index: false,
                related_to: None,
                ..Default::default()
            },
            Column {
                name: "rich_field".into(),
                data_type: DataTypes::RichText,
                index: false,
                related_to: None,
                ..Default::default()
            },
            Column {
                name: "num_field".into(),
                data_type: DataTypes::Number,
                index: false,
                related_to: None,
                ..Default::default()
            },
            Column {
                name: "bool_field".into(),
                data_type: DataTypes::Bool,
                index: false,
                related_to: None,
                ..Default::default()
            },
            Column {
                name: "email_field".into(),
                data_type: DataTypes::Email,
                index: false,
                related_to: None,
                ..Default::default()
            },
            Column {
                name: "url_field".into(),
                data_type: DataTypes::Url,
                index: false,
                related_to: None,
                ..Default::default()
            },
            Column {
                name: "dt_field".into(),
                data_type: DataTypes::Datetime,
                index: false,
                related_to: None,
                ..Default::default()
            },
            Column {
                name: "autodt_field".into(),
                data_type: DataTypes::AutoDatetime("now".into()),
                index: false,
                related_to: None,
                ..Default::default()
            },
            Column {
                name: "file_field".into(),
                data_type: DataTypes::File,
                index: false,
                related_to: None,
                ..Default::default()
            },
            Column {
                name: "relation_field".into(),
                data_type: DataTypes::Relation,
                index: false,
                related_to: Some("other_table".into()),
                ..Default::default()
            },
            Column {
                name: "select_field".into(),
                data_type: DataTypes::Select,
                index: false,
                related_to: None,
                ..Default::default()
            },
            Column {
                name: "json_field".into(),
                data_type: DataTypes::Json,
                index: false,
                related_to: None,
                ..Default::default()
            },
            Column {
                name: "geo_field".into(),
                data_type: DataTypes::GeoPoint,
                index: false,
                related_to: None,
                ..Default::default()
            },
            // include an indexed column to ensure indexes are recorded
            Column {
                name: "indexed".into(),
                data_type: DataTypes::PlainText,
                index: true,
                related_to: None,
                ..Default::default()
            },
        ];

        let req = CreateCollectionRequest {
            name: "types_test".to_string(),
            columns: columns.clone(),
            collection_type: None,
            ..Default::default()
        };

        let created = repo.create(req).await.unwrap();
        // Ensure created fields match the input columns
        assert_eq!(created.fields, columns);

        // Ensure indexes captured correctly
        assert!(created.indexes.iter().any(|c| c.name == "indexed"));

        // Fetch from DB and ensure it deserializes correctly
        let fetched = repo.get_by_name("types_test").await.unwrap();
        assert_eq!(fetched.fields, columns);
    }

    #[tokio::test]
    async fn test_relation_type_creation() {
        let pool = setup_pool("col_relation_type_creation").await;
        let repo = CollectionRepository::new(pool.clone());

        // Create the related collection first
        let related_columns = vec![Column {
            name: "title".to_string(),
            data_type: DataTypes::PlainText,
            index: false,
            related_to: None,
            ..Default::default()
        }];
        let req_related = CreateCollectionRequest {
            name: "other_table".to_string(),
            columns: related_columns,
            collection_type: None,
            ..Default::default()
        };
        repo.create(req_related).await.unwrap();

        // Create the main collection with the relation column and a dummy column to avoid empty column SQL error
        let columns = vec![
            Column {
                name: "dummy".to_string(),
                data_type: DataTypes::PlainText,
                index: false,
                related_to: None,
                ..Default::default()
            },
            Column {
                name: "relation_field".to_string(),
                data_type: DataTypes::Relation,
                index: false,
                related_to: Some("other_table".to_string()),
                ..Default::default()
            },
        ];
        let req = CreateCollectionRequest {
            name: "my_table".to_string(),
            columns,
            collection_type: None,
            ..Default::default()
        };
        repo.create(req).await.unwrap();

        #[derive(sqlx::FromRow, Debug)]
        struct ForeignKeyInfo {
            table_name: String,
            column_name: String,
            referenced_table: String,
        }

        let fks: Vec<ForeignKeyInfo> = sqlx::query_as::<_, ForeignKeyInfo>(
            r#"
            SELECT
                kcu.table_name as table_name,
                kcu.column_name as column_name,
                ccu.table_name AS referenced_table
            FROM
                information_schema.table_constraints AS tc
                JOIN information_schema.key_column_usage AS kcu
                  ON tc.constraint_name = kcu.constraint_name
                JOIN information_schema.constraint_column_usage AS ccu
                  ON ccu.constraint_name = tc.constraint_name
            WHERE tc.constraint_type = 'FOREIGN KEY' AND tc.table_name = 'my_table'
            "#,
        )
        .fetch_all(&pool)
        .await
        .unwrap();

        // Verify that there is a foreign key pointing to "other_table"
        assert!(!fks.is_empty(), "No foreign keys found on my_table");
        let fk = &fks[0];
        assert_eq!(fk.referenced_table, "other_table");
        assert_eq!(fk.column_name, "relation_field");
    }

    #[tokio::test]
    async fn test_relation_validation() {
        let pool = setup_pool("col_relation_validation").await;
        let repo = CollectionRepository::new(pool.clone());

        // Test 1: relation column with None related_to
        let columns1 = vec![Column {
            name: "rel_field".to_string(),
            data_type: DataTypes::Relation,
            related_to: None,
            ..Default::default()
        }];
        let req1 = CreateCollectionRequest {
            name: "table1".to_string(),
            columns: columns1,
            collection_type: None,
            ..Default::default()
        };
        let err1 = repo.create(req1).await.unwrap_err();
        assert!(
            err1.to_string()
                .contains("must specify a related collection"),
            "Expected 'must specify a related collection' error, got: {}",
            err1
        );

        // Test 2: relation column with empty related_to
        let columns2 = vec![Column {
            name: "rel_field".to_string(),
            data_type: DataTypes::Relation,
            related_to: Some("  ".to_string()),
            ..Default::default()
        }];
        let req2 = CreateCollectionRequest {
            name: "table2".to_string(),
            columns: columns2,
            collection_type: None,
            ..Default::default()
        };
        let err2 = repo.create(req2).await.unwrap_err();
        assert!(
            err2.to_string()
                .contains("must specify a related collection"),
            "Expected 'must specify a related collection' error, got: {}",
            err2
        );

        // Test 3: relation column pointing to a non-existent table
        let columns3 = vec![Column {
            name: "rel_field".to_string(),
            data_type: DataTypes::Relation,
            related_to: Some("non_existent_table".to_string()),
            ..Default::default()
        }];
        let req3 = CreateCollectionRequest {
            name: "table3".to_string(),
            columns: columns3,
            collection_type: None,
            ..Default::default()
        };
        let err3 = repo.create(req3).await.unwrap_err();
        assert!(
            err3.to_string().contains("does not exist"),
            "Expected 'does not exist' error, got: {}",
            err3
        );
    }

    #[tokio::test]
    async fn test_update_collection_schema_changes() {
        let pool = setup_pool("col_update_collection_schema_changes").await;
        let repo = CollectionRepository::new(pool.clone());

        // 1. Create initial collection
        let columns = vec![
            Column {
                name: "title".to_string(),
                data_type: DataTypes::PlainText,
                index: false,
                related_to: None,
                ..Default::default()
            },
            Column {
                name: "count".to_string(),
                data_type: DataTypes::Number,
                index: true,
                related_to: None,
                ..Default::default()
            },
        ];

        let req = CreateCollectionRequest {
            name: "test_schema".to_string(),
            columns: columns.clone(),
            collection_type: None,
            ..Default::default()
        };

        repo.create(req).await.unwrap();

        // 2. Perform updates:
        // - Add a new column "is_active" (Bool, index=true)
        // - Delete the "count" column
        // - Change "title" to index=true (index status change)
        let updated_columns = vec![
            Column {
                name: "title".to_string(),
                data_type: DataTypes::PlainText,
                index: true,
                related_to: None,
                ..Default::default()
            },
            Column {
                name: "is_active".to_string(),
                data_type: DataTypes::Bool,
                index: true,
                related_to: None,
                ..Default::default()
            },
        ];

        let update_req = UpdateCollectionRequest {
            name: None,
            columns: Some(updated_columns.clone()),
            ..Default::default()
        };

        let updated = repo
            .update("test_schema".to_string(), update_req)
            .await
            .unwrap();

        assert_eq!(updated.fields, updated_columns);

        // Verify database columns using system catalog query
        #[derive(sqlx::FromRow, Debug)]
        struct ColumnInfo {
            column_name: String,
            data_type: String,
        }

        let db_cols: Vec<ColumnInfo> = sqlx::query_as::<_, ColumnInfo>(
            "SELECT column_name, data_type FROM information_schema.columns WHERE table_name = 'test_schema'"
        )
        .fetch_all(&pool)
        .await
        .unwrap();

        let col_names: Vec<String> = db_cols.iter().map(|c| c.column_name.clone()).collect();
        assert!(col_names.contains(&"id".to_string()));
        assert!(col_names.contains(&"title".to_string()));
        assert!(col_names.contains(&"is_active".to_string()));
        assert!(!col_names.contains(&"count".to_string()));

        // Verify index exists on test_schema.title and test_schema.is_active
        let indexes: Vec<String> = sqlx::query_scalar::<_, String>(
            "SELECT indexname FROM pg_indexes WHERE tablename = 'test_schema'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();

        assert!(
            indexes
                .iter()
                .any(|idx| idx.contains("idx_test_schema_title"))
        );
        assert!(
            indexes
                .iter()
                .any(|idx| idx.contains("idx_test_schema_is_active"))
        );
        assert!(
            !indexes
                .iter()
                .any(|idx| idx.contains("idx_test_schema_count"))
        );
    }

    #[tokio::test]
    async fn test_create_collection_rejects_invalid_rule() {
        let pool = setup_pool("col_create_invalid_rule").await;
        let repo = CollectionRepository::new(pool.clone());

        let req = CreateCollectionRequest {
            name: "bad_rule_col".to_string(),
            columns: vec![Column {
                name: "title".to_string(),
                data_type: DataTypes::PlainText,
                ..Default::default()
            }],
            list_rule: Some("title ==".to_string()),
            ..Default::default()
        };

        let err = repo.create(req).await.unwrap_err();
        match err {
            RepositoryError::RuleValidation { message, field } => {
                assert_eq!(field.as_deref(), Some("list_rule"));
                assert!(
                    message.contains("list_rule"),
                    "unexpected message: {message}"
                );
            }
            other => panic!("expected RuleValidation, got: {other}"),
        }

        // The invalid collection must not have been created.
        assert!(!repo.exists("bad_rule_col").await);
    }

    #[tokio::test]
    async fn test_update_collection_rejects_invalid_rule() {
        let pool = setup_pool("col_update_invalid_rule").await;
        let repo = CollectionRepository::new(pool.clone());

        repo.create(CreateCollectionRequest {
            name: "rules_col".to_string(),
            columns: vec![Column {
                name: "title".to_string(),
                data_type: DataTypes::PlainText,
                ..Default::default()
            }],
            ..Default::default()
        })
        .await
        .unwrap();

        let err = repo
            .update(
                "rules_col".to_string(),
                UpdateCollectionRequest {
                    view_rule: Some("title ~".to_string()),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();

        match err {
            RepositoryError::RuleValidation { message, field } => {
                assert_eq!(field.as_deref(), Some("view_rule"));
                assert!(
                    message.contains("view_rule"),
                    "unexpected message: {message}"
                );
            }
            other => panic!("expected RuleValidation, got: {other}"),
        }

        // The stored rule is unchanged.
        let stored = repo.get_by_name("rules_col").await.unwrap();
        assert!(stored.view_rule.is_none());
    }
}
