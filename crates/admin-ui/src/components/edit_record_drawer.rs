use std::collections::HashMap;
use web_sys::HtmlInputElement;
use yew::prelude::*;

use crate::{
    api::client::ApiClient,
    components::{
        data_table::{CellValue, DynamicRow},
        relation_labels::{relation_lookup_pairs, use_relation_labels},
    },
    models::{collection::Field, record::UpdateRecordRequest},
};

#[derive(Properties, PartialEq)]
pub struct EditRecordDrawerProps {
    pub collection_name: String,
    pub collection_fields: Vec<Field>,
    pub record: DynamicRow,
    pub on_close: Callback<()>,
    pub on_success: Callback<()>,
}

fn file_item_names(record: &DynamicRow, field: &str) -> HashMap<String, String> {
    let mut names = HashMap::new();
    if let CellValue::Json(val) = record.get(field) {
        let mut add_name = |obj: &serde_json::Map<String, serde_json::Value>| {
            if let (Some(id), Some(name)) = (
                obj.get("id").and_then(|v| v.as_str()),
                obj.get("name")
                    .or_else(|| obj.get("originalName"))
                    .and_then(|v| v.as_str()),
            ) {
                names.insert(id.to_string(), name.to_string());
            }
        };
        match val {
            serde_json::Value::Object(obj) => add_name(obj),
            serde_json::Value::Array(arr) => {
                for item in arr {
                    if let Some(obj) = item.as_object() {
                        add_name(obj);
                    }
                }
            }
            _ => {}
        }
    }
    names
}

#[function_component(EditRecordDrawer)]
pub fn edit_record_drawer(props: &EditRecordDrawerProps) -> Html {
    let record_id = props.record.get("id").as_str();
    let created_val = props.record.get("created").as_str();
    let updated_val = props.record.get("updated").as_str();

    let fields = {
        let record = props.record.clone();
        let collection_fields = props.collection_fields.clone();
        use_state(move || {
            let file_fields: HashMap<String, bool> = collection_fields
                .iter()
                .filter(|f| f.data_type.eq_ignore_ascii_case("file"))
                .map(|f| (f.name.clone(), f.is_multiple()))
                .collect();

            let mut initial_fields = HashMap::<String, String>::new();
            for (k, v) in &record.values {
                let str_val = if let Some(&multiple) = file_fields.get(k) {
                    match v {
                        CellValue::Json(serde_json::Value::Object(obj)) => obj
                            .get("id")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string(),
                        CellValue::Json(serde_json::Value::Array(arr)) => {
                            let ids: Vec<String> = arr
                                .iter()
                                .filter_map(|item| {
                                    item.as_str()
                                        .or_else(|| item.get("id").and_then(|x| x.as_str()))
                                        .map(str::to_string)
                                })
                                .collect();
                            serde_json::to_string(&ids).unwrap_or_else(|_| "[]".to_string())
                        }
                        CellValue::Json(val) => val.as_str().unwrap_or("").to_string(),
                        CellValue::Text(s) => s.clone(),
                        CellValue::Null => {
                            if multiple {
                                "[]".to_string()
                            } else {
                                "".to_string()
                            }
                        }
                        _ => "".to_string(),
                    }
                } else {
                    match v {
                        CellValue::Text(s) => s.clone(),
                        CellValue::Number(n) => n.to_string(),
                        CellValue::Bool(b) => b.to_string(),
                        CellValue::Null => "".to_string(),
                        CellValue::Json(val) => {
                            serde_json::to_string_pretty(val).unwrap_or_else(|_| val.to_string())
                        }
                    }
                };
                initial_fields.insert(k.clone(), str_val);
            }
            initial_fields
        })
    };

    let email = {
        let record = props.record.clone();
        use_state(move || {
            if let CellValue::Text(s) = record.get("email") {
                s.clone()
            } else {
                "".to_string()
            }
        })
    };
    let password = use_state(|| "".to_string());
    let confirm_password = use_state(|| "".to_string());
    let username = {
        let record = props.record.clone();
        use_state(move || {
            if let CellValue::Text(s) = record.get("username") {
                s.clone()
            } else {
                "".to_string()
            }
        })
    };
    let name = {
        let record = props.record.clone();
        use_state(move || {
            if let CellValue::Text(s) = record.get("name") {
                s.clone()
            } else {
                "".to_string()
            }
        })
    };
    let website = {
        let record = props.record.clone();
        use_state(move || {
            if let CellValue::Text(s) = record.get("website") {
                s.clone()
            } else {
                "".to_string()
            }
        })
    };
    let verified = {
        let record = props.record.clone();
        use_state(move || {
            if let CellValue::Bool(b) = record.get("verified") {
                *b
            } else {
                false
            }
        })
    };

    let error_msg = use_state(|| None::<String>);
    let active_relation_modal = use_state(|| None::<(String, Option<String>, bool)>);

    let on_close_click = {
        let on_close = props.on_close.clone();
        Callback::from(move |_| {
            on_close.emit(());
        })
    };

    let on_drawer_click = Callback::from(|e: MouseEvent| {
        e.stop_propagation();
    });

    let on_email_input = {
        let email = email.clone();
        Callback::from(move |e: InputEvent| {
            let input: HtmlInputElement = e.target_unchecked_into();
            email.set(input.value());
        })
    };

    let on_password_input = {
        let password = password.clone();
        Callback::from(move |e: InputEvent| {
            let input: HtmlInputElement = e.target_unchecked_into();
            password.set(input.value());
        })
    };

    let on_confirm_input = {
        let confirm_password = confirm_password.clone();
        Callback::from(move |e: InputEvent| {
            let input: HtmlInputElement = e.target_unchecked_into();
            confirm_password.set(input.value());
        })
    };

    let on_username_input = {
        let username = username.clone();
        Callback::from(move |e: InputEvent| {
            let input: HtmlInputElement = e.target_unchecked_into();
            username.set(input.value());
        })
    };

    let on_name_input = {
        let name = name.clone();
        Callback::from(move |e: InputEvent| {
            let input: HtmlInputElement = e.target_unchecked_into();
            name.set(input.value());
        })
    };

    let on_website_input = {
        let website = website.clone();
        Callback::from(move |e: InputEvent| {
            let input: HtmlInputElement = e.target_unchecked_into();
            website.set(input.value());
        })
    };

    let on_verified_change = {
        let verified = verified.clone();
        Callback::from(move |e: Event| {
            let input: web_sys::HtmlInputElement = e.target_unchecked_into();
            verified.set(input.checked());
        })
    };

    let on_dynamic_field_change = {
        let fields = fields.clone();
        Callback::from(move |(key, val): (String, String)| {
            let mut current = (*fields).clone();
            current.insert(key, val);
            fields.set(current);
        })
    };

    let relation_labels =
        use_relation_labels(relation_lookup_pairs(&props.collection_fields, &fields));

    let on_submit = {
        let col_name = props.collection_name.clone();
        let collection_fields = props.collection_fields.clone();
        let record_id = record_id.clone();

        let email = email.clone();
        let password = password.clone();
        let confirm_password = confirm_password.clone();
        let username = username.clone();
        let name = name.clone();
        let website = website.clone();
        let verified = verified.clone();
        let is_users = props.collection_name == "users";
        let is_superusers = props.collection_name == "_superusers";
        let is_auth = is_users || is_superusers;

        let fields = fields.clone();
        let on_success = props.on_success.clone();
        let error_msg = error_msg.clone();

        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();

            let col_name = col_name.clone();
            let collection_fields = collection_fields.clone();
            let record_id = record_id.clone();
            let on_success = on_success.clone();
            let error_msg = error_msg.clone();

            if is_auth && !password.is_empty() && *password != *confirm_password {
                error_msg.set(Some("Passwords do not match".to_string()));
                return;
            }

            let mut data_map = serde_json::Map::new();

            if is_auth {
                data_map.insert(
                    "email".to_string(),
                    serde_json::Value::String((*email).clone()),
                );
                if !password.is_empty() {
                    data_map.insert(
                        "password".to_string(),
                        serde_json::Value::String((*password).clone()),
                    );
                }
                if is_users {
                    data_map.insert(
                        "username".to_string(),
                        serde_json::Value::String((*username).clone()),
                    );
                    data_map.insert(
                        "name".to_string(),
                        serde_json::Value::String((*name).clone()),
                    );
                    data_map.insert(
                        "website".to_string(),
                        serde_json::Value::String((*website).clone()),
                    );
                }
                data_map.insert("verified".to_string(), serde_json::Value::Bool(*verified));
            } else {
                for f in &collection_fields {
                    let dt = f.data_type.to_lowercase();
                    if let Some(val) = fields.get(&f.name) {
                        let json_val = match dt.as_str() {
                            "bool" => {
                                let b = val == "true";
                                serde_json::Value::Bool(b)
                            }
                            "number" => {
                                if let Ok(n) = val.parse::<f64>() {
                                    if let Some(num) = serde_json::Number::from_f64(n) {
                                        serde_json::Value::Number(num)
                                    } else {
                                        serde_json::Value::Null
                                    }
                                } else {
                                    serde_json::Value::Null
                                }
                            }
                            "json" => {
                                if let Ok(parsed) = serde_json::from_str(val) {
                                    parsed
                                } else {
                                    serde_json::Value::String(val.clone())
                                }
                            }
                            "relation" => {
                                if f.is_multiple() {
                                    if val.trim().is_empty() || val == "[]" {
                                        serde_json::Value::Array(vec![])
                                    } else if let Ok(arr) = serde_json::from_str::<Vec<String>>(val)
                                    {
                                        let json_arr: Vec<serde_json::Value> = arr
                                            .into_iter()
                                            .map(serde_json::Value::String)
                                            .collect();
                                        serde_json::Value::Array(json_arr)
                                    } else {
                                        let list: Vec<serde_json::Value> = val
                                            .split(',')
                                            .map(|s| s.trim())
                                            .filter(|s| !s.is_empty())
                                            .map(|s| serde_json::Value::String(s.to_string()))
                                            .collect();
                                        serde_json::Value::Array(list)
                                    }
                                } else {
                                    if val.trim().is_empty() && !f.required {
                                        serde_json::Value::Null
                                    } else {
                                        serde_json::Value::String(val.clone())
                                    }
                                }
                            }
                            "file" => {
                                if f.is_multiple() {
                                    if val.trim().is_empty() || val == "[]" {
                                        serde_json::Value::Array(vec![])
                                    } else if let Ok(arr) = serde_json::from_str::<Vec<String>>(val)
                                    {
                                        let json_arr: Vec<serde_json::Value> = arr
                                            .into_iter()
                                            .map(serde_json::Value::String)
                                            .collect();
                                        serde_json::Value::Array(json_arr)
                                    } else {
                                        let list: Vec<serde_json::Value> = val
                                            .split(',')
                                            .map(|s| s.trim())
                                            .filter(|s| !s.is_empty())
                                            .map(|s| serde_json::Value::String(s.to_string()))
                                            .collect();
                                        serde_json::Value::Array(list)
                                    }
                                } else if val.trim().is_empty() && !f.required {
                                    serde_json::Value::Null
                                } else {
                                    serde_json::Value::String(val.clone())
                                }
                            }
                            _ => {
                                // Blank optional inputs (e.g. an untouched URL
                                // or email) are sent as null rather than "",
                                // which the API would reject during validation.
                                if val.trim().is_empty() && !f.required {
                                    serde_json::Value::Null
                                } else {
                                    serde_json::Value::String(val.clone())
                                }
                            }
                        };
                        data_map.insert(f.name.clone(), json_val);
                    }
                }
            }

            wasm_bindgen_futures::spawn_local(async move {
                let client = ApiClient::default();
                let payload = UpdateRecordRequest { data: data_map };

                match client.update_record(&col_name, &record_id, payload).await {
                    Ok(_) => {
                        error_msg.set(None);
                        on_success.emit(())
                    }
                    Err(err) => error_msg.set(Some(format!("API Error: {}", err))),
                }
            });
        })
    };

    let is_users = props.collection_name == "users";
    let is_superusers = props.collection_name == "_superusers";
    let is_auth = is_users || is_superusers;

    let relation_modal_html =
        if let Some((field_name, target_col, is_multi)) = (*active_relation_modal).clone() {
            let current_field_val = fields.get(&field_name).cloned().unwrap_or_default();
            let current_ids: Vec<String> = serde_json::from_str::<Vec<String>>(&current_field_val)
                .unwrap_or_else(|_| {
                    current_field_val
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                });
            let on_select = {
                let on_dynamic_field_change = on_dynamic_field_change.clone();
                let active_relation_modal = active_relation_modal.clone();
                let field_name = field_name.clone();
                Callback::from(move |chosen_id: String| {
                    on_dynamic_field_change.emit((field_name.clone(), chosen_id));
                    active_relation_modal.set(None);
                })
            };
            let on_select_multiple = {
                let on_dynamic_field_change = on_dynamic_field_change.clone();
                let active_relation_modal = active_relation_modal.clone();
                let field_name = field_name.clone();
                Callback::from(move |chosen_ids: Vec<String>| {
                    let json_str =
                        serde_json::to_string(&chosen_ids).unwrap_or_else(|_| "[]".to_string());
                    on_dynamic_field_change.emit((field_name.clone(), json_str));
                    active_relation_modal.set(None);
                })
            };
            let on_close = {
                let active_relation_modal = active_relation_modal.clone();
                Callback::from(move |_| {
                    active_relation_modal.set(None);
                })
            };
            html! {
                <crate::components::RelationPickerModal
                    field_name={field_name}
                    target_collection={target_col}
                    current_value={current_field_val}
                    multiple={is_multi}
                    current_values={current_ids}
                    on_select={on_select}
                    on_select_multiple={Some(on_select_multiple)}
                    on_close={on_close}
                />
            }
        } else {
            html! {}
        };

    html! {
        <>
        <div onclick={on_close_click.clone()} class="absolute inset-0 bg-inverse-surface/10 bg-blur z-40 flex justify-end">
            <div onclick={on_drawer_click} class="w-[680px] max-w-[90vw] h-full bg-surface shadow-2xl z-50 flex flex-col border-l border-outline-variant animate-slide-in-right duration-300 relative">
                <div class="p-6 border-b border-outline-variant flex justify-between items-center">
                    <div>
                        <h2 class="font-headline-md text-headline-md text-on-surface font-bold">{format!("Edit {} record", props.collection_name)}</h2>
                        <p class="font-label-xs text-label-xs text-on-surface-variant">{format!("Update existing entry in the {} collection", props.collection_name)}</p>
                    </div>
                    <button onclick={on_close_click.clone()} class="p-2 hover:bg-surface-container-high rounded-full transition-colors">
                        <span class="material-symbols-outlined">{"close"}</span>
                    </button>
                </div>

                <form onsubmit={on_submit} class="flex-1 flex flex-col min-h-0">
                    <div class="flex-1 overflow-y-auto p-6 space-y-6 custom-scrollbar">
                        {
                            if let Some(err) = &*error_msg {
                                html! {
                                    <div class="bg-error-container/20 border border-error text-error px-4 py-3 rounded text-xs font-semibold">
                                        { err }
                                    </div>
                                }
                            } else {
                                html! {}
                            }
                        }

                        <div class="space-y-4">
                            <div class="group">
                                <label class="block font-label-xs text-label-xs text-on-surface-variant mb-1 flex items-center gap-1">
                                    <span class="material-symbols-outlined text-[14px]">{"key"}</span> {"id"}
                                </label>
                                <input class="w-full bg-surface-container-lowest border border-outline-variant rounded p-3 font-code-md text-code-md text-on-surface-variant/70 outline-none cursor-not-allowed" readonly=true type="text" value={record_id} />
                            </div>

                            <div class="grid grid-cols-2 gap-4">
                                <div class="group">
                                    <label class="block font-label-xs text-label-xs text-on-surface-variant mb-1 flex items-center gap-1">
                                        <span class="material-symbols-outlined text-[14px]">{"calendar_today"}</span> {"created"}
                                    </label>
                                    <input class="w-full bg-surface-container-lowest border border-outline-variant rounded p-3 font-body-sm text-body-sm text-on-surface-variant/70 outline-none cursor-not-allowed" readonly=true type="text" value={created_val} />
                                </div>
                                <div class="group">
                                    <label class="block font-label-xs text-label-xs text-on-surface-variant mb-1 flex items-center gap-1">
                                        <span class="material-symbols-outlined text-[14px]">{"update"}</span> {"updated"}
                                    </label>
                                    <input class="w-full bg-surface-container-lowest border border-outline-variant rounded p-3 font-body-sm text-body-sm text-on-surface-variant/70 outline-none cursor-not-allowed" readonly=true type="text" value={updated_val} />
                                </div>
                            </div>

                            {
                                if is_auth {
                                    html! {
                                        <>
                                            <div class="group">
                                                <label class="block font-label-xs text-label-xs text-on-surface-variant mb-1 flex items-center gap-1">
                                                    <span class="material-symbols-outlined text-[14px]">{"mail"}</span> {"email"} <span class="text-primary">{"*"}</span>
                                                </label>
                                                <div class="relative">
                                                    <input class="w-full bg-white border border-outline-variant rounded p-3 font-body-sm text-body-sm text-on-surface outline-none" placeholder="example@crabbase.io" required=true type="email" value={(*email).clone()} oninput={on_email_input} />
                                                    <div class="absolute right-3 top-3.5 flex items-center gap-1 bg-surface-container-high px-2 py-0.5 rounded border border-outline-variant">
                                                        <span class="font-label-xs text-label-xs">{"Public: Off"}</span>
                                                        <span class="material-symbols-outlined text-[14px] text-primary">{"visibility_off"}</span>
                                                    </div>
                                                </div>
                                            </div>

                                            <div class="grid grid-cols-2 gap-4">
                                                <div class="group">
                                                    <label class="block font-label-xs text-label-xs text-on-surface-variant mb-1 flex items-center gap-1">
                                                        <span class="material-symbols-outlined text-[14px]">{"lock"}</span> {"Password"}
                                                    </label>
                                                    <input class="w-full bg-white border border-outline-variant rounded p-3 font-body-sm text-body-sm text-on-surface outline-none" placeholder="Leave blank to keep same" type="password" value={(*password).clone()} oninput={on_password_input} />
                                                </div>
                                                <div class="group">
                                                    <label class="block font-label-xs text-label-xs text-on-surface-variant mb-1 flex items-center gap-1">
                                                        <span class="material-symbols-outlined text-[14px]">{"lock_reset"}</span> {"Confirm"}
                                                    </label>
                                                    <input class="w-full bg-white border border-outline-variant rounded p-3 font-body-sm text-body-sm text-on-surface outline-none" placeholder="Leave blank to keep same" type="password" value={(*confirm_password).clone()} oninput={on_confirm_input} />
                                                </div>
                                            </div>

                                            <div class="flex items-center justify-between p-3 bg-surface-container-low border border-outline-variant rounded">
                                                <div class="flex items-center gap-2">
                                                    <span class="material-symbols-outlined text-primary">{"verified_user"}</span>
                                                    <span class="font-label-xs text-label-xs">{"Verified status"}</span>
                                                </div>
                                                <label class="relative inline-flex items-center cursor-pointer">
                                                    <input class="sr-only peer" type="checkbox" checked={*verified} onchange={on_verified_change} />
                                                    <div class="w-11 h-6 bg-outline-variant peer-focus:outline-none rounded-full peer peer-checked:after:translate-x-full rtl:peer-checked:after:-translate-x-full peer-checked:after:border-white after:content-[''] after:absolute after:top-[2px] after:start-[2px] after:bg-white after:border-gray-300 after:border after:rounded-full after:h-5 after:w-5 after:transition-all peer-checked:bg-primary"></div>
                                                </label>
                                            </div>

                                            {
                                                if is_users {
                                                    html! {
                                                        <>
                                                            <div class="group">
                                                                <label class="block font-label-xs text-label-xs text-on-surface-variant mb-1 flex items-center gap-1">
                                                                    <span class="material-symbols-outlined text-[14px]">{"alternate_email"}</span> {"username"}
                                                                </label>
                                                                <input class="w-full bg-white border border-outline-variant rounded p-3 font-code-md text-code-md text-on-surface outline-none" placeholder="username" type="text" value={(*username).clone()} oninput={on_username_input} />
                                                            </div>

                                                            <div class="group">
                                                                <label class="block font-label-xs text-label-xs text-on-surface-variant mb-1 flex items-center gap-1">
                                                                    <span class="material-symbols-outlined text-[14px]">{"badge"}</span> {"name"}
                                                                </label>
                                                                <input class="w-full bg-white border border-outline-variant rounded p-3 font-body-sm text-body-sm text-on-surface outline-none" placeholder="Full name" type="text" value={(*name).clone()} oninput={on_name_input} />
                                                            </div>

                                                            <div class="group">
                                                                <label class="block font-label-xs text-label-xs text-on-surface-variant mb-1 flex items-center gap-1">
                                                                    <span class="material-symbols-outlined text-[14px]">{"photo_camera"}</span> {"avatar"}
                                                                </label>
                                                                <div class="border-2 border-dashed border-outline-variant rounded-xl p-8 flex flex-col items-center justify-center bg-surface-container-lowest hover:bg-surface-container transition-colors cursor-pointer group-hover:border-primary">
                                                                    <span class="material-symbols-outlined text-primary text-4xl mb-2">{"cloud_upload"}</span>
                                                                    <p class="font-body-sm text-body-sm font-bold text-on-surface">{"Upload or drop new file"}</p>
                                                                    <p class="font-label-xs text-label-xs text-on-surface-variant mt-1">{"PNG, JPG, SVG up to 5MB"}</p>
                                                                </div>
                                                            </div>

                                                            <div class="group">
                                                                <label class="block font-label-xs text-label-xs text-on-surface-variant mb-1 flex items-center gap-1">
                                                                    <span class="material-symbols-outlined text-[14px]">{"link"}</span> {"website"}
                                                                </label>
                                                                <input class="w-full bg-white border border-outline-variant rounded p-3 font-body-sm text-body-sm text-on-surface outline-none" placeholder="https://example.com" type="url" value={(*website).clone()} oninput={on_website_input} />
                                                            </div>
                                                        </>
                                                    }
                                                } else {
                                                    html! {}
                                                }
                                            }
                                        </>
                                    }
                                } else {
                                    html! {
                                        <>
                                            {
                                                props.collection_fields.iter()
                                                    .filter(|f| !matches!(f.name.as_str(), "id" | "created" | "updated"))
                                                    .map(|f| {
                                                    let label_text = f.name.clone();
                                                    let key = f.name.clone();

                                                    let icon = match f.data_type.to_lowercase().as_str() {
                                                        "number" => "123",
                                                        "bool" => "check_box",
                                                        "json" => "data_object",
                                                        "relation" => "link",
                                                        "email" => "mail",
                                                        "url" => "link",
                                                        "file" => "attach_file",
                                                        "select" => "list",
                                                        "geopoint" => "location_on",
                                                        "date" => "calendar_today",
                                                        "datetime" | "autodatetime" | "autodate" => "schedule",
                                                        "richtext" | "editor" => "article",
                                                        _ => "text_fields",
                                                    };

                                                    let on_change = {
                                                        let on_dynamic_field_change = on_dynamic_field_change.clone();
                                                        let key = key.clone();
                                                        Callback::from(move |e: Event| {
                                                            let input: web_sys::HtmlInputElement = e.target_unchecked_into();
                                                            let val = if input.checked() { "true".to_string() } else { "false".to_string() };
                                                            on_dynamic_field_change.emit((key.clone(), val));
                                                        })
                                                    };

                                                    let on_input = {
                                                        let on_dynamic_field_change = on_dynamic_field_change.clone();
                                                        let key = key.clone();
                                                        Callback::from(move |e: InputEvent| {
                                                            let input: HtmlInputElement = e.target_unchecked_into();
                                                            on_dynamic_field_change.emit((key.clone(), input.value()));
                                                        })
                                                    };

                                                    let _on_textarea_input = {
                                                        let on_dynamic_field_change = on_dynamic_field_change.clone();
                                                        let key = key.clone();
                                                        Callback::from(move |e: InputEvent| {
                                                            let textarea: web_sys::HtmlTextAreaElement = e.target_unchecked_into();
                                                            on_dynamic_field_change.emit((key.clone(), textarea.value()));
                                                        })
                                                    };

                                                    let field_val = fields.get(&key).cloned().unwrap_or_default();
                                                    let dt = f.data_type.to_lowercase();

                                                    if dt == "bool" {
                                                        let is_checked = field_val == "true";
                                                        html! {
                                                            <div class="flex items-center justify-between p-3 bg-surface-container-low border border-outline-variant rounded" key={key.clone()}>
                                                                <div class="flex items-center gap-2">
                                                                    <span class="material-symbols-outlined text-primary">{icon}</span>
                                                                    <span class="font-label-xs text-label-xs">{label_text}</span>
                                                                </div>
                                                                <label class="relative inline-flex items-center cursor-pointer">
                                                                    <input class="sr-only peer" type="checkbox" checked={is_checked} onchange={on_change} />
                                                                    <div class="w-11 h-6 bg-outline-variant peer-focus:outline-none rounded-full peer peer-checked:after:translate-x-full peer-checked:after:border-white after:content-[''] after:absolute after:top-[2px] after:start-[2px] after:bg-white after:border-gray-300 after:border after:rounded-full after:h-5 after:w-5 after:transition-all peer-checked:bg-primary"></div>
                                                                </label>
                                                            </div>
                                                        }
                                                    } else if dt == "autodatetime" || dt == "autodate" {
                                                        html! {
                                                            <div class="group" key={key.clone()}>
                                                                <label class="block font-label-xs text-label-xs text-on-surface-variant mb-1 flex items-center gap-1">
                                                                    <span class="material-symbols-outlined text-[14px]">{icon}</span> {label_text}
                                                                </label>
                                                                <input class="w-full bg-surface-container-low border border-outline-variant rounded p-3 font-body-sm text-body-sm text-on-surface-variant/70 cursor-not-allowed outline-none" type="text" value={field_val} disabled=true />
                                                            </div>
                                                        }
                                                    } else if dt == "datetime" || dt == "date" {
                                                        let on_datetime_change = {
                                                            let on_dynamic_field_change = on_dynamic_field_change.clone();
                                                            let key = key.clone();
                                                            Callback::from(move |val: String| {
                                                                on_dynamic_field_change.emit((key.clone(), val));
                                                            })
                                                        };
                                                        html! {
                                                            <crate::components::DateTimeField
                                                                key={key.clone()}
                                                                label={label_text}
                                                                value={field_val}
                                                                required={f.required}
                                                                date_only={dt == "date"}
                                                                on_change={on_datetime_change}
                                                            />
                                                        }
                                                    } else if dt == "geopoint" {
                                                        html! {
                                                            <div class="group" key={key.clone()}>
                                                                <label class="block font-label-xs text-label-xs text-on-surface-variant mb-1 flex items-center gap-1">
                                                                    <span class="material-symbols-outlined text-[14px]">{icon}</span> {label_text}
                                                                </label>
                                                                <input class="w-full bg-white border border-outline-variant rounded p-3 font-body-sm text-body-sm text-on-surface font-code-md text-code-md focus:border-primary outline-none" placeholder="37.7749,-122.4194" type="text" value={field_val} oninput={on_input} />
                                                            </div>
                                                        }
                                                    } else if dt == "file" {
                                                        let on_file_change = {
                                                            let on_dynamic_field_change = on_dynamic_field_change.clone();
                                                            let key = key.clone();
                                                            Callback::from(move |new_key: String| {
                                                                on_dynamic_field_change.emit((key.clone(), new_key));
                                                            })
                                                        };
                                                        let accept = f
                                                            .mime_types
                                                            .as_ref()
                                                            .map(|types| types.join(","))
                                                            .unwrap_or_default();
                                                        let item_names = file_item_names(&props.record, &key);
                                                        html! {
                                                            <crate::components::FileFieldInput
                                                                key={key.clone()}
                                                                label={label_text}
                                                                value={field_val}
                                                                collection_name={props.collection_name.clone()}
                                                                field_name={key.clone()}
                                                                required={f.required}
                                                                multiple={f.is_multiple()}
                                                                max_files={f.max}
                                                                accept={accept}
                                                                item_names={item_names}
                                                                on_change={on_file_change}
                                                            />
                                                        }
                                                    } else if dt == "json" {
                                                        let on_json_change = {
                                                            let on_dynamic_field_change = on_dynamic_field_change.clone();
                                                            let key = key.clone();
                                                            Callback::from(move |new_val: String| {
                                                                on_dynamic_field_change.emit((key.clone(), new_val));
                                                            })
                                                        };
                                                        let formatted_val = if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&field_val) {
                                                            serde_json::to_string_pretty(&parsed).unwrap_or_else(|_| field_val.clone())
                                                        } else {
                                                            field_val.clone()
                                                        };
                                                        html! {
                                                            <crate::components::JsonFieldSidebar
                                                                key={key.clone()}
                                                                label={label_text}
                                                                value={formatted_val}
                                                                on_change={on_json_change}
                                                            />
                                                        }
                                                    } else if dt == "richtext" || dt == "editor" {
                                                        let on_dynamic_field_change = on_dynamic_field_change.clone();
                                                        let key_clone = key.clone();
                                                        let on_rt_change = Callback::from(move |new_val: String| {
                                                            on_dynamic_field_change.emit((key_clone.clone(), new_val));
                                                        });
                                                        let textarea_id = format!("markdown-edit-{}", &key);
                                                        html! {
                                                            <div class="group" key={key.clone()}>
                                                                <label class="block font-label-xs text-label-xs text-on-surface-variant mb-1 flex items-center gap-1">
                                                                    <span class="material-symbols-outlined text-[14px]">{icon}</span> {label_text}
                                                                </label>
                                                                <crate::components::MarkdownEditor
                                                                    id={textarea_id}
                                                                    initial_value={Some(field_val)}
                                                                    on_change={on_rt_change}
                                                                />
                                                            </div>
                                                        }
                                                    } else if dt == "relation" {
                                                        let rel_target = f.related_to.as_deref().unwrap_or("related");
                                                        let is_multi = f.is_multiple();
                                                        let on_open_modal = {
                                                            let active_relation_modal = active_relation_modal.clone();
                                                            let key = key.clone();
                                                            let rel_to = f.related_to.clone();
                                                            Callback::from(move |_| {
                                                                active_relation_modal.set(Some((key.clone(), rel_to.clone(), is_multi)));
                                                            })
                                                        };

                                                        if is_multi {
                                                            let selected_ids: Vec<String> = serde_json::from_str::<Vec<String>>(&field_val)
                                                                .unwrap_or_else(|_| {
                                                                    field_val
                                                                        .split(',')
                                                                        .map(|s| s.trim().to_string())
                                                                        .filter(|s| !s.is_empty())
                                                                        .collect()
                                                                });

                                                            let on_remove_id = {
                                                                let on_dynamic_field_change = on_dynamic_field_change.clone();
                                                                let key = key.clone();
                                                                let selected_ids = selected_ids.clone();
                                                                Callback::from(move |id_to_remove: String| {
                                                                    let updated: Vec<String> = selected_ids
                                                                        .iter()
                                                                        .filter(|id| id != &&id_to_remove)
                                                                        .cloned()
                                                                        .collect();
                                                                    let json_str = serde_json::to_string(&updated).unwrap_or_else(|_| "[]".to_string());
                                                                    on_dynamic_field_change.emit((key.clone(), json_str));
                                                                })
                                                            };

                                                            let on_clear_all = {
                                                                let on_dynamic_field_change = on_dynamic_field_change.clone();
                                                                let key = key.clone();
                                                                Callback::from(move |_| {
                                                                    on_dynamic_field_change.emit((key.clone(), "[]".to_string()));
                                                                })
                                                            };

                                                            html! {
                                                                <div class="group" key={f.name.clone()}>
                                                                    <div class="flex items-center justify-between mb-1">
                                                                        <label class="font-label-xs text-label-xs text-on-surface-variant flex items-center gap-1.5">
                                                                            <span class="material-symbols-outlined text-[14px]">{"library_add"}</span>
                                                                            {label_text}
                                                                            <span class="px-1.5 py-0.5 bg-primary/10 text-primary border border-primary/20 rounded text-[10px] font-bold">{"1:N"}</span>
                                                                            {if f.required {
                                                                                html! { <span class="text-error font-bold ml-0.5">{"*"}</span> }
                                                                            } else {
                                                                                html! {}
                                                                            }}
                                                                        </label>
                                                                        {if let Some(target) = &f.related_to {
                                                                            html! {
                                                                                <span class="text-[11px] text-on-surface-variant/80 flex items-center gap-1">
                                                                                    <span>{"Relates to:"}</span>
                                                                                    <span class="font-mono px-1.5 py-0.5 bg-surface-container rounded text-primary text-[11px] border border-outline-variant/40 font-semibold">{target}</span>
                                                                                </span>
                                                                            }
                                                                        } else {
                                                                            html! {}
                                                                        }}
                                                                    </div>

                                                                    <div class="border border-outline-variant rounded-lg p-3 bg-surface-container-lowest flex flex-col gap-2.5">
                                                                        {
                                                                            if selected_ids.is_empty() {
                                                                                html! {
                                                                                    <div class="py-3 px-3 text-center text-xs text-on-surface-variant/70 italic flex items-center justify-center gap-1.5">
                                                                                        <span class="material-symbols-outlined text-sm opacity-60">{"link_off"}</span>
                                                                                        <span>{format!("No records from '{}' selected yet", rel_target)}</span>
                                                                                    </div>
                                                                                }
                                                                            } else {
                                                                                html! {
                                                                                    <div class="flex flex-wrap gap-2">
                                                                                        {
                                                                                            selected_ids.iter().map(|item_id| {
                                                                                                let item_id_clone = item_id.clone();
                                                                                                let on_remove = {
                                                                                                    let on_remove_id = on_remove_id.clone();
                                                                                                    let item_id_clone = item_id_clone.clone();
                                                                                                    Callback::from(move |_| {
                                                                                                        on_remove_id.emit(item_id_clone.clone());
                                                                                                    })
                                                                                                };
                                                                                                let display_name = relation_labels
                                                                                                    .get(item_id)
                                                                                                    .cloned()
                                                                                                    .unwrap_or_else(|| item_id.clone());
                                                                                                html! {
                                                                                                    <div
                                                                                                        key={item_id.clone()}
                                                                                                        title={item_id.clone()}
                                                                                                        class="inline-flex items-center gap-1.5 bg-primary/10 text-primary border border-primary/20 px-2.5 py-1 rounded-lg text-xs group/chip"
                                                                                                    >
                                                                                                        <div class="flex flex-col min-w-0">
                                                                                                            <span class="font-semibold truncate max-w-[220px]">{display_name.clone()}</span>
                                                                                                            if display_name.as_str() != item_id.as_str() {
                                                                                                                <span class="font-mono text-[9px] opacity-70 truncate max-w-[220px]">{item_id.clone()}</span>
                                                                                                            }
                                                                                                        </div>
                                                                                                        <button
                                                                                                            type="button"
                                                                                                            onclick={on_remove}
                                                                                                            class="text-primary/60 hover:text-error rounded-full p-0.5 transition-colors"
                                                                                                            title="Remove this relation"
                                                                                                        >
                                                                                                            <span class="material-symbols-outlined text-[13px] block">{"close"}</span>
                                                                                                        </button>
                                                                                                    </div>
                                                                                                }
                                                                                            }).collect::<Html>()
                                                                                        }
                                                                                    </div>
                                                                                }
                                                                            }
                                                                        }

                                                                        <div class="flex items-center justify-between pt-1 border-t border-outline-variant/40">
                                                                            <span class="text-[11px] text-on-surface-variant/70 font-medium">
                                                                                {format!("{} items selected", selected_ids.len())}
                                                                            </span>
                                                                            <div class="flex items-center gap-2">
                                                                                {
                                                                                    if !selected_ids.is_empty() {
                                                                                        html! {
                                                                                            <button
                                                                                                type="button"
                                                                                                onclick={on_clear_all}
                                                                                                class="px-2.5 py-1 text-xs text-on-surface-variant hover:text-error transition-colors rounded hover:bg-surface-container"
                                                                                            >
                                                                                                {"Clear all"}
                                                                                            </button>
                                                                                        }
                                                                                    } else {
                                                                                        html! {}
                                                                                    }
                                                                                }
                                                                                <button
                                                                                    type="button"
                                                                                    onclick={on_open_modal}
                                                                                    class="px-3 py-1.5 bg-primary text-on-primary hover:bg-primary-container hover:text-on-primary-container rounded-lg font-bold text-xs flex items-center gap-1 transition-all shadow-sm active:scale-95"
                                                                                >
                                                                                    <span class="material-symbols-outlined text-sm">{"add_link"}</span>
                                                                                    <span>{if selected_ids.is_empty() { "Choose Records" } else { "Edit Selection" }}</span>
                                                                                </button>
                                                                            </div>
                                                                        </div>
                                                                    </div>
                                                                </div>
                                                            }
                                                        } else {
                                                            let on_clear = {
                                                                let on_dynamic_field_change = on_dynamic_field_change.clone();
                                                                let key = key.clone();
                                                                Callback::from(move |_| {
                                                                    on_dynamic_field_change.emit((key.clone(), "".to_string()));
                                                                })
                                                            };
                                                            let display_name = relation_labels
                                                                .get(&field_val)
                                                                .cloned()
                                                                .unwrap_or_else(|| field_val.clone());
                                                            html! {
                                                                <div class="group" key={f.name.clone()}>
                                                                    <div class="flex items-center justify-between mb-1">
                                                                        <label class="font-label-xs text-label-xs text-on-surface-variant flex items-center gap-1">
                                                                            <span class="material-symbols-outlined text-[14px]">{"link"}</span>
                                                                            {label_text}
                                                                            {if f.required {
                                                                                html! { <span class="text-error font-bold ml-0.5">{"*"}</span> }
                                                                            } else {
                                                                                html! {}
                                                                            }}
                                                                        </label>
                                                                        {if let Some(target) = &f.related_to {
                                                                            html! {
                                                                                <span class="text-[11px] text-on-surface-variant/80 flex items-center gap-1">
                                                                                    <span>{"Relates to:"}</span>
                                                                                    <span class="font-mono px-1.5 py-0.5 bg-surface-container rounded text-primary text-[11px] border border-outline-variant/40 font-semibold">{target}</span>
                                                                                </span>
                                                                            }
                                                                        } else {
                                                                            html! {}
                                                                        }}
                                                                    </div>
                                                                    <div class="flex gap-2">
                                                                        <div class="relative flex-1">
                                                                            <input
                                                                                class="w-full bg-white border border-outline-variant rounded p-3 pr-9 font-body-sm text-body-sm text-on-surface outline-none focus:border-primary transition-all"
                                                                                placeholder={format!("Select a {} record...", rel_target)}
                                                                                type="text"
                                                                                value={display_name.clone()}
                                                                                readonly=true
                                                                                title={field_val.clone()}
                                                                            />
                                                                            {if !field_val.is_empty() {
                                                                                html! {
                                                                                    <button
                                                                                        type="button"
                                                                                        onclick={on_clear}
                                                                                        title="Clear selection"
                                                                                        class="absolute right-2.5 top-1/2 -translate-y-1/2 text-on-surface-variant/60 hover:text-error hover:bg-surface-container-high rounded p-1 transition-colors"
                                                                                    >
                                                                                        <span class="material-symbols-outlined text-sm">{"close"}</span>
                                                                                    </button>
                                                                                }
                                                                            } else {
                                                                                html! {}
                                                                            }}
                                                                        </div>
                                                                        <button
                                                                            type="button"
                                                                            onclick={on_open_modal}
                                                                            class="px-3.5 py-2.5 bg-primary/10 hover:bg-primary/20 text-primary border border-primary/20 hover:border-primary/40 rounded-lg font-bold text-xs flex items-center gap-1.5 transition-all shrink-0 active:scale-95 shadow-sm"
                                                                            title={format!("Browse and choose record from {}", rel_target)}
                                                                        >
                                                                            <span class="material-symbols-outlined text-sm">{"search"}</span>
                                                                            <span>{"Choose Record"}</span>
                                                                        </button>
                                                                    </div>
                                                                    if !field_val.is_empty() {
                                                                        <p class="mt-1 text-[10px] font-mono text-on-surface-variant/60 truncate" title={field_val.clone()}>
                                                                            {field_val.clone()}
                                                                        </p>
                                                                    }
                                                                </div>
                                                            }
                                                        }
                                                    } else {
                                                        let input_type = match dt.as_str() {
                                                            "number" => "number",
                                                            "email" => "email",
                                                            "url" => "url",
                                                            _ => "text"
                                                        };
                                                        let placeholder = match dt.as_str() {
                                                            "select" => "Select or enter value...".to_string(),
                                                            _ => format!("Enter {}...", f.name),
                                                        };
                                                        html! {
                                                            <div class="group" key={key.clone()}>
                                                                <label class="block font-label-xs text-label-xs text-on-surface-variant mb-1 flex items-center gap-1">
                                                                    <span class="material-symbols-outlined text-[14px]">{icon}</span> {label_text}
                                                                </label>
                                                                <input class="w-full bg-white border border-outline-variant rounded p-3 font-body-sm text-body-sm text-on-surface outline-none focus:border-primary" placeholder={placeholder} type={input_type} value={field_val} oninput={on_input} />
                                                            </div>
                                                        }
                                                    }
                                                }).collect::<Html>()
                                            }
                                        </>
                                    }
                                }
                            }
                        </div>
                    </div>

                    <footer class="p-6 border-t border-outline-variant bg-surface-container-low flex justify-end gap-3">
                        <button type="button" onclick={on_close_click} class="px-6 py-2 border border-outline-variant rounded-lg text-body-sm font-bold text-on-surface hover:bg-surface-container-high transition-colors">
                            {"Cancel"}
                        </button>
                        <button type="submit" class="px-8 py-2 bg-primary hover:bg-primary-container text-on-primary rounded-lg text-body-sm font-bold shadow-sm transition-all active:scale-95">
                            {"Save"}
                        </button>
                    </footer>
                </form>
            </div>
        </div>
        { relation_modal_html }
        </>
    }
}
