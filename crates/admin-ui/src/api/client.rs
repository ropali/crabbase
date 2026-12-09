use crate::models::{
    collection::{
        Collection, CollectionListResponse, CreateCollectionRequest, Record, RecordsResponse,
    },
    record::{CreateRecordRequest, UpdateRecordRequest},
};
use gloo_net::http::{Request, RequestBuilder, Response};
use std::sync::Mutex;

static TOKEN: Mutex<Option<String>> = Mutex::new(None);
static BASE_URL: Mutex<Option<String>> = Mutex::new(None);

struct CachedFileToken {
    token: String,
    expires_at_ms: f64,
}

static FILE_TOKEN: Mutex<Option<CachedFileToken>> = Mutex::new(None);

/// Maximum number of characters of a non-JSON error body kept in a message.
const MAX_ERROR_BODY_CHARS: usize = 300;

/// Turns an API error response into a short, human-readable message.
///
/// The API returns `{ "code": ..., "message": ..., "details": ... }`. Showing
/// that raw JSON (or a whole HTML error page) in the admin UI is noise, so pull
/// out the message and useful field context and fall back to the status code
/// only when the body is not the expected JSON.
fn format_api_error(status: u16, body: &str) -> String {
    let trimmed = body.trim();

    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if let Some(message) = value.get("message").and_then(|m| m.as_str())
            && !message.trim().is_empty()
        {
            let field = value
                .get("details")
                .and_then(|details| details.get("field"))
                .and_then(|field| field.as_str())
                .map(str::trim)
                .filter(|field| !field.is_empty());

            // Validation messages already name the offending field; only add
            // it when the server left it out of the text.
            if let Some(field) = field
                && !message
                    .to_ascii_lowercase()
                    .contains(&field.to_ascii_lowercase())
            {
                return format!("{field}: {message}");
            }

            return message.to_string();
        }

        if let Some(code) = value.get("code").and_then(|code| code.as_str()) {
            return format!("Request failed (HTTP {status}, {code})");
        }
    }

    if trimmed.is_empty() {
        format!("Request failed with HTTP status {status}")
    } else {
        format!(
            "Request failed with HTTP status {status}: {}",
            truncate_chars(trimmed, MAX_ERROR_BODY_CHARS)
        )
    }
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut truncated: String = text.chars().take(max).collect();
    truncated.push('…');
    truncated
}

pub struct ApiClient {
    base_url: String,
    token: Option<String>,
}

fn get_local_storage() -> Option<web_sys::Storage> {
    web_sys::window()
        .and_then(|w| w.local_storage().ok())
        .flatten()
}

fn get_session_storage() -> Option<web_sys::Storage> {
    web_sys::window()
        .and_then(|w| w.session_storage().ok())
        .flatten()
}

impl Default for ApiClient {
    fn default() -> Self {
        Self::new(Self::get_base_url(), Self::get_token())
    }
}

impl ApiClient {
    pub fn set_base_url(url: String) {
        if let Ok(mut guard) = BASE_URL.lock() {
            *guard = Some(url.clone());
        }
        if let Some(storage) = get_local_storage() {
            let _ = storage.set_item("crabbase_api_url", &url);
        }
    }

    pub fn get_base_url() -> String {
        // 1. Check in-memory override
        if let Ok(guard) = BASE_URL.lock()
            && let Some(ref url) = *guard
            && !url.trim().is_empty()
        {
            return url.clone();
        }

        // 2. Check localStorage override ("crabbase_api_url")
        if let Some(storage) = get_local_storage()
            && let Ok(Some(url)) = storage.get_item("crabbase_api_url")
            && !url.trim().is_empty()
        {
            return url;
        }

        // 3. Check window global property window.CRABBASE_API_URL
        if let Some(window) = web_sys::window()
            && let Ok(val) = js_sys::Reflect::get(&window, &"CRABBASE_API_URL".into())
            && let Some(url) = val.as_string()
            && !url.trim().is_empty()
        {
            return url;
        }

        // 4. Check compile-time environment variable CRABBASE_API_URL
        if let Some(env_url) = option_env!("CRABBASE_API_URL")
            && !env_url.trim().is_empty()
        {
            return env_url.to_string();
        }

        // 5. Default fallback
        "/api".to_string()
    }

    pub fn set_token(token: Option<String>) {
        if token.is_none() {
            Self::clear_file_token();
        }
        if let Ok(mut guard) = TOKEN.lock() {
            *guard = token.clone();
        }
        if let Some(storage) = get_session_storage() {
            if let Some(ref t) = token {
                let _ = storage.set_item("crabbase_token", t);
            } else {
                let _ = storage.remove_item("crabbase_token");
            }
        }
    }

    pub fn get_token() -> Option<String> {
        let in_mem = TOKEN.lock().ok().and_then(|guard| guard.clone());
        if in_mem.is_some() {
            return in_mem;
        }

        if let Some(storage) = get_session_storage()
            && let Ok(Some(t)) = storage.get_item("crabbase_token")
        {
            if let Ok(mut guard) = TOKEN.lock() {
                *guard = Some(t.clone());
            }
            return Some(t);
        }
        None
    }

    /// Returns a cached file download token when it is still valid.
    pub fn cached_file_token() -> Option<String> {
        FILE_TOKEN.lock().ok().and_then(|guard| {
            guard
                .as_ref()
                .filter(|cached| cached.expires_at_ms > js_sys::Date::now())
                .map(|cached| cached.token.clone())
        })
    }

    pub fn clear_file_token() {
        if let Ok(mut guard) = FILE_TOKEN.lock() {
            *guard = None;
        }
    }

    /// Fetches a short-lived file token once and reuses it until shortly before
    /// expiry. Protected file URLs must carry this token as `?token=`.
    pub async fn get_file_token(&self) -> Result<String, gloo_net::Error> {
        if let Some(token) = Self::cached_file_token() {
            return Ok(token);
        }

        let res = self.request("POST", "/files/token").send().await?;
        let body = Self::check_response(res)
            .await?
            .json::<serde_json::Value>()
            .await?;

        let token = body
            .get("token")
            .and_then(|value| value.as_str())
            .map(str::to_string)
            .ok_or_else(|| {
                gloo_net::Error::GlooError(format!("No file token found in response: {body}"))
            })?;
        let expires_in = body
            .get("expiresIn")
            .and_then(|value| value.as_u64())
            .unwrap_or(180);

        if let Ok(mut guard) = FILE_TOKEN.lock() {
            *guard = Some(CachedFileToken {
                token: token.clone(),
                expires_at_ms: js_sys::Date::now() + expires_in.saturating_sub(15) as f64 * 1000.0,
            });
        }

        Ok(token)
    }

    pub fn handle_401() {
        Self::set_token(None);
        if let Some(window) = web_sys::window() {
            if let Ok(history) = window.history() {
                let _ = history.push_state_with_url(
                    &web_sys::wasm_bindgen::JsValue::NULL,
                    "",
                    Some("/login"),
                );
            }
            if let Ok(event) = web_sys::Event::new("crabbase_401_unauthorized") {
                let _ = window.dispatch_event(&event);
            }
        }
    }

    async fn check_response(response: Response) -> Result<Response, gloo_net::Error> {
        if response.status() == 401 {
            Self::handle_401();
            let text = response.text().await.unwrap_or_default();
            return Err(gloo_net::Error::GlooError(format_api_error(401, &text)));
        }
        if !response.ok() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            return Err(gloo_net::Error::GlooError(format_api_error(status, &text)));
        }

        // A 200 carrying HTML is the SPA fallback answering for an API route,
        // i.e. the server is older than this bundle. Say so here instead of
        // letting `.json()` fail with "expected value at line 1 column 1".
        let content_type = response.headers().get("content-type").unwrap_or_default();
        if content_type.contains("text/html") {
            return Err(gloo_net::Error::GlooError(format!(
                "{} returned HTML instead of JSON. The server is probably running an \
                 older build than the admin UI.",
                response.url()
            )));
        }

        Ok(response)
    }

    pub fn new(base_url: String, token: Option<String>) -> Self {
        let final_base_url = if base_url.trim().is_empty() {
            Self::get_base_url()
        } else {
            base_url
        };
        let active_token = token.or_else(Self::get_token);
        if let Some(ref t) = active_token {
            Self::set_token(Some(t.clone()));
        }
        Self {
            base_url: final_base_url,
            token: active_token,
        }
    }

    fn request(&self, method: &str, path: &str) -> RequestBuilder {
        let base = self.base_url.trim_end_matches('/');
        let formatted_path = if path.starts_with('/') {
            path.to_string()
        } else {
            format!("/{}", path)
        };
        let url = format!("{}{}", base, formatted_path);
        let mut req = match method {
            "GET" => Request::get(&url),
            "POST" => Request::post(&url),
            "PATCH" => Request::patch(&url),
            "DELETE" => Request::delete(&url),
            _ => Request::get(&url),
        };

        let active_token = Self::get_token().or_else(|| self.token.clone());
        if let Some(ref jwt) = active_token {
            req = req.header("Authorization", &format!("Bearer {}", jwt));
        }
        req
    }

    pub async fn create_collection(
        &self,
        body: CreateCollectionRequest,
    ) -> Result<Collection, gloo_net::Error> {
        let res = self
            .request("POST", "/collections")
            .json(&body)?
            .send()
            .await?;
        Self::check_response(res).await?.json::<Collection>().await
    }

    pub async fn get_collections(&self) -> Result<CollectionListResponse, gloo_net::Error> {
        let res = self.request("GET", "/collections").send().await?;
        Self::check_response(res)
            .await?
            .json::<CollectionListResponse>()
            .await
    }

    pub async fn get_collection_by_name(&self, name: &str) -> Result<Collection, gloo_net::Error> {
        let res = self
            .request("GET", &format!("/collections/{}", name))
            .send()
            .await?;
        Self::check_response(res).await?.json::<Collection>().await
    }

    pub async fn get_record(
        &self,
        collection_name: &str,
        id: &str,
    ) -> Result<Record, gloo_net::Error> {
        let url = format!("/collections/{}/records/{}", collection_name, id);
        let res = self.request("GET", &url).send().await?;
        Self::check_response(res).await?.json::<Record>().await
    }

    pub async fn get_records(
        &self,
        collection_name: &str,
        page: Option<usize>,
        per_page: Option<usize>,
        filter: Option<&str>,
        sort: Option<&str>,
    ) -> Result<RecordsResponse, gloo_net::Error> {
        let mut url = format!("/collections/{}/records", collection_name);
        let mut query = Vec::new();
        if let Some(p) = page {
            query.push(format!("page={}", p));
        }
        if let Some(pp) = per_page {
            query.push(format!("per_page={}", pp));
        }
        if let Some(f) = filter {
            let trimmed = f.trim();
            if !trimmed.is_empty() {
                let encoded: String = js_sys::encode_uri_component(trimmed).into();
                query.push(format!("filter={}", encoded));
            }
        }
        if let Some(s) = sort {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                let encoded: String = js_sys::encode_uri_component(trimmed).into();
                query.push(format!("sort={}", encoded));
            }
        }
        if !query.is_empty() {
            url = format!("{}?{}", url, query.join("&"));
        }

        let res = self.request("GET", &url).send().await?;
        Self::check_response(res)
            .await?
            .json::<RecordsResponse>()
            .await
    }

    pub async fn delete_record(
        &self,
        collection_name: &str,
        id: &str,
    ) -> Result<serde_json::Value, gloo_net::Error> {
        let url = format!("/collections/{}/records/{}", collection_name, id);
        let res = self.request("DELETE", &url).send().await?;
        Self::check_response(res)
            .await?
            .json::<serde_json::Value>()
            .await
    }

    pub async fn create_record(
        &self,
        collection_name: &str,
        body: CreateRecordRequest,
    ) -> Result<serde_json::Value, gloo_net::Error> {
        let url = format!("/collections/{}/records", collection_name);
        let res = self.request("POST", &url).json(&body)?.send().await?;
        Self::check_response(res)
            .await?
            .json::<serde_json::Value>()
            .await
    }

    pub async fn update_record(
        &self,
        collection_name: &str,
        id: &str,
        body: UpdateRecordRequest,
    ) -> Result<serde_json::Value, gloo_net::Error> {
        let url = format!("/collections/{}/records/{}", collection_name, id);
        let res = self.request("PATCH", &url).json(&body)?.send().await?;
        Self::check_response(res)
            .await?
            .json::<serde_json::Value>()
            .await
    }

    pub async fn update_collection(
        &self,
        name: &str,
        body: crate::models::collection::UpdateCollectionRequest,
    ) -> Result<crate::models::collection::Collection, gloo_net::Error> {
        let url = format!("/collections/{}", name);
        let res = self.request("PATCH", &url).json(&body)?.send().await?;
        Self::check_response(res)
            .await?
            .json::<crate::models::collection::Collection>()
            .await
    }

    pub async fn delete_collection(
        &self,
        name: &str,
    ) -> Result<serde_json::Value, gloo_net::Error> {
        let url = format!("/collections/{}", name);
        let res = self.request("DELETE", &url).send().await?;
        Self::check_response(res)
            .await?
            .json::<serde_json::Value>()
            .await
    }

    pub async fn truncate_collection(
        &self,
        name: &str,
    ) -> Result<serde_json::Value, gloo_net::Error> {
        let url = format!("/collections/{}/truncate", name);
        let res = self.request("POST", &url).send().await?;
        Self::check_response(res)
            .await?
            .json::<serde_json::Value>()
            .await
    }

    pub async fn login(
        &self,
        collection: &str,
        email: &str,
        password: &str,
    ) -> Result<String, gloo_net::Error> {
        let url = format!("/auth/{}/login", collection);
        let body = serde_json::json!({
            "email": email,
            "password": password,
        });

        let res = Request::post(&format!("{}{}", self.base_url, url))
            .json(&body)?
            .send()
            .await?;
        let response = Self::check_response(res).await?;

        let login_res = response.json::<serde_json::Value>().await?;
        let token = login_res
            .get("tokens")
            .and_then(|t| t.get("accessToken"))
            .and_then(|t| t.as_str())
            .or_else(|| login_res.get("token").and_then(|t| t.as_str()))
            .or_else(|| login_res.get("accessToken").and_then(|t| t.as_str()))
            .map(|t| t.to_string())
            .ok_or_else(|| {
                gloo_net::Error::GlooError(format!("No token found in response: {}", login_res))
            })?;

        Self::clear_file_token();
        Self::set_token(Some(token.clone()));
        Ok(token)
    }

    pub async fn forget_password(
        &self,
        collection: &str,
        email: &str,
    ) -> Result<serde_json::Value, gloo_net::Error> {
        let url = format!("/auth/{}/forget-password", collection);
        let body = serde_json::json!({
            "email": email,
        });

        let res = self.request("POST", &url).json(&body)?.send().await?;
        let response = Self::check_response(res).await?;
        response.json::<serde_json::Value>().await
    }

    pub async fn reset_password(
        &self,
        collection: &str,
        email: &str,
        otp: u32,
        new_pwd: &str,
    ) -> Result<serde_json::Value, gloo_net::Error> {
        let url = format!("/auth/{}/reset-password", collection);
        let body = serde_json::json!({
            "email": email,
            "otp": otp,
            "new_pwd": new_pwd,
        });

        let res = self.request("POST", &url).json(&body)?.send().await?;
        let response = Self::check_response(res).await?;
        response.json::<serde_json::Value>().await
    }
    pub async fn get_mail_settings(&self) -> Result<serde_json::Value, gloo_net::Error> {
        let res = self.request("GET", "/settings/mail").send().await?;
        Self::check_response(res)
            .await?
            .json::<serde_json::Value>()
            .await
    }

    pub async fn save_mail_settings(&self, body: serde_json::Value) -> Result<(), gloo_net::Error> {
        let res = self
            .request("POST", "/settings/mail")
            .json(&body)?
            .send()
            .await?;
        Self::check_response(res).await?;
        Ok(())
    }

    pub async fn get_email_templates(&self) -> Result<serde_json::Value, gloo_net::Error> {
        let res = self
            .request("GET", "/settings/email-templates")
            .send()
            .await?;
        Self::check_response(res)
            .await?
            .json::<serde_json::Value>()
            .await
    }

    pub async fn save_email_templates(
        &self,
        body: serde_json::Value,
    ) -> Result<(), gloo_net::Error> {
        let res = self
            .request("POST", "/settings/email-templates")
            .json(&body)?
            .send()
            .await?;
        Self::check_response(res).await?;
        Ok(())
    }

    pub async fn get_app_settings(&self) -> Result<Option<serde_json::Value>, gloo_net::Error> {
        let res = self.request("GET", "/settings/app").send().await?;
        if res.status() == 204 {
            return Ok(None);
        }
        let data = Self::check_response(res)
            .await?
            .json::<serde_json::Value>()
            .await?;
        Ok(Some(data))
    }

    pub async fn save_app_settings(&self, body: serde_json::Value) -> Result<(), gloo_net::Error> {
        let res = self
            .request("POST", "/settings/app")
            .json(&body)?
            .send()
            .await?;
        Self::check_response(res).await?;
        Ok(())
    }

    pub async fn get_storage_settings(&self) -> Result<Option<serde_json::Value>, gloo_net::Error> {
        let res = self.request("GET", "/settings/storage").send().await?;
        if res.status() == 204 {
            return Ok(None);
        }
        let data = Self::check_response(res)
            .await?
            .json::<serde_json::Value>()
            .await?;
        Ok(Some(data))
    }

    pub async fn save_storage_settings(
        &self,
        body: serde_json::Value,
    ) -> Result<(), gloo_net::Error> {
        let res = self
            .request("POST", "/settings/storage")
            .json(&body)?
            .send()
            .await?;
        Self::check_response(res).await?;
        Ok(())
    }

    pub async fn get_backup_settings(&self) -> Result<serde_json::Value, gloo_net::Error> {
        let res = self.request("GET", "/settings/backups").send().await?;
        Self::check_response(res)
            .await?
            .json::<serde_json::Value>()
            .await
    }

    pub async fn save_backup_settings(
        &self,
        body: serde_json::Value,
    ) -> Result<(), gloo_net::Error> {
        let res = self
            .request("POST", "/settings/backups")
            .json(&body)?
            .send()
            .await?;
        Self::check_response(res).await?;
        Ok(())
    }

    pub async fn upload_files(
        &self,
        collection: &str,
        form_data: web_sys::FormData,
    ) -> Result<Vec<String>, gloo_net::Error> {
        let res = self
            .request("POST", &format!("/collections/{collection}/records/upload"))
            .body(form_data)?
            .send()
            .await?;
        let json = Self::check_response(res)
            .await?
            .json::<serde_json::Value>()
            .await?;

        let extract = |value: Option<&serde_json::Value>| -> Vec<String> {
            let Some(arr) = value.and_then(|v| v.as_array()) else {
                return Vec::new();
            };
            arr.iter()
                .filter_map(|item| {
                    let id = item
                        .get("id")
                        .and_then(|v| v.as_str())
                        .or_else(|| item.get("key").and_then(|v| v.as_str()))
                        .or_else(|| item.as_str())?;
                    let trimmed = id.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.to_string())
                    }
                })
                .collect()
        };

        let ids = extract(json.get("files"));

        if ids.is_empty() {
            return Err(gloo_net::Error::GlooError(
                "Upload succeeded but no file id or storage key was returned".into(),
            ));
        }

        Ok(ids)
    }

    pub async fn upload_file(
        &self,
        collection: &str,
        form_data: web_sys::FormData,
    ) -> Result<String, gloo_net::Error> {
        self.upload_files(collection, form_data)
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| {
                gloo_net::Error::GlooError(
                    "Upload succeeded but no file id or storage key was returned".into(),
                )
            })
    }

    /// Appends a file token (and optionally `download=1`) to a file URL.
    pub fn with_file_token(url: String, token: Option<&str>, download: bool) -> String {
        let Some(token) = token.filter(|value| !value.trim().is_empty()) else {
            return url;
        };

        let mut url = url;
        let mut separator = if url.contains('?') { '&' } else { '?' };
        if download {
            url.push(separator);
            url.push_str("download=1");
            separator = '&';
        }
        url.push(separator);
        url.push_str("token=");
        let encoded: String = js_sys::encode_uri_component(token).into();
        url.push_str(&encoded);
        url
    }

    // ========================================================
    // Backups
    // ========================================================

    pub async fn list_backups(
        &self,
    ) -> Result<crate::models::backup::BackupListResponse, gloo_net::Error> {
        let res = self.request("GET", "/backups").send().await?;
        Self::check_response(res).await?.json().await
    }

    pub async fn create_backup(&self) -> Result<serde_json::Value, gloo_net::Error> {
        let res = self.request("POST", "/backups").send().await?;
        Self::check_response(res).await?.json().await
    }

    pub async fn delete_backup(&self, id: &str) -> Result<(), gloo_net::Error> {
        let res = self
            .request("DELETE", &format!("/backups/{id}"))
            .send()
            .await?;
        Self::check_response(res).await?;
        Ok(())
    }

    pub async fn download_backup(&self, id: &str) -> Result<Vec<u8>, gloo_net::Error> {
        let res = self
            .request("GET", &format!("/backups/{id}/download"))
            .send()
            .await?;
        Self::check_response(res).await?.binary().await
    }

    // ========================================================
    // Crons
    // ========================================================

    pub async fn list_crons(&self) -> Result<Vec<crate::models::backup::Cron>, gloo_net::Error> {
        let res = self.request("GET", "/crons").send().await?;
        Self::check_response(res).await?.json().await
    }

    pub async fn update_cron(
        &self,
        id: &str,
        schedule: Option<&str>,
        enabled: Option<bool>,
    ) -> Result<serde_json::Value, gloo_net::Error> {
        let body = serde_json::json!({
            "schedule": schedule,
            "enabled": enabled,
        });

        let res = self
            .request("PATCH", &format!("/crons/{id}"))
            .json(&body)?
            .send()
            .await?;
        Self::check_response(res).await?.json().await
    }

    pub async fn run_cron(&self, id: &str) -> Result<serde_json::Value, gloo_net::Error> {
        let res = self
            .request("POST", &format!("/crons/{id}/run"))
            .send()
            .await?;
        Self::check_response(res).await?.json().await
    }

    // ========================================================
    // Activity logs
    // ========================================================

    pub async fn list_logs(
        &self,
        page: i64,
        per_page: i64,
        level: &str,
        range: &str,
        search: &str,
        superusers: bool,
    ) -> Result<crate::models::log::LogListResponse, gloo_net::Error> {
        let mut url =
            format!("/logs?page={page}&per_page={per_page}&range={range}&superusers={superusers}");

        let query = search.trim();
        if !query.is_empty() {
            let encoded: String = js_sys::encode_uri_component(query).into();
            url.push_str(&format!("&search={encoded}"));
        }

        if !level.eq_ignore_ascii_case("all") {
            url.push_str(&format!("&level={level}"));
        }

        let res = self.request("GET", &url).send().await?;
        Self::check_response(res).await?.json().await
    }

    pub async fn get_log_stats(
        &self,
        range: &str,
    ) -> Result<crate::models::log::LogStatsResponse, gloo_net::Error> {
        let res = self
            .request("GET", &format!("/logs/stats?range={range}"))
            .send()
            .await?;
        Self::check_response(res).await?.json().await
    }
}

#[cfg(test)]
mod tests {
    use super::{format_api_error, truncate_chars};

    #[test]
    fn validation_error_uses_server_message() {
        let body = r#"{"code":"VALIDATION_ERROR","message":"field 'email' must not exceed 0 characters","details":{"field":"email"}}"#;
        assert_eq!(
            format_api_error(400, body),
            "field 'email' must not exceed 0 characters"
        );
    }

    #[test]
    fn error_message_gets_field_prefix_when_missing() {
        let body =
            r#"{"code":"VALIDATION_ERROR","message":"is required","details":{"field":"email"}}"#;
        assert_eq!(format_api_error(400, body), "email: is required");
    }

    #[test]
    fn non_validation_error_uses_server_message() {
        let body = r#"{"code":"CONFLICT","message":"Email already registered"}"#;
        assert_eq!(format_api_error(409, body), "Email already registered");
    }

    #[test]
    fn empty_body_falls_back_to_status() {
        assert_eq!(
            format_api_error(502, "   "),
            "Request failed with HTTP status 502"
        );
    }

    #[test]
    fn plain_text_body_is_truncated() {
        let body = "x".repeat(400);
        let message = format_api_error(500, &body);
        assert!(message.starts_with("Request failed with HTTP status 500: "));
        assert!(message.ends_with('…'));
        assert!(message.chars().count() < 400);
    }

    #[test]
    fn truncate_chars_keeps_short_text() {
        assert_eq!(truncate_chars("short", 10), "short");
    }
}
