use crabbase_core::models::{DataTypes, TypedValue};

pub fn bind_typed_value(
    separated: &mut sqlx::query_builder::Separated<'_, '_, sqlx::Postgres, &'static str>,
    val: &TypedValue,
) {
    match val {
        TypedValue::Text(s) => {
            separated.push_bind(s.clone());
        }
        TypedValue::NumberInt(i) => {
            separated.push_bind(*i);
        }
        TypedValue::NumberFloat(f) => {
            separated.push_bind(*f);
        }
        TypedValue::Bool(b) => {
            separated.push_bind(*b);
        }
        TypedValue::Datetime(dt) => {
            separated.push_bind(*dt); // Sends OID 1184 (TIMESTAMPTZ)
        }
        TypedValue::Date(date) => {
            separated.push_bind(*date); // Sends OID 1082 (DATE)
        }
        TypedValue::Uuid(u) => {
            separated.push_bind(*u); // Sends OID 2950 (UUID)
        }
        TypedValue::Json(j) => {
            separated.push_bind(j.clone());
        }
        TypedValue::Null(dtype) => match dtype {
            DataTypes::Relation => {
                separated.push_bind(Option::<uuid::Uuid>::None);
            }
            DataTypes::Datetime | DataTypes::AutoDatetime(_) => {
                separated.push_bind(Option::<chrono::DateTime<chrono::Utc>>::None);
            }
            DataTypes::Date => {
                separated.push_bind(Option::<chrono::NaiveDate>::None);
            }
            DataTypes::Bool => {
                separated.push_bind(Option::<bool>::None);
            }
            DataTypes::Number => {
                separated.push_bind(Option::<i64>::None);
            }
            _ => {
                separated.push_bind(Option::<String>::None);
            }
        },
    }
}

pub fn bind_typed_value_to_builder(
    builder: &mut sqlx::QueryBuilder<'_, sqlx::Postgres>,
    val: &TypedValue,
) {
    match val {
        TypedValue::Text(s) => {
            builder.push_bind(s.clone());
        }
        TypedValue::NumberInt(i) => {
            builder.push_bind(*i);
        }
        TypedValue::NumberFloat(f) => {
            builder.push_bind(*f);
        }
        TypedValue::Bool(b) => {
            builder.push_bind(*b);
        }
        TypedValue::Datetime(dt) => {
            builder.push_bind(*dt);
        }
        TypedValue::Date(date) => {
            builder.push_bind(*date);
        }
        TypedValue::Uuid(u) => {
            builder.push_bind(*u);
        }
        TypedValue::Json(j) => {
            builder.push_bind(j.clone());
        }
        TypedValue::Null(dtype) => match dtype {
            DataTypes::Relation => {
                builder.push_bind(Option::<uuid::Uuid>::None);
            }
            DataTypes::Datetime | DataTypes::AutoDatetime(_) => {
                builder.push_bind(Option::<chrono::DateTime<chrono::Utc>>::None);
            }
            DataTypes::Date => {
                builder.push_bind(Option::<chrono::NaiveDate>::None);
            }
            DataTypes::Bool => {
                builder.push_bind(Option::<bool>::None);
            }
            DataTypes::Number => {
                builder.push_bind(Option::<i64>::None);
            }
            _ => {
                builder.push_bind(Option::<String>::None);
            }
        },
    }
}

/// Binds a typed value to a `sqlx::query::Query`, used when the full SQL text
/// (including placeholders supplied by the rule compiler) is built manually.
pub fn bind_typed_value_to_query<'q>(
    query: sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>,
    val: &TypedValue,
) -> sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments> {
    match val {
        TypedValue::Text(s) => query.bind(s.clone()),
        TypedValue::NumberInt(i) => query.bind(*i),
        TypedValue::NumberFloat(f) => query.bind(*f),
        TypedValue::Bool(b) => query.bind(*b),
        TypedValue::Datetime(dt) => query.bind(*dt),
        TypedValue::Date(date) => query.bind(*date),
        TypedValue::Uuid(u) => query.bind(*u),
        TypedValue::Json(j) => query.bind(j.clone()),
        TypedValue::Null(dtype) => match dtype {
            DataTypes::Relation => query.bind(Option::<uuid::Uuid>::None),
            DataTypes::Datetime | DataTypes::AutoDatetime(_) => {
                query.bind(Option::<chrono::DateTime<chrono::Utc>>::None)
            }
            DataTypes::Date => query.bind(Option::<chrono::NaiveDate>::None),
            DataTypes::Bool => query.bind(Option::<bool>::None),
            DataTypes::Number => query.bind(Option::<i64>::None),
            _ => query.bind(Option::<String>::None),
        },
    }
}
