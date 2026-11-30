use std::collections::HashSet;

use wasm_bindgen::JsCast;
use yew::prelude::*;

use crate::api::client::ApiClient;
use crate::models::collection::{Collection, Field};

#[derive(Properties, PartialEq, Clone)]
pub struct ApiPreviewDrawerProps {
    pub collection: Collection,
    pub on_close: Callback<()>,
}

#[derive(Clone, Copy, PartialEq)]
enum CodeLang {
    Js,
    Dart,
    Curl,
}

#[derive(Clone, Copy, PartialEq)]
enum ApiGroup {
    Records,
    Auth,
    Files,
}

#[derive(Clone, Copy, PartialEq)]
enum BodyKind {
    None,
    Json,
    Multipart,
}

struct ApiParam {
    name: String,
    param_type: String,
    description: String,
    details: Option<String>,
    required: bool,
}

struct ApiAction {
    id: &'static str,
    label: String,
    group: ApiGroup,
    title: String,
    description: String,
    method: &'static str,
    path: String,
    params_label: &'static str,
    params: Vec<ApiParam>,
    body_pretty: Option<String>,
    body_compact: Option<String>,
    body_kind: BodyKind,
    file_fields: Vec<String>,
    auth: bool,
}

fn is_auth_collection(col: &Collection) -> bool {
    col.collection_type.eq_ignore_ascii_case("auth")
}

fn is_hidden_body_field(name: &str) -> bool {
    matches!(
        name,
        "id" | "created" | "updated" | "token_key" | "password_hash"
    )
}

fn field_type_label(field: &Field) -> String {
    match field.data_type.to_lowercase().as_str() {
        "text" | "plaintext" => "Text".to_string(),
        "richtext" | "editor" => "Rich text".to_string(),
        "number" => "Number".to_string(),
        "bool" | "boolean" => "Bool".to_string(),
        "email" => "Email".to_string(),
        "url" => "URL".to_string(),
        "date" | "datetime" | "autodate" | "autodatetime" => "Date".to_string(),
        "json" => "JSON".to_string(),
        "file" => "File".to_string(),
        "relation" => "Relation".to_string(),
        "geopoint" => "GeoPoint".to_string(),
        "select" => "Select".to_string(),
        "password" => "Password".to_string(),
        other if other.is_empty() => "Text".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => "Text".to_string(),
            }
        }
    }
}

fn sample_value(field: &Field) -> serde_json::Value {
    match field.data_type.to_lowercase().as_str() {
        "number" => serde_json::json!(0),
        "bool" | "boolean" => serde_json::json!(false),
        "date" | "datetime" | "autodate" | "autodatetime" => {
            serde_json::json!("2026-01-01 00:00:00.000Z")
        }
        "json" => serde_json::json!({}),
        "relation" => serde_json::json!("RELATION_RECORD_ID"),
        "file" => serde_json::json!("filename.txt"),
        "email" => serde_json::json!("user@example.com"),
        "url" => serde_json::json!("https://example.com"),
        "geopoint" => serde_json::json!("0,0"),
        "password" => serde_json::json!("password123"),
        "select" => serde_json::json!("option"),
        "richtext" | "editor" => serde_json::json!("<p>Example content</p>"),
        _ => serde_json::json!("example"),
    }
}

fn record_sample_body(col: &Collection) -> serde_json::Value {
    let mut data = serde_json::Map::new();
    for field in &col.fields {
        if is_hidden_body_field(&field.name) {
            continue;
        }
        data.insert(field.name.clone(), sample_value(field));
    }

    let mut body = serde_json::Map::new();
    body.insert("data".to_string(), serde_json::Value::Object(data));
    serde_json::Value::Object(body)
}

fn record_body_params(col: &Collection, for_create: bool) -> Vec<ApiParam> {
    let mut params = vec![ApiParam {
        name: "data".to_string(),
        param_type: "JSON".to_string(),
        description: "The record data object. Its keys are the collection field names.".to_string(),
        details: None,
        required: true,
    }];

    params.extend(
        col.fields
            .iter()
            .filter(|field| !is_hidden_body_field(&field.name))
            .map(|field| ApiParam {
                name: format!("data.{}", field.name),
                param_type: field_type_label(field),
                description: format!(
                    "The record {} value.",
                    field_type_label(field).to_lowercase()
                ),
                details: None,
                required: for_create && field.required,
            }),
    );

    params
}

fn simple_params(items: &[(&str, &str, &str)]) -> Vec<ApiParam> {
    items
        .iter()
        .map(|(name, param_type, description)| ApiParam {
            name: name.to_string(),
            param_type: param_type.to_string(),
            description: description.to_string(),
            details: None,
            required: false,
        })
        .collect()
}

fn json_body(value: &serde_json::Value) -> (Option<String>, Option<String>) {
    (
        serde_json::to_string_pretty(value).ok(),
        serde_json::to_string(value).ok(),
    )
}

fn build_actions(col: &Collection) -> Vec<ApiAction> {
    let name = col.name.clone();
    let records_path = format!("/api/collections/{}/records", name);
    let record_path = format!("{}/{{id}}", records_path);
    let has_file_fields = col
        .fields
        .iter()
        .any(|field| field.data_type.eq_ignore_ascii_case("file"));
    let file_fields: Vec<String> = col
        .fields
        .iter()
        .filter(|field| field.data_type.eq_ignore_ascii_case("file"))
        .map(|field| field.name.clone())
        .collect();

    let mut actions = Vec::new();

    actions.push(ApiAction {
        id: "list",
        label: "List/Search".to_string(),
        group: ApiGroup::Records,
        title: format!("List/Search ({})", name),
        description: format!(
            "Fetch a paginated {} records list, supporting sorting and filtering.",
            name
        ),
        method: "GET",
        path: records_path.clone(),
        params_label: "?query params",
        params: vec![
            ApiParam {
                name: "page".to_string(),
                param_type: "Number".to_string(),
                description: "The page (aka. offset) of the paginated list (default to 1)."
                    .to_string(),
                details: None,
                required: false,
            },
            ApiParam {
                name: "per_page".to_string(),
                param_type: "Number".to_string(),
                description: "The max returned records per page (default to 20).".to_string(),
                details: None,
                required: false,
            },
            ApiParam {
                name: "sort".to_string(),
                param_type: "String".to_string(),
                description:
                    "Specify the record order attribute. Add +/- (default +) in front of the attribute for DESC / ASC order."
                        .to_string(),
                details: Some("// DESC by created\n?sort=-created".to_string()),
                required: false,
            },
            ApiParam {
                name: "filter".to_string(),
                param_type: "String".to_string(),
                description: "Filter the returned records.".to_string(),
                details: Some("?filter=(id='abc' && created>'2022-01-01')".to_string()),
                required: false,
            },
            ApiParam {
                name: "expand".to_string(),
                param_type: "String".to_string(),
                description: "Auto expand relations for the specified field(s).".to_string(),
                details: Some("?expand=relField1,relField2.subRelField".to_string()),
                required: false,
            },
            ApiParam {
                name: "fields".to_string(),
                param_type: "String".to_string(),
                description:
                    "Comma separated list of fields that will be returned in the response."
                        .to_string(),
                details: Some("?fields=id,title,created".to_string()),
                required: false,
            },
        ],
        body_pretty: None,
        body_compact: None,
        body_kind: BodyKind::None,
        file_fields: Vec::new(),
        auth: true,
    });

    actions.push(ApiAction {
        id: "view",
        label: "View".to_string(),
        group: ApiGroup::Records,
        title: format!("View ({})", name),
        description: "Fetch a single record by its id.".to_string(),
        method: "GET",
        path: record_path.clone(),
        params_label: "?query params",
        params: simple_params(&[(
            "expand",
            "String",
            "Auto expand relations for the specified field(s).",
        )]),
        body_pretty: None,
        body_compact: None,
        body_kind: BodyKind::None,
        file_fields: Vec::new(),
        auth: true,
    });

    let (create_pretty, create_compact) = json_body(&record_sample_body(col));
    actions.push(ApiAction {
        id: "create",
        label: "Create".to_string(),
        group: ApiGroup::Records,
        title: format!("Create ({})", name),
        description: "Create a new record in the collection.".to_string(),
        method: "POST",
        path: records_path.clone(),
        params_label: "body params",
        params: record_body_params(col, true),
        body_pretty: create_pretty,
        body_compact: create_compact,
        body_kind: BodyKind::Json,
        file_fields: Vec::new(),
        auth: true,
    });

    let (update_pretty, update_compact) = json_body(&record_sample_body(col));
    actions.push(ApiAction {
        id: "update",
        label: "Update".to_string(),
        group: ApiGroup::Records,
        title: format!("Update ({})", name),
        description: "Update an existing record by its id. Only the provided fields are changed."
            .to_string(),
        method: "PATCH",
        path: record_path.clone(),
        params_label: "body params",
        params: record_body_params(col, false),
        body_pretty: update_pretty,
        body_compact: update_compact,
        body_kind: BodyKind::Json,
        file_fields: Vec::new(),
        auth: true,
    });

    actions.push(ApiAction {
        id: "delete",
        label: "Delete".to_string(),
        group: ApiGroup::Records,
        title: format!("Delete ({})", name),
        description: "Delete a single record by its id.".to_string(),
        method: "DELETE",
        path: record_path.clone(),
        params_label: "?query params",
        params: Vec::new(),
        body_pretty: None,
        body_compact: None,
        body_kind: BodyKind::None,
        file_fields: Vec::new(),
        auth: true,
    });

    if is_auth_collection(col) {
        let login_body = serde_json::json!({
            "email": "user@example.com",
            "password": "password123"
        });
        let (login_pretty, login_compact) = json_body(&login_body);
        actions.push(ApiAction {
            id: "auth-login",
            label: "Auth with password".to_string(),
            group: ApiGroup::Auth,
            title: format!("Auth with password ({})", name),
            description: "Authenticate a user with email and password.".to_string(),
            method: "POST",
            path: format!("/api/auth/{}/login", name),
            params_label: "body params",
            params: simple_params(&[
                ("email", "Email", "The user email address."),
                ("password", "Password", "The user password."),
            ]),
            body_pretty: login_pretty,
            body_compact: login_compact,
            body_kind: BodyKind::Json,
            file_fields: Vec::new(),
            auth: false,
        });

        let refresh_body = serde_json::json!({
            "refreshToken": "REFRESH_TOKEN"
        });
        let (refresh_pretty, refresh_compact) = json_body(&refresh_body);
        actions.push(ApiAction {
            id: "auth-refresh",
            label: "Auth refresh".to_string(),
            group: ApiGroup::Auth,
            title: format!("Auth refresh ({})", name),
            description: "Exchange a valid refresh token for a new token pair.".to_string(),
            method: "POST",
            path: format!("/api/auth/{}/auth-refresh", name),
            params_label: "body params",
            params: simple_params(&[(
                "refreshToken",
                "String",
                "The refresh token returned by a previous auth request.",
            )]),
            body_pretty: refresh_pretty,
            body_compact: refresh_compact,
            body_kind: BodyKind::Json,
            file_fields: Vec::new(),
            auth: true,
        });

        let logout_body = serde_json::json!({
            "email": "user@example.com",
            "refreshToken": "REFRESH_TOKEN"
        });
        let (logout_pretty, logout_compact) = json_body(&logout_body);
        actions.push(ApiAction {
            id: "auth-logout",
            label: "Logout".to_string(),
            group: ApiGroup::Auth,
            title: format!("Logout ({})", name),
            description: "Invalidate a refresh token session.".to_string(),
            method: "POST",
            path: format!("/api/auth/{}/logout", name),
            params_label: "body params",
            params: simple_params(&[
                ("email", "Email", "The user email address."),
                (
                    "refreshToken",
                    "String",
                    "The session refresh token to revoke.",
                ),
            ]),
            body_pretty: logout_pretty,
            body_compact: logout_compact,
            body_kind: BodyKind::Json,
            file_fields: Vec::new(),
            auth: true,
        });

        let forget_body = serde_json::json!({
            "email": "user@example.com"
        });
        let (forget_pretty, forget_compact) = json_body(&forget_body);
        actions.push(ApiAction {
            id: "auth-forget-password",
            label: "Request password reset".to_string(),
            group: ApiGroup::Auth,
            title: format!("Request password reset ({})", name),
            description: "Send a one-time password (OTP) code to the user email.".to_string(),
            method: "POST",
            path: format!("/api/auth/{}/forget-password", name),
            params_label: "body params",
            params: simple_params(&[("email", "Email", "The user email address.")]),
            body_pretty: forget_pretty,
            body_compact: forget_compact,
            body_kind: BodyKind::Json,
            file_fields: Vec::new(),
            auth: false,
        });

        let reset_body = serde_json::json!({
            "email": "user@example.com",
            "otp": 123456,
            "new_pwd": "new-password123"
        });
        let (reset_pretty, reset_compact) = json_body(&reset_body);
        actions.push(ApiAction {
            id: "auth-reset-password",
            label: "Confirm password reset".to_string(),
            group: ApiGroup::Auth,
            title: format!("Confirm password reset ({})", name),
            description: "Reset the password using the emailed OTP code.".to_string(),
            method: "POST",
            path: format!("/api/auth/{}/reset-password", name),
            params_label: "body params",
            params: simple_params(&[
                ("email", "Email", "The user email address."),
                ("otp", "Number", "The OTP code from the reset email."),
                ("new_pwd", "String", "The new account password."),
            ]),
            body_pretty: reset_pretty,
            body_compact: reset_compact,
            body_kind: BodyKind::Json,
            file_fields: Vec::new(),
            auth: false,
        });

        actions.push(ApiAction {
            id: "auth-profile",
            label: "Auth profile".to_string(),
            group: ApiGroup::Auth,
            title: "Auth profile".to_string(),
            description: "Return the currently authenticated user.".to_string(),
            method: "GET",
            path: "/api/auth/profile".to_string(),
            params_label: "?query params",
            params: Vec::new(),
            body_pretty: None,
            body_compact: None,
            body_kind: BodyKind::None,
            file_fields: Vec::new(),
            auth: true,
        });
    }

    if has_file_fields {
        let upload_params: Vec<ApiParam> = file_fields
            .iter()
            .map(|field| ApiParam {
                name: field.clone(),
                param_type: "File".to_string(),
                description: "Multipart file part for this file field.".to_string(),
                details: None,
                required: false,
            })
            .collect();

        actions.push(ApiAction {
            id: "file-upload",
            label: "Upload file".to_string(),
            group: ApiGroup::Files,
            title: format!("Upload file ({})", name),
            description: "Upload a file to a record field using multipart form data.".to_string(),
            method: "POST",
            path: format!("{}/upload", records_path),
            params_label: "body params",
            params: upload_params,
            body_pretty: None,
            body_compact: None,
            body_kind: BodyKind::Multipart,
            file_fields: file_fields.clone(),
            auth: true,
        });

        actions.push(ApiAction {
            id: "file-list",
            label: "List files".to_string(),
            group: ApiGroup::Files,
            title: format!("List files ({})", name),
            description: "List the files attached to this collection.".to_string(),
            method: "GET",
            path: format!("/api/collections/{}/files", name),
            params_label: "?query params",
            params: Vec::new(),
            body_pretty: None,
            body_compact: None,
            body_kind: BodyKind::None,
            file_fields: Vec::new(),
            auth: true,
        });

        actions.push(ApiAction {
            id: "file-download",
            label: "Download file".to_string(),
            group: ApiGroup::Files,
            title: format!("Download file ({})", name),
            description: "Download a file by its stored file id.".to_string(),
            method: "GET",
            path: format!("/api/collections/{}/files/{{file_id}}", name),
            params_label: "?query params",
            params: simple_params(&[
                (
                    "token",
                    "String",
                    "Short-lived file token, used when the collection is protected.",
                ),
                (
                    "download",
                    "Bool",
                    "When true, the response is sent as an attachment.",
                ),
            ]),
            body_pretty: None,
            body_compact: None,
            body_kind: BodyKind::None,
            file_fields: Vec::new(),
            auth: true,
        });
    }

    actions
}

fn api_origin() -> String {
    let base = ApiClient::get_base_url();
    if base.starts_with("http://") || base.starts_with("https://") {
        if let Some(scheme_end) = base.find("://") {
            let rest = &base[scheme_end + 3..];
            if let Some(path_start) = rest.find('/') {
                return base[..scheme_end + 3 + path_start].to_string();
            }
        }
        return base.trim_end_matches('/').to_string();
    }

    if let Some(window) = web_sys::window() {
        if let Ok(origin) = window.location().origin() {
            return origin;
        }
    }

    "http://localhost:8989".to_string()
}

fn snippet_url(action: &ApiAction, origin: &str) -> String {
    let path = action
        .path
        .replace("{id}", "RECORD_ID")
        .replace("{file_id}", "FILE_ID");
    format!("{}{}", origin.trim_end_matches('/'), path)
}

fn authorization_header(auth: bool) -> Option<&'static str> {
    auth.then_some("Bearer <YOUR_TOKEN>")
}

fn curl_snippet(action: &ApiAction, origin: &str) -> String {
    let url = snippet_url(action, origin);
    let mut out = format!("# {}\n", action.title);

    if action.body_kind == BodyKind::Multipart {
        out.push_str(&format!("curl -X {} \"{}\"", action.method, url));
        if let Some(token) = authorization_header(action.auth) {
            out.push_str(&format!(" \\\n  -H \"Authorization: {}\"", token));
        }
        for field in &action.file_fields {
            out.push_str(&format!(" \\\n  -F \"{}=@/path/to/file\"", field));
        }
        return out;
    }

    out.push_str(&format!("curl -X {} \"{}\"", action.method, url));
    if action.body_kind == BodyKind::Json {
        out.push_str(" \\\n  -H \"Content-Type: application/json\"");
    }
    if let Some(token) = authorization_header(action.auth) {
        out.push_str(&format!(" \\\n  -H \"Authorization: {}\"", token));
    }
    if let Some(body) = &action.body_compact {
        out.push_str(&format!(" \\\n  -d '{}'", body));
    }
    out
}

fn js_snippet(action: &ApiAction, origin: &str) -> String {
    let url = snippet_url(action, origin);

    if action.body_kind == BodyKind::Multipart {
        let first_field = action
            .file_fields
            .first()
            .cloned()
            .unwrap_or_else(|| "file".to_string());
        let token_line = if action.auth {
            "    \"Authorization\": \"Bearer <YOUR_TOKEN>\",\n"
        } else {
            ""
        };
        return format!(
            "// {title}\nconst form = new FormData();\nform.append(\"{field}\", fileInput.files[0]);\n\nconst res = await fetch(\"{url}\", {{\n  method: \"{method}\",\n  headers: {{\n{token_line}  }},\n  body: form,\n}});\n\nif (!res.ok) {{\n  throw new Error(`Request failed: ${{res.status}}`);\n}}\n\nconst data = await res.json();",
            title = action.title,
            field = first_field,
            url = url,
            method = action.method,
            token_line = token_line,
        );
    }

    let mut headers = String::new();
    if action.body_kind == BodyKind::Json {
        headers.push_str("    \"Content-Type\": \"application/json\",\n");
    }
    if action.auth {
        headers.push_str("    \"Authorization\": \"Bearer <YOUR_TOKEN>\",\n");
    }

    let body_line = action
        .body_compact
        .as_ref()
        .map(|body| format!("\n  body: JSON.stringify({}),", body))
        .unwrap_or_default();

    format!(
        "// {title}\nconst res = await fetch(\"{url}\", {{\n  method: \"{method}\",\n  headers: {{\n{headers}  }},{body}\n}});\n\nif (!res.ok) {{\n  throw new Error(`Request failed: ${{res.status}}`);\n}}\n\nconst data = await res.json();",
        title = action.title,
        url = url,
        method = action.method,
        headers = headers,
        body = body_line,
    )
}

fn dart_snippet(action: &ApiAction, origin: &str) -> String {
    let url = snippet_url(action, origin);

    if action.body_kind == BodyKind::Multipart {
        let first_field = action
            .file_fields
            .first()
            .cloned()
            .unwrap_or_else(|| "file".to_string());
        let token_line = if action.auth {
            "request.headers['Authorization'] = 'Bearer <YOUR_TOKEN>';\n"
        } else {
            ""
        };
        return format!(
            "// {title}\nimport 'dart:convert';\nimport 'package:http/http.dart' as http;\n\nfinal request = http.MultipartRequest('{method}', Uri.parse('{url}'));\n{token_line}request.files.add(\n  await http.MultipartFile.fromPath('{field}', '/path/to/file'),\n);\n\nfinal streamed = await request.send();\nfinal res = await http.Response.fromStream(streamed);\n\nif (res.statusCode >= 400) {{\n  throw Exception('Request failed: ${{res.statusCode}}');\n}}\n\nfinal data = jsonDecode(res.body);",
            title = action.title,
            method = action.method,
            url = url,
            token_line = token_line,
            field = first_field,
        );
    }

    let dart_method = match action.method {
        "POST" => "post",
        "PATCH" => "patch",
        "PUT" => "put",
        "DELETE" => "delete",
        _ => "get",
    };

    let mut headers = String::new();
    if action.body_kind == BodyKind::Json {
        headers.push_str("    'Content-Type': 'application/json',\n");
    }
    if action.auth {
        headers.push_str("    'Authorization': 'Bearer <YOUR_TOKEN>',\n");
    }

    let body_arg = action
        .body_compact
        .as_ref()
        .map(|body| format!("  body: jsonEncode({}),\n", body))
        .unwrap_or_default();

    let args = if headers.is_empty() && body_arg.is_empty() {
        format!("  Uri.parse('{}'),\n", url)
    } else {
        format!(
            "  Uri.parse('{}'),\n  headers: {{\n{}  }},\n{}",
            url, headers, body_arg
        )
    };

    format!(
        "// {title}\nimport 'dart:convert';\nimport 'package:http/http.dart' as http;\n\nfinal res = await http.{method}(\n{args});\n\nif (res.statusCode >= 400) {{\n  throw Exception('Request failed: ${{res.statusCode}}');\n}}\n\nfinal data = jsonDecode(res.body);",
        title = action.title,
        method = dart_method,
        args = args,
    )
}

fn snippet_for(action: &ApiAction, lang: CodeLang, origin: &str) -> String {
    match lang {
        CodeLang::Js => js_snippet(action, origin),
        CodeLang::Dart => dart_snippet(action, origin),
        CodeLang::Curl => curl_snippet(action, origin),
    }
}

fn method_badge_class(method: &str) -> &'static str {
    match method {
        "GET" => "bg-primary-soft text-primary-theme border-primary-soft",
        "POST" => "bg-tertiary-soft text-on-surface-variant border-tertiary-soft",
        "PATCH" | "PUT" => "bg-secondary-soft text-secondary-theme border-secondary-soft",
        "DELETE" => "bg-error-soft text-error-theme border-error-soft",
        _ => "bg-surface-container-high text-on-surface-variant border-outline-variant",
    }
}

const CODE_KEYWORDS: &[&str] = &[
    "import", "from", "const", "let", "final", "await", "async", "new", "if", "else", "throw",
    "return", "true", "false", "null", "void", "class", "var", "package",
];

#[derive(Clone, Copy, PartialEq)]
enum TokenKind {
    Plain,
    Keyword,
    String,
    Number,
    Comment,
}

fn split_line_comment(line: &str) -> (&str, Option<&str>) {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') || trimmed.starts_with("//") {
        return ("", Some(line));
    }

    let mut in_string: Option<char> = None;
    let mut escaped = false;
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (idx, ch) = chars[i];
        if let Some(quote) = in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == quote {
                in_string = None;
            }
        } else if ch == '"' || ch == '\'' {
            in_string = Some(ch);
        } else if ch == '/' && i + 1 < chars.len() && chars[i + 1].1 == '/' {
            return (&line[..idx], Some(&line[idx..]));
        }
        i += 1;
    }

    (line, None)
}

fn tokenize_code(code: &str) -> Vec<(String, TokenKind)> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];

        if ch == '"' || ch == '\'' {
            let quote = ch;
            let mut value = String::new();
            value.push(ch);
            i += 1;
            while i < chars.len() {
                let current = chars[i];
                value.push(current);
                if current == '\\' && i + 1 < chars.len() {
                    i += 1;
                    value.push(chars[i]);
                } else if current == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            tokens.push((value, TokenKind::String));
        } else if ch.is_alphanumeric() || ch == '_' || ch == '$' {
            let mut value = String::new();
            while i < chars.len()
                && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '$')
            {
                value.push(chars[i]);
                i += 1;
            }
            let kind = if CODE_KEYWORDS.contains(&value.as_str()) {
                TokenKind::Keyword
            } else if value.chars().all(|c| c.is_ascii_digit()) {
                TokenKind::Number
            } else {
                TokenKind::Plain
            };
            tokens.push((value, kind));
        } else {
            tokens.push((ch.to_string(), TokenKind::Plain));
            i += 1;
        }
    }

    tokens
}

fn token_class(kind: TokenKind) -> &'static str {
    match kind {
        TokenKind::Plain => "text-inverse-on-surface",
        TokenKind::Keyword => "text-[#ffb4a6] font-semibold",
        TokenKind::String => "text-[#f5c98b]",
        TokenKind::Number => "text-[#a5d6a7]",
        TokenKind::Comment => "text-inverse-on-surface/40 italic",
    }
}

fn render_code_line(line: &str) -> Html {
    if line.is_empty() {
        return html! { <div class="h-[1.45em]">{ "" }</div> };
    }

    let (code, comment) = split_line_comment(line);
    let tokens = tokenize_code(code);

    html! {
        <div class="whitespace-pre">
            { for tokens.into_iter().map(|(value, kind)| html! {
                <span class={token_class(kind)}>{ value }</span>
            }) }
            if let Some(comment) = comment {
                <span class={token_class(TokenKind::Comment)}>{ comment }</span>
            }
        </div>
    }
}

fn lang_label(lang: CodeLang) -> &'static str {
    match lang {
        CodeLang::Js => "JavaScript",
        CodeLang::Dart => "Dart",
        CodeLang::Curl => "curl",
    }
}

fn group_label(group: ApiGroup) -> &'static str {
    match group {
        ApiGroup::Records => "Records",
        ApiGroup::Auth => "Auth",
        ApiGroup::Files => "Files",
    }
}

#[function_component(ApiPreviewDrawer)]
pub fn api_preview_drawer(props: &ApiPreviewDrawerProps) -> Html {
    let actions = build_actions(&props.collection);
    let active_id = use_state(|| {
        actions
            .first()
            .map(|action| action.id.to_string())
            .unwrap_or_default()
    });
    let active_lang = use_state(|| CodeLang::Js);
    let copied = use_state(|| false);
    let expanded_details = use_state(HashSet::<String>::new);

    // Close on Escape, like the app's other overlays.
    {
        let on_close = props.on_close.clone();
        use_effect_with((), move |_| {
            let listener = web_sys::window().map(|window| {
                gloo_events::EventListener::new(&window, "keydown", move |event| {
                    if let Some(event) = event.dyn_ref::<web_sys::KeyboardEvent>() {
                        if event.key() == "Escape" {
                            on_close.emit(());
                        }
                    }
                })
            });
            move || drop(listener)
        });
    }

    let active = actions
        .iter()
        .find(|action| action.id == active_id.as_str())
        .or_else(|| actions.first());

    let Some(active) = active else {
        return html! {};
    };

    let origin = api_origin();
    let snippet = snippet_for(active, *active_lang, &origin);

    let on_backdrop_click = {
        let on_close = props.on_close.clone();
        Callback::from(move |_| on_close.emit(()))
    };

    let on_drawer_click = Callback::from(|e: MouseEvent| {
        e.stop_propagation();
    });

    let on_copy = {
        let copied = copied.clone();
        let text = snippet.clone();
        Callback::from(move |_| {
            if let Some(window) = web_sys::window() {
                let _ = window.navigator().clipboard().write_text(&text);
                copied.set(true);
                let copied_reset = copied.clone();
                gloo_timers::callback::Timeout::new(2000, move || {
                    copied_reset.set(false);
                })
                .forget();
            }
        })
    };

    let code_lines: Vec<Html> = snippet.split('\n').map(render_code_line).collect();

    let groups = [ApiGroup::Records, ApiGroup::Auth, ApiGroup::Files];

    html! {
        <div
            onclick={on_backdrop_click}
            class="absolute inset-0 drawer-mask z-40 flex justify-end"
            role="dialog"
            aria-modal="true"
            aria-label="API preview"
        >
            <div
                onclick={on_drawer_click}
                class="bg-surface w-[1100px] max-w-[92%] h-full shadow-2xl flex flex-col overflow-hidden border-l border-outline-variant animate-slide-in-right duration-300 relative"
            >
                // Header
                <div class="px-6 py-4 border-b border-outline-variant flex items-center justify-between bg-surface-container-low shrink-0">
                    <div class="flex items-center gap-3">
                        <div class="w-9 h-9 rounded-xl bg-primary-soft text-primary-theme flex items-center justify-center">
                            <span class="material-symbols-outlined text-xl">{"api"}</span>
                        </div>
                        <div>
                            <h3 class="font-bold text-on-surface text-lg">{"API preview"}</h3>
                            <p class="font-label-xs text-label-xs text-on-surface-variant">
                                { format!("{} · {} endpoints", props.collection.name, actions.len()) }
                            </p>
                        </div>
                    </div>
                    <button
                        onclick={let cb = props.on_close.clone(); move |_| cb.emit(())}
                        class="p-1.5 hover:bg-surface-container-high rounded-full transition-colors text-on-surface-variant cursor-pointer"
                        aria-label="Close API preview"
                    >
                        <span class="material-symbols-outlined">{"close"}</span>
                    </button>
                </div>

                <div class="flex flex-1 min-h-0">
                    // Method navigation
                    <aside class="w-60 shrink-0 border-r border-outline-variant bg-surface-container-low overflow-y-auto custom-scrollbar p-3">
                        {
                            for groups.iter().filter_map(|group| {
                                let group_actions: Vec<&ApiAction> = actions
                                    .iter()
                                    .filter(|action| action.group == *group)
                                    .collect();
                                if group_actions.is_empty() {
                                    return None;
                                }
                                Some(html! {
                                    <div class="mb-2">
                                        <div class="px-3 pt-2 pb-1.5 font-label-xs text-[10px] uppercase tracking-widest text-subtle">
                                            { group_label(*group) }
                                        </div>
                                        {
                                            for group_actions.into_iter().map(|action| {
                                                let is_active = action.id == active.id;
                                                let action_id = action.id.to_string();
                                                let on_click = {
                                                    let active_id = active_id.clone();
                                                    let copied = copied.clone();
                                                    Callback::from(move |_| {
                                                        copied.set(false);
                                                        active_id.set(action_id.clone());
                                                    })
                                                };
                                                html! {
                                                    <button
                                                        onclick={on_click}
                                                        class={classes!(
                                                            "w-full", "text-left", "px-3", "py-2", "rounded-lg",
                                                            "font-body-sm", "text-body-sm", "transition-colors",
                                                            "border", "mb-0.5", "cursor-pointer",
                                                            if is_active {
                                                                "bg-primary-soft text-primary-theme font-bold border-primary-soft"
                                                            } else {
                                                                "text-on-surface-variant hover:bg-surface-container-high hover:text-on-surface border-transparent"
                                                            }
                                                        )}
                                                    >
                                                        { &action.label }
                                                    </button>
                                                }
                                            })
                                        }
                                    </div>
                                })
                            })
                        }
                    </aside>

                    // Endpoint details
                    <section class="flex-1 min-w-0 overflow-y-auto custom-scrollbar bg-surface-container-lowest">
                        <div class="px-8 pt-6 pb-4">
                            <h4 class="text-headline-md font-headline-md text-on-surface">{ &active.title }</h4>
                            <p class="mt-1.5 text-body-sm font-body-sm text-on-surface-variant">{ &active.description }</p>
                        </div>

                        // Language tabs + copy
                        <div class="px-8 flex items-center justify-between border-b border-outline-variant">
                            <div class="flex items-center gap-1">
                                {
                                    for [CodeLang::Js, CodeLang::Dart, CodeLang::Curl].iter().map(|lang| {
                                        let lang_value = *lang;
                                        let is_active = *active_lang == lang_value;
                                        let on_click = {
                                            let active_lang = active_lang.clone();
                                            let copied = copied.clone();
                                            Callback::from(move |_| {
                                                copied.set(false);
                                                active_lang.set(lang_value);
                                            })
                                        };
                                        html! {
                                            <button
                                                onclick={on_click}
                                                class={classes!(
                                                    "px-3", "py-2.5", "-mb-px", "font-label-xs", "text-label-xs",
                                                    "border-b-2", "transition-colors", "cursor-pointer",
                                                    if is_active {
                                                        "border-primary text-primary-theme font-bold"
                                                    } else {
                                                        "border-transparent text-on-surface-variant hover:text-on-surface"
                                                    }
                                                )}
                                            >
                                                { lang_label(lang_value) }
                                            </button>
                                        }
                                    })
                                }
                            </div>
                            <button
                                onclick={on_copy}
                                class="px-3 py-1.5 rounded-lg border border-outline-variant hover:bg-surface-container-high transition-colors font-label-xs text-label-xs flex items-center gap-1.5 text-on-surface cursor-pointer"
                            >
                                <span class="material-symbols-outlined text-sm">
                                    { if *copied { "check" } else { "content_copy" } }
                                </span>
                                { if *copied { "Copied!" } else { "Copy" } }
                            </button>
                        </div>

                        // Code snippet
                        <div class="px-8 pt-5 pb-6">
                            <div class="rounded-xl border border-soft overflow-hidden bg-inverse-surface shadow-inner">
                                <div class="px-5 py-4 overflow-x-auto custom-scrollbar font-code-md text-code-md leading-relaxed select-text">
                                    { for code_lines }
                                </div>
                            </div>
                            <div class="mt-2 text-right font-label-xs text-label-xs text-muted">
                                { format!("{} snippet", lang_label(*active_lang)) }
                            </div>
                        </div>

                        // API details
                        <div class="px-8 pb-8">
                            <h5 class="font-label-xs text-label-xs uppercase tracking-widest text-on-surface-variant mb-3">
                                {"API details"}
                            </h5>

                            <div class="border border-outline-variant rounded-xl overflow-hidden">
                                <div class="bg-primary-faint border-b border-outline-variant px-4 py-3 flex items-center gap-3">
                                    <span class={classes!(
                                        "px-2.5", "py-1", "rounded", "border", "font-label-xs", "text-label-xs",
                                        "font-bold", "uppercase", "tracking-wider", "shrink-0",
                                        method_badge_class(active.method)
                                    )}>
                                        { active.method }
                                    </span>
                                    <span class="font-code-md text-code-md text-on-surface break-all">{ &active.path }</span>
                                </div>

                                if active.params.is_empty() {
                                    <div class="px-4 py-5 text-body-sm font-body-sm text-muted">
                                        {"This endpoint does not require any parameters."}
                                    </div>
                                } else {
                                    <table class="w-full text-left border-collapse">
                                        <thead class="bg-surface-container-low">
                                            <tr class="border-b border-outline-variant">
                                                <th class="px-4 py-2.5 font-label-xs text-[10px] uppercase tracking-widest text-on-surface-variant">
                                                    { active.params_label }
                                                </th>
                                                <th class="px-4 py-2.5 font-label-xs text-[10px] uppercase tracking-widest text-on-surface-variant w-24">
                                                    {"Type"}
                                                </th>
                                                <th class="px-4 py-2.5 font-label-xs text-[10px] uppercase tracking-widest text-on-surface-variant">
                                                    {"Description"}
                                                </th>
                                            </tr>
                                        </thead>
                                        <tbody>
                                            {
                                                for active.params.iter().enumerate().map(|(idx, param)| {
                                                    let detail_key = format!("{}::{}", active.id, idx);
                                                    let is_expanded = expanded_details.contains(&detail_key);
                                                    let on_toggle_detail = {
                                                        let expanded_details = expanded_details.clone();
                                                        let detail_key = detail_key.clone();
                                                        Callback::from(move |_| {
                                                            let mut next = (*expanded_details).clone();
                                                            if !next.insert(detail_key.clone()) {
                                                                next.remove(&detail_key);
                                                            }
                                                            expanded_details.set(next);
                                                        })
                                                    };
                                                    html! {
                                                        <tr class="border-b border-soft last:border-b-0 align-top">
                                                            <td class="px-4 py-3 whitespace-nowrap">
                                                                <span class="font-code-md text-code-md text-on-surface">{ &param.name }</span>
                                                                if param.required {
                                                                    <span class="ml-2 px-1.5 py-0.5 rounded bg-primary-soft text-primary-theme text-[9px] font-bold uppercase tracking-wider">
                                                                        {"required"}
                                                                    </span>
                                                                }
                                                            </td>
                                                            <td class="px-4 py-3">
                                                                <span class="inline-block px-2 py-0.5 rounded bg-surface-container-high text-on-surface-variant font-label-xs text-[10px] font-bold uppercase tracking-wider">
                                                                    { &param.param_type }
                                                                </span>
                                                            </td>
                                                            <td class="px-4 py-3 text-body-sm font-body-sm text-on-surface-variant">
                                                                <p>{ &param.description }</p>
                                                                if let Some(details) = &param.details {
                                                                    <button
                                                                        onclick={on_toggle_detail}
                                                                        class="mt-1.5 inline-flex items-center gap-1 font-label-xs text-label-xs text-primary-theme hover:underline cursor-pointer"
                                                                    >
                                                                        <span class="material-symbols-outlined text-[14px]">
                                                                            { if is_expanded { "expand_less" } else { "expand_more" } }
                                                                        </span>
                                                                        { if is_expanded { "Hide details" } else { "Show details" } }
                                                                    </button>
                                                                    if is_expanded {
                                                                        <pre class="mt-2 bg-surface-container-low border border-soft rounded-lg p-3 font-code-md text-code-md text-on-surface whitespace-pre-wrap break-all">
                                                                            { details }
                                                                        </pre>
                                                                    }
                                                                }
                                                            </td>
                                                        </tr>
                                                    }
                                                })
                                            }
                                        </tbody>
                                    </table>
                                }
                            </div>

                            if let Some(body) = &active.body_pretty {
                                <div class="mt-4">
                                    <div class="flex items-center justify-between mb-2">
                                        <h5 class="font-label-xs text-label-xs uppercase tracking-widest text-on-surface-variant">
                                            {"Request body"}
                                        </h5>
                                        <span class="font-code-md text-code-md text-muted">
                                            {"application/json"}
                                        </span>
                                    </div>
                                    <pre class="bg-surface-container-low border border-soft rounded-xl p-4 font-code-md text-code-md text-on-surface overflow-x-auto custom-scrollbar whitespace-pre select-text">
                                        { body }
                                    </pre>
                                </div>
                            }
                        </div>
                    </section>
                </div>
            </div>
        </div>
    }
}
