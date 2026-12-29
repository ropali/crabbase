use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Deserializer, Serialize, de::Error as DeError};
use serde_json::{Number, Value};
use sqlx::postgres::PgRow;
use sqlx::{Column as _, Row};
use uuid::Uuid;

pub type RecordData = serde_json::Map<String, Value>;
pub type OptionalData = serde_json::Map<String, Value>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub data: RecordData,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub expand: Option<serde_json::Map<String, Value>>,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
}

impl Record {
    pub fn from_row(row: &PgRow) -> Result<Self, sqlx::Error> {
        let mut data = RecordData::new();

        let id: String = if let Ok(id_str) = row.try_get::<String, _>("id") {
            id_str
        } else if let Ok(id_uuid) = row.try_get::<Uuid, _>("id") {
            id_uuid.to_string()
        } else {
            row.try_get::<Uuid, _>("id")?.to_string()
        };

        for c in row.columns() {
            let col = c.name();

            if matches!(col, "id" | "created" | "updated") {
                continue;
            }
            let value = Self::column_to_value(row, col);

            data.insert(col.to_string(), value);
        }

        Ok(Record {
            id,
            data,
            created: row.try_get("created")?,
            updated: row.try_get("updated")?,
            expand: None,
        })
    }

    pub fn column_to_value(row: &PgRow, col_name: &str) -> Value {
        if let Ok(v) = row.try_get::<i64, _>(col_name) {
            return Value::Number(Number::from(v));
        }
        if let Ok(v) = row.try_get::<f64, _>(col_name) {
            return serde_json::json!(v);
        }
        if let Ok(v) = row.try_get::<bool, _>(col_name) {
            return Value::Bool(v);
        }
        if let Ok(v) = row.try_get::<Uuid, _>(col_name) {
            return Value::String(v.to_string());
        }
        if let Ok(v) = row.try_get::<chrono::DateTime<chrono::Utc>, _>(col_name) {
            return Value::String(v.to_rfc3339());
        }
        if let Ok(v) = row.try_get::<chrono::NaiveDate, _>(col_name) {
            return Value::String(v.format("%Y-%m-%d").to_string());
        }
        if let Ok(v) = row.try_get::<serde_json::Value, _>(col_name) {
            return v;
        }
        if let Ok(v) = row.try_get::<String, _>(col_name) {
            return Value::String(v);
        }
        Value::Null
    }
}

#[derive(Debug, Serialize)]
pub struct RecordListResponse {
    pub items: Vec<Record>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
    #[serde(rename = "perPage")]
    pub per_page_camel: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CreateRecordRequest {
    pub data: RecordData,
}

#[derive(Debug, Deserialize)]
pub struct UpdateRecordRequest {
    pub data: RecordData,
}

#[derive(Debug, Deserialize)]
pub struct PaginationParams {
    pub page: Option<u64>,
    pub per_page: Option<u64>,
    pub filter: Option<String>,
    pub sort: Option<String>,
    pub expand: Option<String>,
    pub fields: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, sqlx::FromRow, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CollectionOptions {
    #[serde(alias = "auth_token")]
    pub auth_token: Option<OptionalData>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Collection {
    pub id: String,
    pub name: String,
    pub system: bool,

    #[serde[rename = "collection_type"]]
    pub collection_type: String,
    pub fields: Vec<Column>,
    pub indexes: Vec<Column>,
    // Rules
    pub list_rule: Option<String>,
    pub view_rule: Option<String>,
    pub create_rule: Option<String>,
    pub update_rule: Option<String>,
    pub delete_rule: Option<String>,
    pub options: CollectionOptions,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
}

impl<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> for Collection {
    fn from_row(row: &'r sqlx::postgres::PgRow) -> Result<Self, sqlx::Error> {
        let system_int: i32 = row.try_get("system")?;
        let fields: sqlx::types::Json<Vec<Column>> = row.try_get("fields")?;
        let indexes: sqlx::types::Json<Vec<Column>> = row.try_get("indexes")?;
        let options: sqlx::types::Json<CollectionOptions> = row.try_get("options")?;

        Ok(Collection {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            system: system_int != 0,
            fields: fields.0,
            indexes: indexes.0,
            list_rule: row.try_get("list_rule")?,
            view_rule: row.try_get("view_rule")?,
            create_rule: row.try_get("create_rule")?,
            update_rule: row.try_get("update_rule")?,
            delete_rule: row.try_get("delete_rule")?,
            options: options.0,
            created: row.try_get("created")?,
            updated: row.try_get("updated")?,
            collection_type: row.try_get("type")?,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct CollectionListResponse {
    pub items: Vec<Collection>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub enum DataTypes {
    #[default]
    PlainText,
    RichText,
    Number,
    Bool,
    Email,
    Url,
    Date,
    Datetime,
    AutoDatetime(String),
    File,
    Relation,
    Select,
    Json,
    GeoPoint,
}

impl DataTypes {
    pub fn to_db_type(&self) -> String {
        match self {
            Self::PlainText
            | Self::RichText
            | Self::Email
            | Self::Url
            | Self::File
            | Self::Select
            | Self::Json
            | Self::GeoPoint => "TEXT".to_owned(), // TODO: Handle the Geo point data type properly
            Self::Datetime | Self::AutoDatetime(_) => "TIMESTAMPTZ".to_owned(),
            Self::Date => "DATE".to_owned(),
            DataTypes::Number => "BIGINT".to_owned(),
            DataTypes::Bool => "BOOLEAN".to_owned(),
            DataTypes::Relation => "UUID".to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RelationType {
    OneToOne,
    OneToMany,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, Default, PartialEq)]
pub struct Column {
    pub name: String,
    #[serde(deserialize_with = "deserialize_data_type", alias = "type")]
    pub data_type: DataTypes,
    #[serde(default)]
    pub index: bool,

    #[serde(default)]
    pub hidden: bool,

    #[serde(default)]
    pub required: bool,

    #[serde(default)]
    pub presentable: bool,

    #[serde(default)]
    pub min: Option<usize>,

    #[serde(default)]
    pub max: Option<usize>,

    #[serde(default)]
    pub pattern: Option<String>,

    #[serde(default)]
    pub related_to: Option<String>,

    #[serde(default)]
    pub max_size: Option<usize>,

    #[serde(default)]
    pub mime_types: Option<Vec<String>>,
}

impl Column {
    /// File and Relation columns store a single value unless their `min`/`max`
    /// constraints describe a range above one. `max: 1` (or no min/max) means
    /// a single value; `max > 1` or `min > 1` means an array.
    pub fn is_multiple(&self) -> bool {
        let above_one = |v: Option<usize>| v.map(|n| n > 1).unwrap_or(false);
        above_one(self.min) || above_one(self.max)
    }

    /// Enforces `min`/`max` as item-count bounds (File and Relation columns).
    fn check_count(&self, count: usize) -> Result<(), String> {
        if let Some(min) = self.min
            && count < min
        {
            return Err(format!(
                "field '{}' must contain at least {} item(s)",
                self.name, min
            ));
        }
        if let Some(max) = self.max
            && count > max
        {
            return Err(format!(
                "field '{}' must not contain more than {} item(s)",
                self.name, max
            ));
        }
        Ok(())
    }

    pub fn to_sql_definition(&self) -> String {
        match &self.data_type {
            DataTypes::Relation | DataTypes::File => {
                if self.is_multiple() {
                    format!("\"{}\" JSONB DEFAULT '[]'::jsonb", self.name)
                } else if self.data_type == DataTypes::File {
                    format!("\"{}\" TEXT", self.name)
                } else {
                    let target = self.related_to.as_deref().unwrap_or("unknown");
                    format!("\"{}\" UUID REFERENCES \"{}\"(\"id\")", self.name, target)
                }
            }
            DataTypes::AutoDatetime(action) if action == "now" => {
                format!("\"{}\" TIMESTAMPTZ DEFAULT now()", self.name)
            }
            _ => format!("\"{}\" {}", self.name, self.data_type.to_db_type()),
        }
    }

    pub fn relation_type(&self) -> Option<RelationType> {
        if self.data_type == DataTypes::Relation {
            Some(if self.is_multiple() {
                RelationType::OneToMany
            } else {
                RelationType::OneToOne
            })
        } else {
            None
        }
    }
}

fn deserialize_data_type<'de, D>(deserializer: D) -> Result<DataTypes, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;

    // First, accept the current enum representation.
    if let Ok(data_type) = serde_json::from_value::<DataTypes>(value.clone()) {
        return Ok(data_type);
    }

    // Backward compatibility: accept legacy/cased strings in stored JSON.
    if let Some(raw) = value.as_str() {
        return match raw.to_ascii_uppercase().as_str() {
            "TEXT" | "PLAINTEXT" => Ok(DataTypes::PlainText),
            "RICHTEXT" | "EDITOR" => Ok(DataTypes::RichText),
            "INTEGER" | "INT" | "NUMBER" => Ok(DataTypes::Number),
            "BOOLEAN" | "BOOL" => Ok(DataTypes::Bool),
            "DATE" => Ok(DataTypes::Date),
            "DATETIME" => Ok(DataTypes::Datetime),
            "AUTODATE" | "AUTODATETIME" => Ok(DataTypes::AutoDatetime("now".to_string())),
            "EMAIL" => Ok(DataTypes::Email),
            "URL" => Ok(DataTypes::Url),
            "FILE" => Ok(DataTypes::File),
            "RELATION" => Ok(DataTypes::Relation),
            "SELECT" => Ok(DataTypes::Select),
            "JSON" => Ok(DataTypes::Json),
            "GEOPOINT" => Ok(DataTypes::GeoPoint),
            other => Err(D::Error::custom(format!(
                "unsupported data_type string: {other}"
            ))),
        };
    }

    Err(D::Error::custom("invalid data_type format"))
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CreateCollectionRequest {
    pub name: String,
    #[serde(default)]
    pub collection_type: Option<String>,
    pub columns: Vec<Column>,
    #[serde(default)]
    pub list_rule: Option<String>,
    #[serde(default)]
    pub view_rule: Option<String>,
    #[serde(default)]
    pub create_rule: Option<String>,
    #[serde(default)]
    pub update_rule: Option<String>,
    #[serde(default)]
    pub delete_rule: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UpdateCollectionRequest {
    pub name: Option<String>,
    pub columns: Option<Vec<Column>>,
    #[serde(default)]
    pub list_rule: Option<String>,
    #[serde(default)]
    pub view_rule: Option<String>,
    #[serde(default)]
    pub create_rule: Option<String>,
    #[serde(default)]
    pub update_rule: Option<String>,
    #[serde(default)]
    pub delete_rule: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypedValue {
    Text(String),
    NumberInt(i64),
    NumberFloat(f64),
    Bool(bool),
    Date(NaiveDate),
    Datetime(DateTime<Utc>),
    Uuid(Uuid),
    Json(Value),
    Null(DataTypes),
}

impl Column {
    /// Coerces an incoming client JSON Value into a validated, typed domain value
    /// according to this column's data type definition and constraints.
    pub fn coerce_value(&self, val: &Value) -> Result<TypedValue, String> {
        if val.is_null() {
            if self.required {
                return Err(format!("field '{}' is required", self.name));
            }
            return Ok(TypedValue::Null(self.data_type.clone()));
        }

        // A blank value for an optional URL/email/geopoint means "not set".
        // The admin UI and many API clients send "" for untouched optional
        // inputs, so validating it would reject otherwise valid create and
        // update requests (e.g. a record with an empty `cover_image`).
        if !self.required
            && matches!(
                &self.data_type,
                DataTypes::Url | DataTypes::Email | DataTypes::GeoPoint
            )
            && let Value::String(s) = val
            && s.trim().is_empty()
        {
            return Ok(TypedValue::Null(self.data_type.clone()));
        }

        match &self.data_type {
            DataTypes::PlainText | DataTypes::RichText | DataTypes::Select => {
                let s = match val {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                if let Some(min) = self.min
                    && s.chars().count() < min
                {
                    return Err(format!(
                        "field '{}' must be at least {} characters",
                        self.name, min
                    ));
                }
                if let Some(max) = self.max
                    && s.chars().count() > max
                {
                    return Err(format!(
                        "field '{}' must not exceed {} characters",
                        self.name, max
                    ));
                }
                if let Some(ref pat) = self.pattern
                    && let Ok(re) = regex::Regex::new(pat)
                    && !re.is_match(&s)
                {
                    return Err(format!(
                        "field '{}' does not match pattern {}",
                        self.name, pat
                    ));
                }
                Ok(TypedValue::Text(s))
            }

            DataTypes::File => {
                if self.is_multiple() {
                    match val {
                        Value::Array(arr) => {
                            self.check_count(arr.len())?;
                            for item in arr {
                                let s = item.as_str().ok_or_else(|| {
                                    format!(
                                        "field '{}' array elements must be file key or id strings",
                                        self.name
                                    )
                                })?;
                                if s.trim().is_empty() {
                                    return Err(format!(
                                        "field '{}' contains an empty file reference",
                                        self.name
                                    ));
                                }
                            }
                            Ok(TypedValue::Json(val.clone()))
                        }
                        _ => Err(format!(
                            "field '{}' must be an array of file keys or ids",
                            self.name
                        )),
                    }
                } else {
                    match val {
                        Value::String(s) => {
                            if s.trim().is_empty() {
                                return Err(format!(
                                    "field '{}' must not be an empty file reference",
                                    self.name
                                ));
                            }
                            Ok(TypedValue::Text(s.clone()))
                        }
                        _ => Err(format!(
                            "field '{}' must be a file key or id string",
                            self.name
                        )),
                    }
                }
            }

            DataTypes::Email => {
                let s = val
                    .as_str()
                    .ok_or_else(|| format!("field '{}' must be a string", self.name))?;
                if !s.contains('@') || !s.contains('.') {
                    return Err(format!(
                        "field '{}' must be a valid email address",
                        self.name
                    ));
                }
                Ok(TypedValue::Text(s.to_string()))
            }

            DataTypes::Url => {
                let s = val
                    .as_str()
                    .ok_or_else(|| format!("field '{}' must be a string", self.name))?;
                if !s.starts_with("http://") && !s.starts_with("https://") {
                    return Err(format!(
                        "field '{}' must be a valid URL starting with http:// or https://",
                        self.name
                    ));
                }
                Ok(TypedValue::Text(s.to_string()))
            }

            DataTypes::Number => {
                let (typed, num_val) = match val {
                    Value::Number(n) => {
                        if let Some(i) = n.as_i64() {
                            (TypedValue::NumberInt(i), i as f64)
                        } else if let Some(f) = n.as_f64() {
                            (TypedValue::NumberFloat(f), f)
                        } else {
                            return Err(format!(
                                "field '{}' contains an invalid number",
                                self.name
                            ));
                        }
                    }
                    Value::String(s) => {
                        if let Ok(i) = s.parse::<i64>() {
                            (TypedValue::NumberInt(i), i as f64)
                        } else if let Ok(f) = s.parse::<f64>() {
                            (TypedValue::NumberFloat(f), f)
                        } else {
                            return Err(format!(
                                "field '{}' cannot be parsed as a number",
                                self.name
                            ));
                        }
                    }
                    _ => return Err(format!("field '{}' must be a numeric value", self.name)),
                };

                if let Some(min) = self.min
                    && num_val < min as f64
                {
                    return Err(format!("field '{}' must be at least {}", self.name, min));
                }
                if let Some(max) = self.max
                    && num_val > max as f64
                {
                    return Err(format!("field '{}' must not exceed {}", self.name, max));
                }

                Ok(typed)
            }

            DataTypes::Bool => match val {
                Value::Bool(b) => Ok(TypedValue::Bool(*b)),
                Value::String(s) => match s.to_lowercase().as_str() {
                    "true" | "1" => Ok(TypedValue::Bool(true)),
                    "false" | "0" => Ok(TypedValue::Bool(false)),
                    _ => Err(format!("field '{}' must be a boolean", self.name)),
                },
                Value::Number(n) => Ok(TypedValue::Bool(n.as_i64().unwrap_or(0) != 0)),
                _ => Err(format!("field '{}' must be a boolean", self.name)),
            },

            DataTypes::Date => match val {
                Value::String(s) => NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d")
                    .map(TypedValue::Date)
                    .map_err(|_| {
                        format!(
                            "field '{}' must be a valid date in YYYY-MM-DD format",
                            self.name
                        )
                    }),
                _ => Err(format!("field '{}' must be a date string", self.name)),
            },

            DataTypes::Datetime | DataTypes::AutoDatetime(_) => match val {
                Value::String(s) => DateTime::parse_from_rfc3339(s)
                    .map(|dt| TypedValue::Datetime(dt.with_timezone(&Utc)))
                    .or_else(|_| {
                        chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
                            .map(|naive| TypedValue::Datetime(naive.and_utc()))
                    })
                    .map_err(|_| {
                        format!("field '{}' must be a valid RFC 3339 datetime", self.name)
                    }),
                _ => Err(format!("field '{}' must be a datetime string", self.name)),
            },

            DataTypes::Relation => {
                if self.is_multiple() {
                    match val {
                        Value::Array(arr) => {
                            self.check_count(arr.len())?;
                            for item in arr {
                                let s = item.as_str().ok_or_else(|| {
                                    format!(
                                        "field '{}' array elements must be UUID strings",
                                        self.name
                                    )
                                })?;

                                Uuid::parse_str(s).map_err(|_| {
                                    format!("field '{}' contains invalid UUID: {}", self.name, s)
                                })?;
                            }
                            Ok(TypedValue::Json(val.clone()))
                        }
                        _ => Err(format!(
                            "field '{}' must be array of relation UUIDs",
                            self.name
                        )),
                    }
                } else {
                    match val {
                        Value::String(s) => Uuid::parse_str(s)
                            .map(TypedValue::Uuid)
                            .map_err(|_| format!("field '{}' must be a valid UUID", self.name)),
                        _ => Err(format!(
                            "field '{}' must be a valid relation UUID",
                            self.name
                        )),
                    }
                }
            }

            DataTypes::Json => Ok(TypedValue::Json(val.clone())),

            DataTypes::GeoPoint => match val {
                Value::String(s) => crate::geo::GeoPoint::parse(s)
                    .map(|point| TypedValue::Text(point.to_string()))
                    .map_err(|reason| {
                        format!(
                            "field '{}' must be a geopoint formatted as 'latitude,longitude' within -90..90 and -180..180 ({reason})",
                            self.name
                        )
                    }),
                _ => Err(format!("field '{}' must be a geopoint string", self.name)),
            },
        }
    }

    /// Validates an incoming file's name, content type and size against this
    /// column's `pattern`, `max_size` and `mime_types` constraints. The
    /// `pattern` regex is matched against the original file name, so it can be
    /// used to restrict extensions (e.g. `\.(png|jpe?g)$`). No-op for
    /// non-file columns.
    pub fn validate_file_upload(
        &self,
        file_name: &str,
        content_type: &str,
        size_bytes: usize,
    ) -> Result<(), String> {
        if self.data_type != DataTypes::File {
            return Ok(());
        }

        if let Some(ref pat) = self.pattern {
            let matched = regex::Regex::new(pat)
                .map(|re| re.is_match(file_name))
                .unwrap_or(true);
            if !matched {
                return Err(format!(
                    "file in field '{}' has a name that does not match pattern {}",
                    self.name, pat
                ));
            }
        }

        if let Some(max) = self.max_size
            && size_bytes > max
        {
            return Err(format!(
                "file in field '{}' exceeds maximum allowed size of {} bytes",
                self.name, max
            ));
        }

        if let Some(ref allowed) = self.mime_types {
            let matched = allowed.iter().any(|pattern| {
                if pattern == "*" || pattern == "*/*" {
                    true
                } else if let Some(prefix) = pattern.strip_suffix('*') {
                    content_type.starts_with(prefix)
                } else {
                    pattern.eq_ignore_ascii_case(content_type)
                }
            });

            if !matched {
                return Err(format!(
                    "file in field '{}' has unsupported MIME type '{}'. Allowed: {:?}",
                    self.name, content_type, allowed
                ));
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── DataTypes::to_db_type ─────────────────────────────────────────────────

    #[test]
    fn test_data_type_to_db_type_text_variants() {
        assert_eq!(DataTypes::PlainText.to_db_type(), "TEXT");
        assert_eq!(DataTypes::RichText.to_db_type(), "TEXT");
        assert_eq!(DataTypes::Email.to_db_type(), "TEXT");
        assert_eq!(DataTypes::Url.to_db_type(), "TEXT");
        assert_eq!(DataTypes::File.to_db_type(), "TEXT");
        assert_eq!(DataTypes::Select.to_db_type(), "TEXT");
        assert_eq!(DataTypes::Json.to_db_type(), "TEXT");
        assert_eq!(DataTypes::GeoPoint.to_db_type(), "TEXT");
    }

    #[test]
    fn test_data_type_to_db_type_number() {
        assert_eq!(DataTypes::Number.to_db_type(), "BIGINT");
    }

    #[test]
    fn test_data_type_to_db_type_bool() {
        assert_eq!(DataTypes::Bool.to_db_type(), "BOOLEAN");
    }

    #[test]
    fn test_data_type_to_db_type_datetime() {
        assert_eq!(DataTypes::Datetime.to_db_type(), "TIMESTAMPTZ");
        assert_eq!(
            DataTypes::AutoDatetime("now".to_string()).to_db_type(),
            "TIMESTAMPTZ"
        );
    }

    #[test]
    fn test_data_type_to_db_type_relation() {
        assert_eq!(DataTypes::Relation.to_db_type(), "UUID");
    }

    // ── Column::to_sql_definition ─────────────────────────────────────────────

    #[test]
    fn test_column_sql_definition_plain_text() {
        let col = Column {
            name: "title".to_string(),
            data_type: DataTypes::PlainText,
            ..Default::default()
        };
        assert_eq!(col.to_sql_definition(), "\"title\" TEXT");
    }

    #[test]
    fn test_column_sql_definition_number() {
        let col = Column {
            name: "count".to_string(),
            data_type: DataTypes::Number,
            ..Default::default()
        };
        assert_eq!(col.to_sql_definition(), "\"count\" BIGINT");
    }

    #[test]
    fn test_column_sql_definition_bool() {
        let col = Column {
            name: "active".to_string(),
            data_type: DataTypes::Bool,
            ..Default::default()
        };
        assert_eq!(col.to_sql_definition(), "\"active\" BOOLEAN");
    }

    #[test]
    fn test_column_sql_definition_relation_with_target() {
        let col = Column {
            name: "user_id".to_string(),
            data_type: DataTypes::Relation,
            related_to: Some("users".to_string()),
            ..Default::default()
        };
        let sql = col.to_sql_definition();
        assert!(sql.contains("\"user_id\" UUID REFERENCES"));
        assert!(sql.contains("\"users\""));
    }

    #[test]
    fn test_column_sql_definition_relation_without_target_uses_unknown() {
        let col = Column {
            name: "ref_id".to_string(),
            data_type: DataTypes::Relation,
            related_to: None,
            ..Default::default()
        };
        let sql = col.to_sql_definition();
        assert!(sql.contains("unknown"));
    }

    #[test]
    fn test_column_sql_definition_relation_multiple() {
        let col = Column {
            name: "tags".to_string(),
            data_type: DataTypes::Relation,
            max: Some(5),
            ..Default::default()
        };
        let sql = col.to_sql_definition();
        assert_eq!(sql, "\"tags\" JSONB DEFAULT '[]'::jsonb");
    }

    #[test]
    fn test_column_sql_definition_file_single() {
        let col = Column {
            name: "attachment".to_string(),
            data_type: DataTypes::File,
            ..Default::default()
        };
        assert_eq!(col.to_sql_definition(), "\"attachment\" TEXT");
    }

    #[test]
    fn test_column_sql_definition_file_multiple() {
        let col = Column {
            name: "photos".to_string(),
            data_type: DataTypes::File,
            max: Some(10),
            ..Default::default()
        };
        assert_eq!(
            col.to_sql_definition(),
            "\"photos\" JSONB DEFAULT '[]'::jsonb"
        );
    }

    #[test]
    fn test_column_relation_type() {
        let col_single = Column {
            name: "author_id".to_string(),
            data_type: DataTypes::Relation,
            max: Some(1),
            ..Default::default()
        };
        assert_eq!(col_single.relation_type(), Some(RelationType::OneToOne));

        let col_multi = Column {
            name: "tag_ids".to_string(),
            data_type: DataTypes::Relation,
            min: Some(2),
            ..Default::default()
        };
        assert_eq!(col_multi.relation_type(), Some(RelationType::OneToMany));

        let col_other = Column {
            name: "title".to_string(),
            data_type: DataTypes::PlainText,
            ..Default::default()
        };
        assert_eq!(col_other.relation_type(), None);
    }

    #[test]
    fn test_column_sql_definition_auto_datetime_now() {
        let col = Column {
            name: "created_at".to_string(),
            data_type: DataTypes::AutoDatetime("now".to_string()),
            ..Default::default()
        };
        let sql = col.to_sql_definition();
        assert!(sql.contains("TIMESTAMPTZ DEFAULT now()"));
    }

    #[test]
    fn test_column_sql_definition_auto_datetime_non_now_falls_through() {
        // Non-"now" action should fall through to the plain type mapping (TIMESTAMPTZ)
        let col = Column {
            name: "ts".to_string(),
            data_type: DataTypes::AutoDatetime("custom".to_string()),
            ..Default::default()
        };
        let sql = col.to_sql_definition();
        assert_eq!(sql, "\"ts\" TIMESTAMPTZ");
    }

    // ── Deserialization backward-compat ────────────────────────────────────────

    #[test]
    fn test_deserialize_autodate_string() {
        let json_data = r#"{"name": "created", "type": "autodate"}"#;
        let col: Column = serde_json::from_str(json_data).unwrap();
        assert_eq!(col.data_type, DataTypes::AutoDatetime("now".to_string()));

        let json_data_caps = r#"{"name": "created", "type": "AUTODATE"}"#;
        let col_caps: Column = serde_json::from_str(json_data_caps).unwrap();
        assert_eq!(
            col_caps.data_type,
            DataTypes::AutoDatetime("now".to_string())
        );

        let json_data_autodatetime = r#"{"name": "created", "type": "autodatetime"}"#;
        let col_adt: Column = serde_json::from_str(json_data_autodatetime).unwrap();
        assert_eq!(
            col_adt.data_type,
            DataTypes::AutoDatetime("now".to_string())
        );
    }

    #[test]
    fn test_deserialize_all_legacy_type_strings() {
        let cases = vec![
            (r#"{"name":"c","type":"TEXT"}"#, DataTypes::PlainText),
            (r#"{"name":"c","type":"PLAINTEXT"}"#, DataTypes::PlainText),
            (r#"{"name":"c","type":"RICHTEXT"}"#, DataTypes::RichText),
            (r#"{"name":"c","type":"EDITOR"}"#, DataTypes::RichText),
            (r#"{"name":"c","type":"INTEGER"}"#, DataTypes::Number),
            (r#"{"name":"c","type":"NUMBER"}"#, DataTypes::Number),
            (r#"{"name":"c","type":"BOOLEAN"}"#, DataTypes::Bool),
            (r#"{"name":"c","type":"BOOL"}"#, DataTypes::Bool),
            (r#"{"name":"c","type":"DATE"}"#, DataTypes::Date),
            (r#"{"name":"c","type":"DATETIME"}"#, DataTypes::Datetime),
            (r#"{"name":"c","type":"EMAIL"}"#, DataTypes::Email),
            (r#"{"name":"c","type":"URL"}"#, DataTypes::Url),
            (r#"{"name":"c","type":"FILE"}"#, DataTypes::File),
            (r#"{"name":"c","type":"RELATION"}"#, DataTypes::Relation),
            (r#"{"name":"c","type":"SELECT"}"#, DataTypes::Select),
            (r#"{"name":"c","type":"JSON"}"#, DataTypes::Json),
            (r#"{"name":"c","type":"GEOPOINT"}"#, DataTypes::GeoPoint),
        ];

        for (json, expected) in cases {
            let col: Column = serde_json::from_str(json).unwrap();
            assert_eq!(col.data_type, expected, "failed for json: {json}");
        }
    }

    #[test]
    fn test_deserialize_invalid_type_string_errors() {
        let json = r#"{"name": "c", "type": "INVALID_TYPE"}"#;
        let result: Result<Column, _> = serde_json::from_str(json);
        assert!(result.is_err());
    }

    // ── Column::coerce_value tests for all 13 field types ───────────────────────

    #[test]
    fn test_coerce_value_all_13_field_types() {
        // 1. PlainText
        let col_text = Column {
            name: "t".into(),
            data_type: DataTypes::PlainText,
            ..Default::default()
        };
        assert_eq!(
            col_text.coerce_value(&serde_json::json!("hello")).unwrap(),
            TypedValue::Text("hello".into())
        );

        // 2. RichText
        let col_rich = Column {
            name: "r".into(),
            data_type: DataTypes::RichText,
            ..Default::default()
        };
        assert_eq!(
            col_rich
                .coerce_value(&serde_json::json!("<p>hi</p>"))
                .unwrap(),
            TypedValue::Text("<p>hi</p>".into())
        );

        // 3. Number (int and float)
        let col_num = Column {
            name: "n".into(),
            data_type: DataTypes::Number,
            ..Default::default()
        };
        assert_eq!(
            col_num.coerce_value(&serde_json::json!(42)).unwrap(),
            TypedValue::NumberInt(42)
        );
        assert_eq!(
            col_num.coerce_value(&serde_json::json!(42.5)).unwrap(),
            TypedValue::NumberFloat(42.5)
        );
        assert_eq!(
            col_num.coerce_value(&serde_json::json!("100")).unwrap(),
            TypedValue::NumberInt(100)
        );

        // 4. Bool
        let col_bool = Column {
            name: "b".into(),
            data_type: DataTypes::Bool,
            ..Default::default()
        };
        assert_eq!(
            col_bool.coerce_value(&serde_json::json!(true)).unwrap(),
            TypedValue::Bool(true)
        );
        assert_eq!(
            col_bool.coerce_value(&serde_json::json!("true")).unwrap(),
            TypedValue::Bool(true)
        );
        assert_eq!(
            col_bool.coerce_value(&serde_json::json!(0)).unwrap(),
            TypedValue::Bool(false)
        );

        // 5. Email
        let col_email = Column {
            name: "e".into(),
            data_type: DataTypes::Email,
            ..Default::default()
        };
        assert_eq!(
            col_email
                .coerce_value(&serde_json::json!("user@example.com"))
                .unwrap(),
            TypedValue::Text("user@example.com".into())
        );
        assert!(
            col_email
                .coerce_value(&serde_json::json!("invalid_email"))
                .is_err()
        );

        // 6. Url
        let col_url = Column {
            name: "u".into(),
            data_type: DataTypes::Url,
            ..Default::default()
        };
        assert_eq!(
            col_url
                .coerce_value(&serde_json::json!("https://example.com"))
                .unwrap(),
            TypedValue::Text("https://example.com".into())
        );
        assert!(
            col_url
                .coerce_value(&serde_json::json!("not_a_url"))
                .is_err()
        );

        // 7. Datetime
        let col_dt = Column {
            name: "dt".into(),
            data_type: DataTypes::Datetime,
            ..Default::default()
        };
        assert!(matches!(
            col_dt
                .coerce_value(&serde_json::json!("2026-09-01T12:00:00Z"))
                .unwrap(),
            TypedValue::Datetime(_)
        ));
        assert!(
            col_dt
                .coerce_value(&serde_json::json!("invalid_date"))
                .is_err()
        );

        // 8. AutoDatetime
        let col_adt = Column {
            name: "adt".into(),
            data_type: DataTypes::AutoDatetime("now".into()),
            ..Default::default()
        };
        assert!(matches!(
            col_adt
                .coerce_value(&serde_json::json!("2026-09-01T12:00:00Z"))
                .unwrap(),
            TypedValue::Datetime(_)
        ));

        // 9. File
        let col_file = Column {
            name: "f".into(),
            data_type: DataTypes::File,
            ..Default::default()
        };
        assert_eq!(
            col_file
                .coerce_value(&serde_json::json!("photo.jpg"))
                .unwrap(),
            TypedValue::Text("photo.jpg".into())
        );
        assert!(
            col_file
                .coerce_value(&serde_json::json!(["a.jpg", "b.jpg"]))
                .is_err()
        );
        assert!(col_file.coerce_value(&serde_json::json!(123)).is_err());
        assert!(col_file.coerce_value(&serde_json::json!("")).is_err());

        let col_file_multi = Column {
            name: "gallery".into(),
            data_type: DataTypes::File,
            max: Some(4),
            ..Default::default()
        };
        assert_eq!(
            col_file_multi
                .coerce_value(&serde_json::json!(["a.jpg", "b.jpg"]))
                .unwrap(),
            TypedValue::Json(serde_json::json!(["a.jpg", "b.jpg"]))
        );
        assert_eq!(
            col_file_multi.coerce_value(&serde_json::json!([])).unwrap(),
            TypedValue::Json(serde_json::json!([]))
        );
        assert!(
            col_file_multi
                .coerce_value(&serde_json::json!("single.jpg"))
                .is_err()
        );
        assert!(
            col_file_multi
                .coerce_value(&serde_json::json!([1, 2]))
                .is_err()
        );
        assert!(
            col_file_multi
                .coerce_value(&serde_json::json!([""]))
                .is_err()
        );
        // Count bounds: 5 items exceeds max = 4
        assert!(
            col_file_multi
                .coerce_value(&serde_json::json!(["a", "b", "c", "d", "e"]))
                .is_err()
        );

        // min bounds require a minimum item count
        let col_file_min = Column {
            name: "album".into(),
            data_type: DataTypes::File,
            min: Some(2),
            ..Default::default()
        };
        assert!(col_file_min.coerce_value(&serde_json::json!([])).is_err());
        assert_eq!(
            col_file_min
                .coerce_value(&serde_json::json!(["a.jpg", "b.jpg"]))
                .unwrap(),
            TypedValue::Json(serde_json::json!(["a.jpg", "b.jpg"]))
        );

        // 10. Relation
        let col_rel = Column {
            name: "rel".into(),
            data_type: DataTypes::Relation,
            ..Default::default()
        };
        let uuid_str = "a1a2a3a4-b1b2-c1c2-d1d2-d3d4d5d6d7d8";
        assert_eq!(
            col_rel.coerce_value(&serde_json::json!(uuid_str)).unwrap(),
            TypedValue::Uuid(Uuid::parse_str(uuid_str).unwrap())
        );
        assert!(
            col_rel
                .coerce_value(&serde_json::json!("not-a-uuid"))
                .is_err()
        );

        let col_rel_multi = Column {
            name: "rel_multi".into(),
            data_type: DataTypes::Relation,
            max: Some(10),
            ..Default::default()
        };
        assert_eq!(
            col_rel_multi
                .coerce_value(&serde_json::json!([uuid_str]))
                .unwrap(),
            TypedValue::Json(serde_json::json!([uuid_str]))
        );
        assert!(
            col_rel_multi
                .coerce_value(&serde_json::json!(["not-a-uuid"]))
                .is_err()
        );
        assert!(
            col_rel_multi
                .coerce_value(&serde_json::json!("not-an-array"))
                .is_err()
        );

        // 11. Select
        let col_sel = Column {
            name: "s".into(),
            data_type: DataTypes::Select,
            ..Default::default()
        };
        assert_eq!(
            col_sel
                .coerce_value(&serde_json::json!("option_a"))
                .unwrap(),
            TypedValue::Text("option_a".into())
        );

        // 12. Json
        let col_json = Column {
            name: "j".into(),
            data_type: DataTypes::Json,
            ..Default::default()
        };
        let json_val = serde_json::json!({"key": "value"});
        assert_eq!(
            col_json.coerce_value(&json_val).unwrap(),
            TypedValue::Json(json_val)
        );

        // 13. GeoPoint
        let col_geo = Column {
            name: "g".into(),
            data_type: DataTypes::GeoPoint,
            ..Default::default()
        };
        assert_eq!(
            col_geo
                .coerce_value(&serde_json::json!("37.7749,-122.4194"))
                .unwrap(),
            TypedValue::Text("37.7749,-122.4194".into())
        );
        assert!(
            col_geo
                .coerce_value(&serde_json::json!("invalid_geo"))
                .is_err()
        );
    }

    #[test]
    fn test_coerce_geopoint_bounds_and_normalization() {
        let col_geo = Column {
            name: "location".into(),
            data_type: DataTypes::GeoPoint,
            ..Default::default()
        };

        // Surrounding whitespace is trimmed and the value is stored canonically.
        assert_eq!(
            col_geo
                .coerce_value(&serde_json::json!(" 37.7749 , -122.4194 "))
                .unwrap(),
            TypedValue::Text("37.7749,-122.4194".into())
        );
        assert_eq!(
            col_geo
                .coerce_value(&serde_json::json!("37.0,-122.50"))
                .unwrap(),
            TypedValue::Text("37,-122.5".into())
        );

        // Boundary coordinates are valid.
        for valid in ["0,0", "90,180", "-90,-180", "45.5,-0.5"] {
            assert!(
                col_geo.coerce_value(&serde_json::json!(valid)).is_ok(),
                "expected {valid} to be accepted"
            );
        }

        // Out-of-range coordinates and non-finite numbers are rejected.
        for invalid in [
            "90.1,0",
            "-90.1,0",
            "0,180.1",
            "0,-180.1",
            "NaN,0",
            "0,NaN",
            "inf,0",
            "0,-inf",
            "invalid_geo",
            "1",
            "1,2,3",
        ] {
            assert!(
                col_geo.coerce_value(&serde_json::json!(invalid)).is_err(),
                "expected {invalid:?} to be rejected"
            );
        }

        // Blank optional values are "not set"; required ones are rejected.
        assert_eq!(
            col_geo.coerce_value(&serde_json::json!("")).unwrap(),
            TypedValue::Null(DataTypes::GeoPoint)
        );
        let required_geo = Column {
            name: "location".into(),
            data_type: DataTypes::GeoPoint,
            required: true,
            ..Default::default()
        };
        assert!(required_geo.coerce_value(&serde_json::json!(" ")).is_err());

        // Non-string payloads are rejected.
        assert!(
            col_geo
                .coerce_value(&serde_json::json!([37.7749, -122.4194]))
                .is_err()
        );
        assert!(
            col_geo
                .coerce_value(&serde_json::json!({"lat": 37.7749, "lng": -122.4194}))
                .is_err()
        );
    }

    #[test]
    fn test_coerce_value_null_and_required() {
        let col_optional = Column {
            name: "opt".into(),
            data_type: DataTypes::Relation,
            required: false,
            ..Default::default()
        };
        assert_eq!(
            col_optional.coerce_value(&serde_json::Value::Null).unwrap(),
            TypedValue::Null(DataTypes::Relation)
        );

        let col_required = Column {
            name: "req".into(),
            data_type: DataTypes::PlainText,
            required: true,
            ..Default::default()
        };
        assert!(col_required.coerce_value(&serde_json::Value::Null).is_err());
    }

    #[test]
    fn test_coerce_blank_optional_value_as_null() {
        let optional_url = Column {
            name: "cover_image".into(),
            data_type: DataTypes::Url,
            required: false,
            ..Default::default()
        };
        assert_eq!(
            optional_url.coerce_value(&serde_json::json!("")).unwrap(),
            TypedValue::Null(DataTypes::Url)
        );
        assert_eq!(
            optional_url
                .coerce_value(&serde_json::json!("   "))
                .unwrap(),
            TypedValue::Null(DataTypes::Url)
        );
        assert!(
            optional_url
                .coerce_value(&serde_json::json!("not-a-url"))
                .is_err()
        );

        let required_url = Column {
            required: true,
            ..optional_url.clone()
        };
        assert!(required_url.coerce_value(&serde_json::json!("")).is_err());

        // Plain text keeps blank strings as values rather than turning them
        // into NULL, since an empty string is a valid text value.
        let optional_text = Column {
            name: "note".into(),
            data_type: DataTypes::PlainText,
            required: false,
            ..Default::default()
        };
        assert_eq!(
            optional_text.coerce_value(&serde_json::json!("")).unwrap(),
            TypedValue::Text("".into())
        );
    }

    #[test]
    fn test_coerce_value_constraints() {
        let col_str = Column {
            name: "s".into(),
            data_type: DataTypes::PlainText,
            min: Some(3),
            max: Some(5),
            ..Default::default()
        };
        assert!(col_str.coerce_value(&serde_json::json!("ab")).is_err());
        assert!(col_str.coerce_value(&serde_json::json!("abcdef")).is_err());
        assert!(col_str.coerce_value(&serde_json::json!("abcd")).is_ok());

        let col_num = Column {
            name: "n".into(),
            data_type: DataTypes::Number,
            min: Some(1),
            max: Some(10),
            ..Default::default()
        };
        assert!(col_num.coerce_value(&serde_json::json!(0)).is_err());
        assert!(col_num.coerce_value(&serde_json::json!(11)).is_err());
        assert!(col_num.coerce_value(&serde_json::json!(5)).is_ok());

        let col_pat = Column {
            name: "p".into(),
            data_type: DataTypes::PlainText,
            pattern: Some(r"^\d{5}$".into()),
            ..Default::default()
        };
        assert!(col_pat.coerce_value(&serde_json::json!("1234")).is_err());
        assert!(col_pat.coerce_value(&serde_json::json!("abcde")).is_err());
        assert!(col_pat.coerce_value(&serde_json::json!("12345")).is_ok());
    }

    #[test]
    fn test_column_validate_file_upload_no_constraints() {
        let col = Column {
            name: "f".into(),
            data_type: DataTypes::File,
            ..Default::default()
        };
        assert!(
            col.validate_file_upload("report.pdf", "application/pdf", 10_000_000)
                .is_ok()
        );
    }

    #[test]
    fn test_column_validate_file_upload_max_size() {
        let col = Column {
            name: "f".into(),
            data_type: DataTypes::File,
            max_size: Some(1024),
            ..Default::default()
        };
        assert!(col.validate_file_upload("a.png", "image/png", 1024).is_ok());
        assert!(
            col.validate_file_upload("a.png", "image/png", 1025)
                .is_err()
        );
    }

    #[test]
    fn test_column_validate_file_upload_mime_types() {
        let col = Column {
            name: "avatar".into(),
            data_type: DataTypes::File,
            mime_types: Some(vec!["image/png".into(), "image/*".into()]),
            ..Default::default()
        };
        assert!(col.validate_file_upload("a.png", "image/png", 10).is_ok());
        assert!(col.validate_file_upload("b.jpg", "image/jpeg", 10).is_ok());
        assert!(
            col.validate_file_upload("c.pdf", "application/pdf", 10)
                .is_err()
        );

        let wildcard = Column {
            name: "any".into(),
            data_type: DataTypes::File,
            mime_types: Some(vec!["*/*".into()]),
            ..Default::default()
        };
        assert!(
            wildcard
                .validate_file_upload("blob.bin", "application/octet-stream", 10)
                .is_ok()
        );
    }

    #[test]
    fn test_column_validate_file_upload_pattern() {
        let col = Column {
            name: "doc".into(),
            data_type: DataTypes::File,
            pattern: Some(r"\.(png|jpe?g)$".into()),
            ..Default::default()
        };
        assert!(
            col.validate_file_upload("photo.png", "image/png", 10)
                .is_ok()
        );
        assert!(
            col.validate_file_upload("photo.JPG", "image/jpeg", 10)
                .is_err()
        );
        assert!(
            col.validate_file_upload("notes.pdf", "application/pdf", 10)
                .is_err()
        );

        // Invalid regexes are ignored rather than rejecting every upload
        let bad_re = Column {
            name: "bad".into(),
            data_type: DataTypes::File,
            pattern: Some("[".into()),
            ..Default::default()
        };
        assert!(
            bad_re
                .validate_file_upload("anything.bin", "application/octet-stream", 10)
                .is_ok()
        );
    }

    #[test]
    fn test_column_validate_file_upload_ignores_non_file_columns() {
        let col = Column {
            name: "title".into(),
            data_type: DataTypes::PlainText,
            max_size: Some(1),
            mime_types: Some(vec!["image/png".into()]),
            pattern: Some("nope".into()),
            ..Default::default()
        };
        assert!(
            col.validate_file_upload("whatever.bin", "text/plain", 999)
                .is_ok()
        );
    }

    #[test]
    fn test_date_type_maps_to_postgres_date() {
        assert_eq!(DataTypes::Date.to_db_type(), "DATE");

        let col = Column {
            name: "due_date".into(),
            data_type: DataTypes::Date,
            ..Default::default()
        };
        assert_eq!(col.to_sql_definition(), "\"due_date\" DATE");
    }

    #[test]
    fn test_coerce_value_date() {
        let col = Column {
            name: "due_date".into(),
            data_type: DataTypes::Date,
            ..Default::default()
        };

        assert_eq!(
            col.coerce_value(&serde_json::json!("2026-09-01")).unwrap(),
            TypedValue::Date(NaiveDate::from_ymd_opt(2026, 9, 1).unwrap())
        );
        assert_eq!(
            col.coerce_value(&serde_json::json!(null)).unwrap(),
            TypedValue::Null(DataTypes::Date)
        );
        assert!(
            col.coerce_value(&serde_json::json!("2026-09-01T12:00:00Z"))
                .is_err()
        );
        assert!(col.coerce_value(&serde_json::json!("not-a-date")).is_err());
        assert!(col.coerce_value(&serde_json::json!(12345)).is_err());

        let required = Column {
            name: "due_date".into(),
            data_type: DataTypes::Date,
            required: true,
            ..Default::default()
        };
        assert!(required.coerce_value(&serde_json::json!(null)).is_err());
    }

    #[test]
    fn test_deserialize_canonical_date_is_date_only() {
        let col: Column = serde_json::from_str(r#"{"name":"due_date","type":"Date"}"#).unwrap();
        assert_eq!(col.data_type, DataTypes::Date);
    }
}
