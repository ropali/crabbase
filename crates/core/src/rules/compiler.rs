use std::collections::HashMap;

use crate::geo::GeoPoint;
use crate::models::DataTypes;
use crate::rules::parser::Expr;
use crate::utils::string_utils::quote_ident;

#[derive(Clone, Debug, Default)]
pub struct SqlContext {
    pub auth: Option<serde_json::Value>, // Maps "@request.auth.*" dynamically (JSON Object)
    pub query: HashMap<String, String>,  // Maps "@request.query.x" etc
    pub data: Option<serde_json::Value>, // Maps "@request.data.*" dynamically (JSON Object)
}

impl SqlContext {
    /// Creates a trusted administrative / superuser context.
    ///
    /// When evaluated, `is_admin()` returns `true`, which bypasses collection-level
    /// access rules (such as `view_rule = null`).
    ///
    /// This is used for:
    /// - Trusted internal operations (e.g. `update_record` fetching existing records
    ///   internally without being blocked by `view_rule`).
    /// - Database repository unit tests that verify SQL execution directly without
    ///   requiring HTTP auth tokens.
    pub fn admin() -> Self {
        Self {
            auth: Some(serde_json::json!({
                "collectionName": "_superusers"
            })),
            query: HashMap::new(),
            data: None,
        }
    }

    pub fn is_admin(&self) -> bool {
        self.auth
            .as_ref()
            .and_then(|v| v.get("collectionName"))
            .and_then(|v| v.as_str())
            .map(|name| name.eq_ignore_ascii_case("_superusers"))
            .unwrap_or(false)
    }
}

pub struct RulesSqlCompiler {
    context: SqlContext,
    pub bindings: Vec<String>,
    pub binding_offset: usize,
    column_types: HashMap<String, DataTypes>,
}

impl RulesSqlCompiler {
    pub fn new(context: SqlContext) -> Self {
        Self {
            context,
            bindings: Vec::new(),
            binding_offset: 0,
            column_types: HashMap::new(),
        }
    }

    pub fn with_offset(context: SqlContext, binding_offset: usize) -> Self {
        Self {
            context,
            bindings: Vec::new(),
            binding_offset,
            column_types: HashMap::new(),
        }
    }

    /// Let the compiler know the target collection's column types so date and
    /// datetime filter values can be cast before comparison with a typed column.
    pub fn with_column_types(mut self, column_types: HashMap<String, DataTypes>) -> Self {
        self.column_types = column_types;
        self
    }

    fn date_cast_for(&self, expr: &Expr) -> Option<&'static str> {
        let Expr::Variable(name) = expr else {
            return None;
        };

        match self.column_types.get(name) {
            Some(DataTypes::Date) => Some("date"),
            Some(DataTypes::Datetime | DataTypes::AutoDatetime(_)) => Some("timestamptz"),
            _ => None,
        }
    }

    pub fn compile(&mut self, expr: &Expr) -> Result<String, String> {
        match expr {
            Expr::Variable(name) => {
                if name.starts_with("@request.auth.") {
                    let key = name.strip_prefix("@request.auth.").unwrap();
                    let val = self
                        .context
                        .auth
                        .as_ref()
                        .and_then(|v| v.get(key))
                        .map(|v| match v {
                            serde_json::Value::String(s) => s.clone(),
                            serde_json::Value::Number(n) => n.to_string(),
                            serde_json::Value::Bool(b) => b.to_string(),
                            serde_json::Value::Null => "".to_string(),
                            other => other.to_string(),
                        })
                        .unwrap_or_default();

                    self.bindings.push(val);
                    Ok(format!("${}", self.bindings.len() + self.binding_offset))
                } else if name.starts_with("@request.data.") {
                    let key = name.strip_prefix("@request.data.").unwrap();
                    let val = self
                        .context
                        .data
                        .as_ref()
                        .and_then(|v| v.get(key))
                        .map(|v| match v {
                            serde_json::Value::String(s) => s.clone(),
                            serde_json::Value::Number(n) => n.to_string(),
                            serde_json::Value::Bool(b) => b.to_string(),
                            serde_json::Value::Null => "".to_string(),
                            other => other.to_string(),
                        })
                        .unwrap_or_default();

                    self.bindings.push(val);
                    Ok(format!("${}", self.bindings.len() + self.binding_offset))
                } else if name.starts_with("@request.query.") {
                    let key = name.strip_prefix("@request.query.").unwrap();
                    let val = self.context.query.get(key).cloned().unwrap_or_default();
                    self.bindings.push(val);
                    Ok(format!("${}", self.bindings.len() + self.binding_offset))
                } else {
                    if name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                        Ok(format!("\"{}\"", name))
                    } else {
                        Err(format!("Unsafe identifier: {}", name))
                    }
                }
            }
            Expr::Binary { left, op, right } => {
                if matches!(**right, Expr::Null) || matches!(**left, Expr::Null) {
                    let target = if matches!(**right, Expr::Null) {
                        left
                    } else {
                        right
                    };
                    let sql_target = self.compile(target)?;
                    return match op.as_str() {
                        "=" => Ok(format!("({} IS NULL)", sql_target)),
                        "!=" => Ok(format!("({} IS NOT NULL)", sql_target)),
                        _ => Err(format!("Operator {} cannot be used with NULL", op)),
                    };
                }

                let left_geo = self.geopoint_column_name(left);
                let right_geo = self.geopoint_column_name(right);
                if matches!(op.as_str(), "=" | "!=" | "<" | "<=" | ">" | ">=")
                    && (left_geo.is_some() || right_geo.is_some())
                {
                    return self.compile_geopoint_comparison(left, op, right, left_geo, right_geo);
                }

                let mut sql_left = self.compile(left)?;
                let mut sql_right = self.compile(right)?;

                if matches!(op.as_str(), "=" | "!=" | "<" | "<=" | ">" | ">=") {
                    match (self.date_cast_for(left), self.date_cast_for(right)) {
                        (Some(cast), None) => {
                            sql_right = format!("({})::{}", sql_right, cast);
                        }
                        (None, Some(cast)) => {
                            sql_left = format!("({})::{}", sql_left, cast);
                        }
                        _ => {}
                    }
                }

                match op.as_str() {
                    "=" => Ok(format!("({} = {})", sql_left, sql_right)),
                    "!=" => Ok(format!("({} != {})", sql_left, sql_right)),
                    "<" => Ok(format!("({} < {})", sql_left, sql_right)),
                    "<=" => Ok(format!("({} <= {})", sql_left, sql_right)),
                    ">" => Ok(format!("({} > {})", sql_left, sql_right)),
                    ">=" => Ok(format!("({} >= {})", sql_left, sql_right)),
                    "~" => Ok(format!(
                        "({} ILIKE ('%' || {} || '%'))",
                        sql_left, sql_right
                    )),
                    "!~" => Ok(format!(
                        "({0} IS NULL OR {0} NOT ILIKE ('%' || {1} || '%'))",
                        sql_left, sql_right
                    )),
                    _ => Err(format!("Unsupported operator: {}", op)),
                }
            }
            Expr::Logical { left, op, right } => {
                let sql_left = self.compile(left)?;
                let sql_right = self.compile(right)?;
                Ok(format!("({} {} {})", sql_left, op, sql_right))
            }
            Expr::Value(val) => {
                self.bindings.push(val.clone());
                Ok(format!("${}", self.bindings.len() + self.binding_offset))
            }
            Expr::Bool(b) => Ok(if *b {
                "TRUE".to_string()
            } else {
                "FALSE".to_string()
            }),
            Expr::Null => Ok("NULL".to_string()),
            Expr::Number(val) => Ok(val.clone()),
        }
    }

    fn geopoint_column_name<'a>(&self, expr: &'a Expr) -> Option<&'a str> {
        let Expr::Variable(name) = expr else {
            return None;
        };
        match self.column_types.get(name) {
            Some(DataTypes::GeoPoint) => Some(name.as_str()),
            _ => None,
        }
    }

    fn compile_geopoint_comparison(
        &mut self,
        left: &Expr,
        op: &str,
        right: &Expr,
        left_geo: Option<&str>,
        right_geo: Option<&str>,
    ) -> Result<String, String> {
        if matches!(op, "=" | "!=") {
            // Exact matches against a literal stay as text equality so a
            // regular btree index on the column can still be used. The literal
            // is canonicalised first so whitespace/precision differences match.
            if let (Some(field), Expr::Value(lit)) = (left_geo, right) {
                let binding = self.geopoint_literal(field, lit)?.to_string();
                self.bindings.push(binding);
                let sql_left = self.compile(left)?;
                let sql_right = format!("${}", self.bindings.len() + self.binding_offset);
                return Ok(format!("({} {} {})", sql_left, op, sql_right));
            }
            if let (Expr::Value(lit), Some(field)) = (left, right_geo) {
                let binding = self.geopoint_literal(field, lit)?.to_string();
                self.bindings.push(binding);
                let sql_left = format!("${}", self.bindings.len() + self.binding_offset);
                let sql_right = self.compile(right)?;
                return Ok(format!("({} {} {})", sql_left, op, sql_right));
            }
        }

        // Ordering, and comparisons against dynamic values, use the numeric
        // (latitude, longitude) tuple instead of lexicographic text order.
        let sql_left = self.geopoint_operand(left, left_geo)?;
        let sql_right = self.geopoint_operand(right, right_geo)?;
        Ok(format!("({} {} {})", sql_left, op, sql_right))
    }

    fn geopoint_operand(
        &mut self,
        expr: &Expr,
        geopoint_field: Option<&str>,
    ) -> Result<String, String> {
        if let Some(field) = geopoint_field {
            return Ok(crate::geo::tuple_sql(&quote_ident(field)));
        }

        match expr {
            Expr::Value(lit) => {
                let point = GeoPoint::parse(lit)
                    .map_err(|reason| format!("invalid geopoint literal '{lit}': {reason}"))?;
                self.bindings.push(point.lat.to_string());
                let lat_idx = self.bindings.len() + self.binding_offset;
                self.bindings.push(point.lng.to_string());
                let lng_idx = self.bindings.len() + self.binding_offset;
                Ok(format!(
                    "((${})::double precision, (${})::double precision)",
                    lat_idx, lng_idx
                ))
            }
            Expr::Variable(_) => {
                let sql = self.compile(expr)?;
                Ok(format!(
                    "((split_part({sql}, ',', 1))::double precision, (split_part({sql}, ',', 2))::double precision)"
                ))
            }
            _ => Err(
                "GeoPoint comparisons require a 'latitude,longitude' string literal".to_string(),
            ),
        }
    }

    fn geopoint_literal(&self, field: &str, lit: &str) -> Result<GeoPoint, String> {
        GeoPoint::parse(lit).map_err(|reason| {
            format!("invalid geopoint literal '{lit}' for field '{field}': {reason}")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compile_helper(input: &str, context: SqlContext) -> Result<(String, Vec<String>), String> {
        let tokens = crate::rules::parser::tokenize(input);
        let expr = crate::rules::parser::RuleParser::new(tokens).parse()?;
        let mut compiler = RulesSqlCompiler::new(context);
        let sql = compiler.compile(&expr)?;
        Ok((sql, compiler.bindings))
    }

    #[test]
    fn test_compile_simple_comparison() {
        let context = SqlContext {
            auth: None,
            query: HashMap::new(),
            ..Default::default()
        };
        let (sql, bindings) = compile_helper("status = 'active'", context).unwrap();
        assert_eq!(sql, "(\"status\" = $1)");
        assert_eq!(bindings, vec!["active".to_string()]);
    }

    #[test]
    fn test_compile_boolean_literals() {
        let context = SqlContext {
            auth: None,
            query: HashMap::new(),
            ..Default::default()
        };
        let (sql, bindings) = compile_helper("active = true", context.clone()).unwrap();
        assert_eq!(sql, "(\"active\" = TRUE)");
        assert_eq!(bindings.len(), 0);

        let (sql2, bindings2) = compile_helper("active = false", context).unwrap();
        assert_eq!(sql2, "(\"active\" = FALSE)");
        assert_eq!(bindings2.len(), 0);
    }

    #[test]
    fn test_compile_null_literals() {
        let context = SqlContext {
            auth: None,
            query: HashMap::new(),
            ..Default::default()
        };
        let (sql, bindings) = compile_helper("owner_id = null", context.clone()).unwrap();
        assert_eq!(sql, "(\"owner_id\" IS NULL)");
        assert_eq!(bindings.len(), 0);

        let (sql2, bindings2) = compile_helper("owner_id != null", context).unwrap();
        assert_eq!(sql2, "(\"owner_id\" IS NOT NULL)");
        assert_eq!(bindings2.len(), 0);
    }

    #[test]
    fn test_compile_operators() {
        let operators = vec![
            ("status = 'active'", "(\"status\" = $1)"),
            ("status != 'active'", "(\"status\" != $1)"),
            ("age < '18'", "(\"age\" < $1)"),
            ("age > '18'", "(\"age\" > $1)"),
            ("age <= '18'", "(\"age\" <= $1)"),
            ("age >= '18'", "(\"age\" >= $1)"),
            ("name ~ 'admin'", "(\"name\" ILIKE ('%' || $1 || '%'))"),
        ];

        for (input, expected_sql) in operators {
            let context = SqlContext {
                auth: None,
                query: HashMap::new(),
                ..Default::default()
            };
            let (sql, bindings) = compile_helper(input, context).unwrap();
            assert_eq!(sql, expected_sql);
            assert_eq!(bindings.len(), 1);
        }
    }

    #[test]
    fn test_compile_logical_expressions() {
        let context = SqlContext {
            auth: None,
            query: HashMap::new(),
            ..Default::default()
        };
        let (sql, bindings) =
            compile_helper("status = 'active' & role = 'admin'", context).unwrap();
        assert_eq!(sql, "((\"status\" = $1) AND (\"role\" = $2))");
        assert_eq!(bindings, vec!["active".to_string(), "admin".to_string()]);
    }

    #[test]
    fn test_compile_auth_context() {
        let auth = serde_json::json!({
            "id": "user_123",
            "role": "admin"
        });

        let context = SqlContext {
            auth: Some(auth),
            query: HashMap::new(),
            ..Default::default()
        };

        let (sql, bindings) = compile_helper("owner_id = @request.auth.id", context).unwrap();
        assert_eq!(sql, "(\"owner_id\" = $1)");
        assert_eq!(bindings, vec!["user_123".to_string()]);
    }

    #[test]
    fn test_compile_query_context() {
        let mut query = HashMap::new();
        query.insert("search".to_string(), "rust".to_string());

        let context = SqlContext {
            auth: None,
            query,
            ..Default::default()
        };

        let (sql, bindings) = compile_helper("title ~ @request.query.search", context).unwrap();
        assert_eq!(sql, "(\"title\" ILIKE ('%' || $1 || '%'))");
        assert_eq!(bindings, vec!["rust".to_string()]);
    }

    #[test]
    fn test_compile_data_context() {
        let data = serde_json::json!({
            "status": "draft",
            "score": 42
        });

        let context = SqlContext {
            auth: None,
            query: HashMap::new(),
            data: Some(data),
        };

        let (sql, bindings) = compile_helper("@request.data.status = 'draft'", context).unwrap();
        assert_eq!(sql, "($1 = $2)");
        assert_eq!(bindings, vec!["draft".to_string(), "draft".to_string()]);
    }

    #[test]
    fn test_compile_missing_context_vars() {
        let context = SqlContext {
            auth: None,
            query: HashMap::new(),
            ..Default::default()
        };

        let (sql, bindings) = compile_helper("owner_id = @request.auth.id", context).unwrap();
        assert_eq!(sql, "(\"owner_id\" = $1)");
        assert_eq!(bindings, vec!["".to_string()]);
    }

    #[test]
    fn test_compile_unsafe_identifier() {
        let context = SqlContext {
            auth: None,
            query: HashMap::new(),
            ..Default::default()
        };

        let unsafe_expr = Expr::Variable("status; DROP TABLE users;".to_string());
        let mut compiler = RulesSqlCompiler::new(context);
        let res = compiler.compile(&unsafe_expr);
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("Unsafe identifier"));
    }

    #[test]
    fn test_compile_numeric_literals() {
        let context = SqlContext {
            auth: None,
            query: HashMap::new(),
            ..Default::default()
        };
        let (sql, bindings) = compile_helper("price >= 300", context.clone()).unwrap();
        assert_eq!(sql, "(\"price\" >= 300)");
        assert_eq!(bindings.len(), 0);

        let (sql2, bindings2) = compile_helper("price < -10.5", context).unwrap();
        assert_eq!(sql2, "(\"price\" < -10.5)");
        assert_eq!(bindings2.len(), 0);
    }

    #[test]
    fn test_unsupported_operator() {
        let context = SqlContext {
            auth: None,
            query: HashMap::new(),
            ..Default::default()
        };
        let expr = Expr::Binary {
            left: Box::new(Expr::Variable("age".to_string())),
            op: "!!".to_string(),
            right: Box::new(Expr::Value("18".to_string())),
        };
        let mut compiler = RulesSqlCompiler::new(context);
        let res = compiler.compile(&expr);
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("Unsupported operator: !!"));
    }

    #[test]
    fn test_compile_date_and_datetime_comparisons_cast_the_value() {
        let context = SqlContext {
            auth: None,
            query: HashMap::new(),
            ..Default::default()
        };
        let mut column_types = HashMap::new();
        column_types.insert("due_date".to_string(), DataTypes::Date);
        column_types.insert("created_at".to_string(), DataTypes::Datetime);

        let tokens = crate::rules::parser::tokenize(
            "due_date >= '2026-09-01' && created_at < '2026-12-31T23:59:59Z'",
        );
        let expr = crate::rules::parser::RuleParser::new(tokens)
            .parse()
            .unwrap();

        let mut compiler = RulesSqlCompiler::new(context).with_column_types(column_types);
        let sql = compiler.compile(&expr).unwrap();

        assert_eq!(
            sql,
            "((\"due_date\" >= ($1)::date) AND (\"created_at\" < ($2)::timestamptz))"
        );
        assert_eq!(
            compiler.bindings,
            vec!["2026-09-01".to_string(), "2026-12-31T23:59:59Z".to_string()]
        );
    }

    #[test]
    fn test_compile_geopoint_equality_normalizes_literal() {
        let context = SqlContext::default();
        let mut column_types = HashMap::new();
        column_types.insert("location".to_string(), DataTypes::GeoPoint);

        let tokens = crate::rules::parser::tokenize("location = ' 37.0 , -122.50 '");
        let expr = crate::rules::parser::RuleParser::new(tokens)
            .parse()
            .unwrap();
        let mut compiler =
            RulesSqlCompiler::new(context.clone()).with_column_types(column_types.clone());
        let sql = compiler.compile(&expr).unwrap();
        assert_eq!(sql, "(\"location\" = $1)");
        assert_eq!(compiler.bindings, vec!["37,-122.5".to_string()]);

        // Substring search remains a text ILIKE and does not parse coordinates.
        let tokens = crate::rules::parser::tokenize("location ~ '37.77'");
        let expr = crate::rules::parser::RuleParser::new(tokens)
            .parse()
            .unwrap();
        let mut compiler = RulesSqlCompiler::new(context).with_column_types(column_types);
        let sql = compiler.compile(&expr).unwrap();
        assert_eq!(sql, "(\"location\" ILIKE ('%' || $1 || '%'))");
        assert_eq!(compiler.bindings, vec!["37.77".to_string()]);
    }

    #[test]
    fn test_compile_geopoint_ordering_uses_numeric_tuple() {
        let context = SqlContext::default();
        let mut column_types = HashMap::new();
        column_types.insert("location".to_string(), DataTypes::GeoPoint);

        let tokens = crate::rules::parser::tokenize("location >= '37.5, -122.5'");
        let expr = crate::rules::parser::RuleParser::new(tokens)
            .parse()
            .unwrap();
        let mut compiler =
            RulesSqlCompiler::new(context.clone()).with_column_types(column_types.clone());
        let sql = compiler.compile(&expr).unwrap();
        assert_eq!(
            sql,
            "(((split_part(\"location\", ',', 1))::double precision, (split_part(\"location\", ',', 2))::double precision) >= (($1)::double precision, ($2)::double precision))"
        );
        assert_eq!(
            compiler.bindings,
            vec!["37.5".to_string(), "-122.5".to_string()]
        );

        // Reversed literal/column order keeps placeholder numbering left-to-right.
        let tokens = crate::rules::parser::tokenize("'37.5, -122.5' < location");
        let expr = crate::rules::parser::RuleParser::new(tokens)
            .parse()
            .unwrap();
        let mut compiler = RulesSqlCompiler::new(context).with_column_types(column_types);
        let sql = compiler.compile(&expr).unwrap();
        assert_eq!(
            sql,
            "((($1)::double precision, ($2)::double precision) < ((split_part(\"location\", ',', 1))::double precision, (split_part(\"location\", ',', 2))::double precision))"
        );
        assert_eq!(
            compiler.bindings,
            vec!["37.5".to_string(), "-122.5".to_string()]
        );
    }

    #[test]
    fn test_compile_geopoint_rejects_invalid_literals() {
        let context = SqlContext::default();
        let mut column_types = HashMap::new();
        column_types.insert("location".to_string(), DataTypes::GeoPoint);

        for input in ["location = '200,0'", "location > 'abc,def'"] {
            let tokens = crate::rules::parser::tokenize(input);
            let expr = crate::rules::parser::RuleParser::new(tokens)
                .parse()
                .unwrap();
            let mut compiler =
                RulesSqlCompiler::new(context.clone()).with_column_types(column_types.clone());
            let err = compiler.compile(&expr).unwrap_err();
            assert!(
                err.contains("invalid geopoint literal"),
                "unexpected error: {err}"
            );
        }
    }

    #[test]
    fn test_compile_date_like_operator_is_not_cast() {
        let context = SqlContext {
            auth: None,
            query: HashMap::new(),
            ..Default::default()
        };
        let mut column_types = HashMap::new();
        column_types.insert("due_date".to_string(), DataTypes::Date);

        let tokens = crate::rules::parser::tokenize("due_date ~ '2026'");
        let expr = crate::rules::parser::RuleParser::new(tokens)
            .parse()
            .unwrap();

        let mut compiler = RulesSqlCompiler::new(context).with_column_types(column_types);
        let sql = compiler.compile(&expr).unwrap();

        assert_eq!(sql, "(\"due_date\" ILIKE ('%' || $1 || '%'))");
    }
}
