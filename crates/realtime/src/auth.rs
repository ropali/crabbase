use std::collections::HashMap;

use crabbase_auth::service::AuthService;
use crabbase_core::errors::APIError;
use crabbase_core::models::{Collection, DataTypes, Record};
use crabbase_core::rules::compiler::{RulesSqlCompiler, SqlContext};
use crabbase_core::rules::parser::{Expr, RuleParser, tokenize};
use crabbase_core::utils::string_utils::quote_ident;
use crabbase_db::repositories::auth::UserRepository;
use crabbase_db::repositories::collections::CollectionRepository;
use crabbase_db::repositories::settings::SettingsRepository;
use serde_json::Value;
use sqlx::{Column as _, Pool, Postgres, Row as _};

/// Realtime identity built from the existing auth flow (Claims + AuthUser + AuthRecord).
#[derive(Debug, Clone)]
pub struct Identity {
    /// The dynamic `AuthRecord` JSON (same shape as `@request.auth.*` in REST rules).
    pub auth_record: Option<Value>,
    pub user_id: Option<String>,
    /// `Some("_superusers")` for admins; matches `SqlContext::is_admin()`.
    pub collection_name: Option<String>,
    /// False for non-auth tokens.
    pub is_auth_token: bool,
}

impl Identity {
    pub fn anonymous() -> Self {
        Self {
            auth_record: None,
            user_id: None,
            collection_name: None,
            is_auth_token: false,
        }
    }

    pub fn is_admin(&self) -> bool {
        self.collection_name
            .as_deref()
            .map(|n| n.eq_ignore_ascii_case("_superusers"))
            .unwrap_or(false)
    }

    pub fn auth_ctx(&self) -> SqlContext {
        SqlContext {
            auth: self.auth_record.clone(),
            query: HashMap::new(),
            data: None,
        }
    }
}

pub fn sanitize_event_record(
    value: &Value,
    col: &Collection,
    is_admin: bool,
    auth_id: Option<&str>,
) -> Value {
    let Some(obj) = value.as_object() else {
        return value.clone();
    };
    let mut out = obj.clone();

    for f in &col.fields {
        if f.hidden {
            out.remove(&f.name);
        }
    }

    if col.collection_type.eq_ignore_ascii_case("auth") {
        out.remove("password");
        out.remove("token_key");
        out.remove("tokenKey");

        let email_public = out
            .get("emailVisibility")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let is_owner = auth_id.is_some_and(|id| out.get("id").and_then(Value::as_str) == Some(id));
        if !email_public && !is_admin && !is_owner {
            out.remove("email");
        }
    }

    Value::Object(out)
}

/// Validate a `?select=` projection against the collection schema. Hidden and
/// auth-secret columns are rejected, not merely dropped.
pub fn validate_select(select: &[String], col: &Collection) -> Result<(), &'static str> {
    let is_auth = col.collection_type.eq_ignore_ascii_case("auth");
    for name in select {
        let is_system = matches!(name.as_str(), "id" | "created" | "updated");
        if is_auth && matches!(name.as_str(), "password" | "token_key" | "tokenKey") {
            return Err("forbidden");
        }
        let field = col.fields.iter().find(|f| &f.name == name);
        if !is_system && field.is_none() {
            return Err("unknown column");
        }
        if let Some(f) = field
            && f.hidden
        {
            return Err("forbidden");
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Deny,
    /// Uses a construct that cannot be decided from a single row (e.g. @request.query.*).
    Unsupported,
}

#[derive(Debug, Clone)]
pub struct CompiledRule {
    pub ast: Expr,
    /// `@request.auth.*` values captured at connect time.
    pub context: Value,
}

impl CompiledRule {
    /// Fail closed: anything except Allow is false.
    pub fn allows(&self, row: Option<&Value>) -> bool {
        self.evaluate(row) == Verdict::Allow
    }

    pub fn evaluate(&self, row: Option<&Value>) -> Verdict {
        eval(&self.ast, row, &self.context)
    }
}

fn eval(expr: &Expr, row: Option<&Value>, ctx: &Value) -> Verdict {
    use Expr::*;
    match expr {
        Variable(name) => {
            if let Some(key) = name.strip_prefix("@request.auth.") {
                return truthy(ctx.get(key));
            }
            if name.starts_with("@request.") {
                return Verdict::Unsupported;
            }
            match row.and_then(|r| r.get(name)) {
                Some(v) => truthy(Some(v)),
                None => Verdict::Deny,
            }
        }
        Value(v) => truthy(Some(&serde_json::Value::String(v.clone()))),
        Bool(true) => Verdict::Allow,
        Bool(false) | Null | Number(_) => Verdict::Deny,

        Logical { left, op, right } => match op.as_str() {
            "AND" => match (eval(left, row, ctx), eval(right, row, ctx)) {
                (Verdict::Deny, _) | (_, Verdict::Deny) => Verdict::Deny,
                (Verdict::Allow, Verdict::Allow) => Verdict::Allow,
                _ => Verdict::Unsupported,
            },
            "OR" => match (eval(left, row, ctx), eval(right, row, ctx)) {
                (Verdict::Allow, _) | (_, Verdict::Allow) => Verdict::Allow,
                (Verdict::Deny, Verdict::Deny) => Verdict::Deny,
                _ => Verdict::Unsupported,
            },
            _ => Verdict::Unsupported,
        },

        Binary { left, op, right } => {
            let (l, r) = match (resolve(left, row, ctx), resolve(right, row, ctx)) {
                (Some(l), Some(r)) => (l, r),
                _ => return Verdict::Unsupported,
            };
            match compare(&l, op, &r) {
                Some(true) => Verdict::Allow,
                Some(false) => Verdict::Deny,
                None => Verdict::Unsupported,
            }
        }
    }
}

fn resolve(expr: &Expr, row: Option<&Value>, ctx: &Value) -> Option<Value> {
    use Expr::*;
    match expr {
        Variable(name) => {
            if let Some(key) = name.strip_prefix("@request.auth.") {
                return ctx.get(key).cloned();
            }
            if name.starts_with("@request.") {
                return None;
            }
            row?.get(name).cloned()
        }
        Value(v) => Some(serde_json::Value::String(v.clone())),
        Bool(b) => Some(serde_json::Value::Bool(*b)),
        Null => Some(serde_json::Value::Null),
        Number(n) => n.parse::<f64>().ok().map(|f| serde_json::json!(f)),
        Binary { .. } | Logical { .. } => None,
    }
}

fn compare(l: &Value, op: &str, r: &Value) -> Option<bool> {
    use serde_json::Value as J;
    // SQL NULL comparisons are unknown -> deny.
    if l.is_null() || r.is_null() {
        return Some(false);
    }
    let as_num = |v: &J| match v {
        J::Number(n) => n.as_f64(),
        J::String(s) => s.parse::<f64>().ok(),
        _ => None,
    };
    Some(match op {
        "=" | "!=" => {
            let eq = match (as_num(l), as_num(r)) {
                (Some(a), Some(b)) => a == b,
                _ => l == r,
            };
            if op == "=" { eq } else { !eq }
        }
        "<" | "<=" | ">" | ">=" => {
            let ord = match (as_num(l), as_num(r)) {
                (Some(a), Some(b)) => a.partial_cmp(&b)?,
                _ => match (l.as_str(), r.as_str()) {
                    (Some(a), Some(b)) => a.cmp(b),
                    _ => return Some(false),
                },
            };
            match op {
                "<" => ord.is_lt(),
                "<=" => ord.is_le(),
                ">" => ord.is_gt(),
                _ => ord.is_ge(),
            }
        }
        "~" => {
            let (Some(a), Some(b)) = (l.as_str(), r.as_str()) else {
                return Some(false);
            };
            a.to_lowercase().contains(&b.to_lowercase())
        }
        "!~" => {
            let (Some(a), Some(b)) = (l.as_str(), r.as_str()) else {
                return Some(false);
            };
            !a.to_lowercase().contains(&b.to_lowercase())
        }
        _ => return None,
    })
}

fn truthy(v: Option<&Value>) -> Verdict {
    match v {
        Some(Value::Bool(true)) => Verdict::Allow,
        Some(Value::Bool(false)) | None | Some(Value::Null) => Verdict::Deny,
        Some(_) => Verdict::Unsupported,
    }
}

#[derive(Debug, Clone)]
pub enum SubscriptionRule {
    /// `list_rule = Some("")` (public) or admin bypass.
    AllowAll,
    /// Zero DB cost per event.
    Rust(CompiledRule),
    /// One query per event, using the same compiler as REST.
    Postgres {
        table: String,
        clause: String,
        bindings: Vec<String>,
    },
}

#[derive(Debug)]
pub enum RuleError {
    Forbidden,
    Parse(String),
    Compile(String),
}

pub fn compile_subscription_rule(
    col: &Collection,
    identity: &Identity,
) -> Result<SubscriptionRule, RuleError> {
    if identity.is_admin() {
        return Ok(SubscriptionRule::AllowAll);
    }

    let Some(expr) = col.list_rule.as_deref() else {
        return Err(RuleError::Forbidden);
    };
    if expr.trim().is_empty() {
        return Ok(SubscriptionRule::AllowAll);
    }

    let ast = RuleParser::new(tokenize(expr))
        .parse()
        .map_err(RuleError::Parse)?;

    if evaluable_in_rust(&ast) {
        return Ok(SubscriptionRule::Rust(CompiledRule {
            ast,
            context: identity.auth_record.clone().unwrap_or(Value::Null),
        }));
    }

    // Strategy 3: compile once with the existing compiler. $1 is reserved for
    // the row JSON passed to jsonb_populate_record().
    let mut compiler =
        RulesSqlCompiler::with_offset(identity.auth_ctx(), 1).with_column_types(column_types(col));
    let clause = compiler.compile(&ast).map_err(RuleError::Compile)?;
    Ok(SubscriptionRule::Postgres {
        table: quote_ident(&col.name),
        clause,
        bindings: compiler.bindings,
    })
}

fn column_types(col: &Collection) -> HashMap<String, DataTypes> {
    col.fields
        .iter()
        .map(|f| (f.name.clone(), f.data_type.clone()))
        .collect()
}

fn evaluable_in_rust(ast: &Expr) -> bool {
    use crabbase_core::rules::parser::Expr::*;
    match ast {
        Variable(n) => !n.starts_with("@request.") || n.starts_with("@request.auth."),
        Logical { left, right, .. } | Binary { left, right, .. } => {
            evaluable_in_rust(left) && evaluable_in_rust(right)
        }
        Value(_) | Bool(_) | Null | Number(_) => true,
    }
}

impl SubscriptionRule {
    /// Returns false on every error path (fail closed).
    pub async fn allows(
        &self,
        db: &Pool<Postgres>,
        row: Option<&Value>,
        _collection: &str,
        _record_id: Option<&str>,
    ) -> bool {
        match self {
            SubscriptionRule::AllowAll => true,
            SubscriptionRule::Rust(rule) => rule.allows(row),
            SubscriptionRule::Postgres {
                table,
                clause,
                bindings,
            } => {
                let Some(row) = row else { return false };

                let sql = format!(
                    "SELECT EXISTS(SELECT 1 FROM jsonb_populate_record(NULL::{table}, $1::jsonb) AS __row WHERE ({clause}))"
                );
                let mut query = sqlx::query_scalar::<_, bool>(&sql).bind(row);
                for b in bindings {
                    query = query.bind(b);
                }
                match query.fetch_one(db).await {
                    Ok(v) => v,
                    Err(e) => {
                        tracing::error!(error = %e, "realtime rule evaluation failed; denying");
                        false
                    }
                }
            }
        }
    }
}

/// Authenticate a realtime token (`Authorization: Bearer` or `?token=`).
/// Reuses the same Claims -> collection -> user -> JWT -> session flow as the
/// REST auth middleware. Non-auth tokens (file/refresh/verification) are rejected.
pub async fn authenticate(db: &Pool<Postgres>, token: &str) -> Result<Identity, APIError> {
    let claims = crabbase_auth::auth::extract_unverified_claims(token)
        .map_err(|_| APIError::Unauthorized)?;

    if claims.token_type != "auth" {
        return Err(APIError::Unauthorized);
    }

    let col_repo = CollectionRepository::new(db.clone());
    let collection = col_repo
        .get_by_id(&claims.collection_id)
        .await
        .map_err(|_| APIError::Unauthorized)?;

    let col_secret = collection
        .options
        .auth_token
        .as_ref()
        .and_then(|t| t.get("secret"))
        .and_then(|v| v.as_str())
        .ok_or(APIError::Unauthorized)?;

    let user_repo = UserRepository::new(db.clone());
    let user = user_repo
        .get_user_by_id(&collection.name, &claims.id)
        .await
        .map_err(|_| APIError::Unauthorized)?
        .ok_or(APIError::Unauthorized)?;

    let claims =
        crabbase_auth::auth::verify_token(token, &format!("{col_secret}-{}", user.token_key))
            .map_err(|_| APIError::Unauthorized)?;

    // Same verified/disabled checks as AuthService::verify_session.
    let auth_service = AuthService::new(
        UserRepository::new(db.clone()),
        crabbase_auth::repositories::auth::AuthRepository::new(db.clone()),
        SettingsRepository::new(db.clone()),
        crabbase_auth::repositories::otp::OtpRepository::new(db.clone()),
    );
    let user = auth_service.verify_session(&claims).await?;

    let auth_record = build_auth_record(db, &collection, &user.id).await?;

    Ok(Identity {
        auth_record: Some(auth_record),
        user_id: Some(user.id.clone()),
        collection_name: if collection.name.eq_ignore_ascii_case("_superusers") {
            Some("_superusers".into())
        } else {
            Some(collection.name.clone())
        },
        is_auth_token: true,
    })
}

async fn build_auth_record(
    db: &Pool<Postgres>,
    collection: &Collection,
    user_id: &str,
) -> Result<Value, APIError> {
    let sql = format!(
        "SELECT * FROM {} WHERE id = $1",
        quote_ident(&collection.name)
    );
    let query = sqlx::query(&sql);
    let query = if let Some(uuid) = uuid::Uuid::parse_str(user_id).ok() {
        query.bind(uuid)
    } else {
        query.bind(user_id)
    };

    let row = query
        .fetch_optional(db)
        .await
        .map_err(|e| APIError::Internal {
            message: "Failed to fetch dynamic auth record".to_string(),
            details: serde_json::json!(e.to_string()),
        })?
        .ok_or(APIError::Unauthorized)?;

    let mut fields = serde_json::Map::new();
    for column in row.columns() {
        let col_name = column.name();
        fields.insert(
            col_name.to_string(),
            Record::column_to_value(&row, col_name),
        );
    }
    fields.insert(
        "collectionId".to_string(),
        Value::String(collection.id.clone()),
    );
    fields.insert(
        "collectionName".to_string(),
        Value::String(collection.name.clone()),
    );

    Ok(Value::Object(fields))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn compiled(expr: &str, ctx: Value) -> CompiledRule {
        let ast = RuleParser::new(tokenize(expr)).parse().unwrap();
        CompiledRule { ast, context: ctx }
    }

    #[test]
    fn rust_rule_evaluates_owner() {
        let rule = compiled("owner = @request.auth.id", json!({ "id": "user-1" }));
        assert!(rule.allows(Some(&json!({ "owner": "user-1" }))));
        assert!(!rule.allows(Some(&json!({ "owner": "user-2" }))));
        assert!(!rule.allows(None));
    }

    #[test]
    fn unknown_query_reference_is_unsupported() {
        let rule = compiled("title ~ @request.query.q", Value::Null);
        assert_eq!(
            rule.evaluate(Some(&json!({ "title": "hello" }))),
            Verdict::Unsupported
        );
    }

    fn collection(collection_type: &str, fields: Vec<crabbase_core::models::Column>) -> Collection {
        Collection {
            id: "col-1".to_string(),
            name: "col".to_string(),
            system: false,
            collection_type: collection_type.to_string(),
            fields,
            indexes: vec![],
            list_rule: None,
            view_rule: None,
            create_rule: None,
            update_rule: None,
            delete_rule: None,
            options: crabbase_core::models::CollectionOptions { auth_token: None },
            created: chrono::Utc::now(),
            updated: chrono::Utc::now(),
        }
    }

    fn field(name: &str, hidden: bool) -> crabbase_core::models::Column {
        crabbase_core::models::Column {
            name: name.to_string(),
            data_type: crabbase_core::models::DataTypes::PlainText,
            hidden,
            ..Default::default()
        }
    }

    #[test]
    fn sanitize_removes_hidden_and_auth_secrets_but_keeps_owner_email() {
        let col = collection(
            "auth",
            vec![
                field("email", false),
                field("emailVisibility", false),
                field("membership", true),
            ],
        );
        let row = json!({
            "id": "u1",
            "email": "owner@example.com",
            "emailVisibility": false,
            "password": "hash",
            "token_key": "tk",
            "membership": "gold",
        });

        let anonymous = sanitize_event_record(&row, &col, false, None);
        assert_eq!(anonymous.get("id"), Some(&json!("u1")));
        assert!(anonymous.get("password").is_none());
        assert!(anonymous.get("token_key").is_none());
        assert!(anonymous.get("membership").is_none());
        assert!(anonymous.get("email").is_none());

        // Owner sees their own email even when emailVisibility is false.
        let owner = sanitize_event_record(&row, &col, false, Some("u1"));
        assert_eq!(owner.get("email"), Some(&json!("owner@example.com")));

        // Admin sees email but secrets stay hidden.
        let admin = sanitize_event_record(&row, &col, true, None);
        assert_eq!(admin.get("email"), Some(&json!("owner@example.com")));
        assert!(admin.get("password").is_none());
        assert!(admin.get("token_key").is_none());

        // Public emailVisibility exposes email to everyone.
        let public_row = json!({
            "id": "u1",
            "email": "public@example.com",
            "emailVisibility": true,
            "password": "hash",
        });
        let public = sanitize_event_record(&public_row, &col, false, None);
        assert_eq!(public.get("email"), Some(&json!("public@example.com")));
    }

    #[test]
    fn validate_select_rejects_unknown_hidden_and_auth_secret_columns() {
        let base = collection("base", vec![field("title", false), field("secret", true)]);
        assert!(validate_select(&["id".into(), "title".into()], &base).is_ok());
        assert_eq!(validate_select(&["secret".into()], &base), Err("forbidden"));
        assert_eq!(
            validate_select(&["missing".into()], &base),
            Err("unknown column")
        );

        let auth = collection("auth", vec![field("email", false)]);
        assert_eq!(
            validate_select(&["password".into()], &auth),
            Err("forbidden")
        );
        assert_eq!(
            validate_select(&["token_key".into()], &auth),
            Err("forbidden")
        );
        assert!(validate_select(&["email".into()], &auth).is_ok());
    }

    #[test]
    fn anonymous_identity_is_not_admin() {
        let identity = Identity::anonymous();
        assert!(!identity.is_admin());
        assert!(!identity.is_auth_token);
        assert!(identity.auth_ctx().auth.is_none());
    }
}
